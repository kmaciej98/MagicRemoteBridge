// SPDX-License-Identifier: Apache-2.0

//! Shutting Windows down.
//!
//! Windows refuses to shut down while users other than the one who asks are logged on, unless it is forced, which is never
//! done here. So it matters who asks: the request comes from the user on the screen, through a [`crate::user_task`]. If the
//! service asked, that user could count as another one.

use std::{
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread,
    time::Duration,
};

use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_NO_SHUTDOWN_IN_PROGRESS, ERROR_SHUTDOWN_USERS_LOGGED_ON,
        },
        Globalization::GetUserDefaultUILanguage,
        Security::SE_SHUTDOWN_NAME,
        System::Shutdown::{
            AbortSystemShutdownW, InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED,
            SHTDN_REASON_MAJOR_OTHER, SHTDN_REASON_MINOR_OTHER,
        },
    },
};

use super::director::{Event, ShutDownAnswer, ShutDownReason};
use crate::{
    agent::run_user_task,
    error::Context,
    log,
    win::{process, security::enable_privilege},
    Error, Result,
};

/// So that somebody who only sat still can stop it.
const WARNING_SECONDS: u32 = 5 * 60;
/// The primary language of Polish.
const LANG_POLISH: u16 = 0x15;
/// Longer than for other tasks: after it nobody would know whether the PC shuts down or not.
const TASK_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    ShutDown(ShutDownReason),
    /// Cancels a shutdown that was announced.
    Cancel,
}

impl Request {
    const ALL: [Self; 3] = [
        Self::ShutDown(ShutDownReason::Asked),
        Self::ShutDown(ShutDownReason::Idle),
        Self::Cancel,
    ];

    /// The name of the user task that makes the request.
    fn task(self) -> &'static str {
        match self {
            Self::ShutDown(ShutDownReason::Asked) => "shut-down",
            Self::ShutDown(ShutDownReason::Idle) => "shut-down-idle",
            Self::Cancel => "cancel-shut-down",
        }
    }

    pub fn from_task(task: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|request| request.task() == task)
    }

    /// Makes the request as the user of this process. Returns the error code of Windows, which is zero for success.
    pub fn make(self) -> u32 {
        let result = enable_privilege(SE_SHUTDOWN_NAME).and_then(|()| match self {
            Self::ShutDown(reason) => shut_down(reason),
            Self::Cancel => cancel(),
        });
        result.map_or_else(|e| code_of(&e), |()| 0)
    }
}

/// Shuts Windows down like the start menu does: programs with unsaved work can hold it up.
///
/// This is a full shutdown and not the one for a fast startup, because most PCs can be woken through the network only after
/// a full one.
fn shut_down(reason: ShutDownReason) -> Result<()> {
    let (seconds, message) = match reason {
        ShutDownReason::Asked => (0, PCWSTR::null()),
        ShutDownReason::Idle => (WARNING_SECONDS, warning()),
    };
    let why = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
    // SAFETY: The message is null or a constant, and null means this PC.
    unsafe { InitiateSystemShutdownExW(PCWSTR::null(), message, seconds, false, false, why) }
        .context("shutting down")
}

fn cancel() -> Result<()> {
    // SAFETY: Null means this PC.
    unsafe { AbortSystemShutdownW(PCWSTR::null()) }.context("cancelling the shutdown")
}

fn warning() -> PCWSTR {
    // SAFETY: Has no requirements. The lower ten bits are the language without the country.
    if unsafe { GetUserDefaultUILanguage() } & 0x3FF == LANG_POLISH {
        w!("Nikt nie używa komputera. Wyłączy się za 5 minut, chyba że poruszysz myszą lub naciśniesz klawisz.")
    } else {
        w!("Nobody is using the PC. It will shut down in 5 minutes unless you move the mouse or press a key.")
    }
}

/// The number of a Windows error, as in the documentation. Never zero.
fn code_of(error: &Error) -> u32 {
    let code = match error {
        Error::System { source, .. } => source.raw_os_error().unwrap_or(0).cast_unsigned(),
        _ => 0,
    };
    // Wrapped into an HRESULT the number is in the lower half.
    let code = if code >> 16 == 0x8007 {
        code & 0xFFFF
    } else {
        code
    };
    if code == 0 {
        ERROR_GEN_FAILURE.0
    } else {
        code
    }
}

/// Makes requests one after the other in a thread of its own, because each one starts a process.
pub struct Power {
    requests: Option<Sender<Request>>,
    finished: Receiver<()>,
}

impl Power {
    /// Reports [`Event::ShutDownAnswered`] for every request to shut down.
    pub fn new(events: SyncSender<Event>) -> Result<Self> {
        Self::with(events, ask_windows)
    }

    /// `ask` makes a request and returns the error code of Windows.
    fn with(
        events: SyncSender<Event>,
        ask: impl Fn(Request) -> Result<u32> + Send + 'static,
    ) -> Result<Self> {
        let (requests, receiver) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let work = move || {
            for request in receiver {
                let code = ask(request);
                match request {
                    Request::ShutDown(reason) => {
                        let answer = answer(code);
                        // The service is stopping if nobody wants to know.
                        let _ = events.send(Event::ShutDownAnswered { reason, answer });
                    }
                    Request::Cancel => log_cancelled(code),
                }
            }
            drop(finish);
        };
        thread::Builder::new()
            .name("power".into())
            .spawn(work)
            .context("starting a thread")?;
        Ok(Self {
            requests: Some(requests),
            finished,
        })
    }

    pub fn request(&self, request: Request) {
        if let Some(requests) = &self.requests {
            // Fails only if the thread has crashed, which was logged.
            let _ = requests.send(request);
        }
    }
}

/// Waits for the requests that were made, because the last one may cancel a shutdown.
impl Drop for Power {
    fn drop(&mut self) {
        self.requests = None;
        // Returns when the thread ends, with an error because it never sends anything.
        let _ = self.finished.recv_timeout(TASK_TIMEOUT);
    }
}

/// Asks as the user on the screen. Only if nobody is logged on there, the service asks itself.
fn ask_windows(request: Request) -> Result<u32> {
    if let Some(session) = process::active_session() {
        if let Some(code) = run_user_task(session, request.task(), TASK_TIMEOUT)? {
            return Ok(code);
        }
    }
    Ok(request.make())
}

fn answer(code: Result<u32>) -> ShutDownAnswer {
    match code {
        Ok(0) => ShutDownAnswer::Accepted,
        Ok(code) if code == ERROR_SHUTDOWN_USERS_LOGGED_ON.0 => ShutDownAnswer::OtherUsersLoggedOn,
        Ok(code) => {
            log::error!("Windows does not shut down, error {code}");
            ShutDownAnswer::Failed
        }
        Err(e) => {
            log::error!("Windows could not be asked to shut down: {e}");
            ShutDownAnswer::Failed
        }
    }
}

fn log_cancelled(code: Result<u32>) {
    match code {
        Ok(0) => {}
        Ok(code) if code == ERROR_NO_SHUTDOWN_IN_PROGRESS.0 => {}
        Ok(code) => log::error!("The shutdown could not be cancelled, error {code}"),
        Err(e) => log::error!("The shutdown could not be cancelled: {e}"),
    }
}

/// Never calls [`Request::make`], which would shut this PC down.
#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{paths, win::process::start_like_this};

    const ASKED: Request = Request::ShutDown(ShutDownReason::Asked);
    const IDLE: Request = Request::ShutDown(ShutDownReason::Idle);

    #[test]
    fn tasks_have_names() {
        for request in Request::ALL {
            assert_eq!(Request::from_task(request.task()), Some(request));
        }
        assert_eq!(Request::from_task("restore-pointer"), None);
    }

    #[test]
    fn answers() {
        assert_eq!(answer(Ok(0)), ShutDownAnswer::Accepted);
        assert_eq!(answer(Ok(1191)), ShutDownAnswer::OtherUsersLoggedOn);
        assert_eq!(answer(Ok(5)), ShutDownAnswer::Failed);
        assert_eq!(
            answer(Err(Error::Other("x".into()))),
            ShutDownAnswer::Failed
        );
    }

    #[test]
    fn error_codes_survive_the_way_through_a_process() {
        let error = windows::core::Error::from(ERROR_SHUTDOWN_USERS_LOGGED_ON.to_hresult());
        let error = Err::<(), _>(error).context("test").unwrap_err();
        let code = code_of(&error);
        assert_eq!(code, 1191);
        assert_ne!(code_of(&Error::NewerConfig), 0);
        // Larger than a byte, which is all that a standard exit code holds.
        let cmd = paths::system_folder().join("cmd.exe");
        let process = start_like_this(&cmd, &format!("cmd /d /c exit {code}")).unwrap();
        let received = process.wait(Duration::from_secs(20)).unwrap();
        assert_eq!(answer(Ok(received)), ShutDownAnswer::OtherUsersLoggedOn);
    }

    #[test]
    fn one_after_the_other_and_none_is_lost() {
        let made = Arc::new(Mutex::new(Vec::new()));
        let (sender, events) = mpsc::sync_channel(10);
        let power = Power::with(sender, {
            let made = made.clone();
            move |request| {
                thread::sleep(Duration::from_millis(30));
                made.lock().unwrap().push(request);
                Ok(if request == ASKED { 1191 } else { 0 })
            }
        })
        .unwrap();
        for request in [ASKED, IDLE, Request::Cancel] {
            power.request(request);
        }
        drop(power);
        assert_eq!(*made.lock().unwrap(), [ASKED, IDLE, Request::Cancel]);
        let answers: Vec<_> = events
            .iter()
            .map(|event| match event {
                Event::ShutDownAnswered { reason, answer } => (reason, answer),
                _ => panic!("another event"),
            })
            .collect();
        assert_eq!(
            answers,
            [
                (ShutDownReason::Asked, ShutDownAnswer::OtherUsersLoggedOn),
                (ShutDownReason::Idle, ShutDownAnswer::Accepted)
            ]
        );
    }
}
