// SPDX-License-Identifier: Apache-2.0

//! The part that works on the desktop of the user: input, cursor, commands.
//!
//! The service starts it as SYSTEM in the session of the user, because only SYSTEM can give input to programs with
//! administrator rights, to the questions for them and to the logon screen. It does nothing on its own, everything comes
//! from the service through a pipe. When the pipe breaks it cleans up and ends.

mod command;
pub(crate) mod cursor;
pub(crate) mod injector;
mod input;
mod playout;
pub(crate) mod pointer;
mod worker;

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

use windows::{
    core::BOOL,
    Win32::{
        System::{
            SystemInformation::GetTickCount,
            Threading::{
                GetCurrentProcess, GetCurrentThread, SetPriorityClass, SetThreadPriority,
                HIGH_PRIORITY_CLASS, THREAD_PRIORITY_TIME_CRITICAL,
            },
        },
        UI::{
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::{
                SystemParametersInfoW, SPI_GETSCREENSAVERRUNNING,
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
            },
        },
    },
};

pub(crate) use self::{
    command::{Command, Report, Settings},
    input::WindowsInput,
    worker::{run as work, Queue, RunCommand, Surroundings},
};
pub use self::{
    injector::{InputEvent, InputSink},
    pointer::PointerControl,
};
use crate::{
    error::Context,
    log, paths, user_task,
    win::{
        command_line,
        pipe::Pipe,
        process::{self, Process},
        sync::Event,
    },
    Error, Result,
};

/// A task of the user changes a few settings. If it takes longer, something is wrong.
const USER_TASK_TIMEOUT: Duration = Duration::from_secs(5);
const REPORT_INTERVAL: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(3);

/// Runs the agent. `pipe` is the name the service gave it. Returns when the service wants it to end or is gone.
pub fn run(pipe: &str) -> Result<()> {
    if let Err(e) = log::to_file("agent") {
        // Happens when started by hand by somebody without the rights. Then the pipe will not work either.
        eprintln!("{e}");
    }
    log::log_panics();
    prepare_process();

    let session = own_session()?;
    log::info!("Started in session {session}");
    let result = serve(
        pipe,
        Box::new(WindowsInput::new()),
        Box::new(SessionPointer { session }),
        Arc::new(move |command| run_as_user(session, command)),
    );
    log::info!("Ended");
    result
}

/// Works for the service at the other end of the pipe.
pub(crate) fn serve(
    pipe: &str,
    sink: Box<dyn InputSink>,
    pointer: Box<dyn PointerControl>,
    run_command: Arc<RunCommand>,
) -> Result<()> {
    let pipe = Arc::new(Pipe::connect(pipe)?);
    let end = Arc::new(Event::new()?);
    let queue = Queue::new()?;
    thread::Builder::new()
        .name("pipe".into())
        .spawn({
            let (pipe, end, queue) = (pipe.clone(), end.clone(), queue.clone());
            move || read_commands(&pipe, &end, &queue)
        })
        .context("starting a thread")?;

    let report_idle = Arc::new(AtomicBool::new(false));
    start_reports(pipe, end.clone(), report_idle.clone())?;
    let report_idle = Box::new(move |on| report_idle.store(on, Ordering::Relaxed));
    let surroundings = Surroundings {
        sink,
        pointer,
        run_command,
        report_idle,
    };
    let result = work(&queue, surroundings);
    end.set();
    result
}

/// The cursor has to glide also while a game uses the whole processor. What cannot be set only makes it a little worse.
fn prepare_process() {
    // SAFETY: These functions have no requirements, the handles are always valid.
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        // Without it Windows would lie about the size of the screen. Fails if the manifest says the same already.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn read_commands(pipe: &Pipe, end: &Event, queue: &Queue) {
    loop {
        match pipe.read(end.handle()) {
            Ok(message) => match serde_json::from_slice(&message) {
                Ok(command) => queue.push(command),
                // Cannot happen between two parts of the same program. The message is not logged, it could be typed text.
                Err(e) => log::error!("Unknown command from the service, in column {}", e.column()),
            },
            Err(_) => {
                // The service told us to stop before, or it has crashed. Either way nobody is in control any more.
                queue.push(Command::Stop);
                return;
            }
        }
    }
}

fn start_reports(pipe: Arc<Pipe>, end: Arc<Event>, wanted: Arc<AtomicBool>) -> Result<()> {
    let work = move || {
        let mut reports = Reports::default();
        while crate::win::sync::wait_any(&[end.handle()], Some(REPORT_INTERVAL)).is_none() {
            for report in reports.due(wanted.load(Ordering::Relaxed)) {
                let message = serde_json::to_vec(&report).unwrap_or_default();
                if pipe.write(&message, end.handle(), WRITE_TIMEOUT).is_err() {
                    return;
                }
            }
        }
    };
    thread::Builder::new()
        .name("reports".into())
        .spawn(work)
        .context("starting a thread")?;
    Ok(())
}

/// What the agent tells the service about the session, every [`REPORT_INTERVAL`].
#[derive(Default)]
pub(crate) struct Reports {
    screen_saver: Option<bool>,
}

impl Reports {
    /// `idle` says whether the service wants to know how long nobody used the PC.
    pub(crate) fn due(&mut self, idle: bool) -> Vec<Report> {
        let mut reports = Vec::new();
        let running = screen_saver_runs();
        if self.screen_saver != Some(running) {
            self.screen_saver = Some(running);
            reports.push(Report::ScreenSaver { running });
        }
        if idle {
            reports.push(Report::Idle {
                seconds: idle_seconds(),
            });
        }
        reports
    }
}

fn screen_saver_runs() -> bool {
    let mut running = BOOL::default();
    // SAFETY: This action writes a BOOL to the pointer.
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some(std::ptr::from_mut(&mut running).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    result.is_ok() && running.as_bool()
}

/// Time since the last input in this session.
pub(crate) fn idle_seconds() -> u32 {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The structure has its size set.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return 0;
    }
    // SAFETY: Has no requirements. Both times start again at zero after 49 days, the difference is right anyway.
    unsafe { GetTickCount() }.wrapping_sub(info.dwTime) / 1000
}

fn own_session() -> Result<u32> {
    process::session_of(std::process::id())
}

/// Changes the pointer of the session this process is in, and restores it as its user.
struct SessionPointer {
    session: u32,
}

impl PointerControl for SessionPointer {
    fn show_app_cursor(&mut self, size: u8) -> Result<()> {
        cursor::show(size)
    }

    fn set_neutral_speed(&mut self) -> Result<()> {
        cursor::set_neutral_speed()
    }

    fn restore_all(&mut self) -> Result<()> {
        restore_in_session(self.session, user_task::RESTORE_POINTER)
    }

    fn restore_speed(&mut self) -> Result<()> {
        restore_in_session(self.session, user_task::RESTORE_SPEED)
    }

    fn cursor_size(&mut self, size: u8) -> u32 {
        cursor::wanted_size(size)
    }
}

/// Runs a task that has to succeed, as the user of a session. If nobody is logged on there, as SYSTEM in that session: the
/// logon screen belongs to SYSTEM.
pub(crate) fn restore_in_session(session: u32, task: &str) -> Result<()> {
    let code = match run_user_task(session, task, USER_TASK_TIMEOUT)? {
        Some(code) => code,
        None => {
            let exe = std::env::current_exe().context("finding this program")?;
            let command = command_line(&exe, &["--user-task", task]);
            let process = process::start_as_system(session, &exe, &command)?;
            wait_for_task(&process, task, USER_TASK_TIMEOUT)?
        }
    };
    match code {
        0 => Ok(()),
        code => Err(Error::Other(format!(
            "the task {task} failed with code {code:#x}"
        ))),
    }
}

/// Runs a [`user_task`] as the user of a session and waits for it. Returns its exit code, or `None` if nobody is logged on
/// there.
pub(crate) fn run_user_task(session: u32, task: &str, timeout: Duration) -> Result<Option<u32>> {
    let exe = std::env::current_exe().context("finding this program")?;
    let command = command_line(&exe, &["--user-task", task]);
    let Some(process) = process::start_as_user(session, &exe, &command)? else {
        return Ok(None);
    };
    wait_for_task(&process, task, timeout).map(Some)
}

fn wait_for_task(process: &Process, task: &str, timeout: Duration) -> Result<u32> {
    process.wait(timeout).ok_or_else(|| {
        process.terminate();
        Error::Other(format!("the task {task} does not end"))
    })
}

/// Runs a command line of the user, as the user. Never as SYSTEM: if nobody is logged on, nothing happens.
fn run_as_user(session: u32, command: &str) -> Result<()> {
    let start = |exe: &std::path::Path, line: &str| process::start_as_user(session, exe, line);
    match run_in_cmd(command, start)? {
        Some(_) => Ok(()),
        None => Err(Error::Other("nobody is logged on".into())),
    }
}

/// Through cmd.exe, so that everything works that works in its window, such as `start` or a batch file.
pub(crate) fn run_in_cmd<T>(
    command: &str,
    start: impl FnOnce(&std::path::Path, &str) -> Result<T>,
) -> Result<T> {
    let cmd = paths::system_folder().join("cmd.exe");
    start(&cmd, &cmd_line(&cmd, command))
}

pub(crate) fn run_like_this(command: &str) -> Result<Process> {
    run_in_cmd(command, process::start_like_this)
}

/// With /s, cmd removes the first and the last quote and leaves the rest as it is. With /d it ignores commands in the
/// registry that would run before.
fn cmd_line(cmd: &std::path::Path, command: &str) -> String {
    format!("\"{}\" /d /s /c \"{command}\"", cmd.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::testing::TempFolder;

    #[test]
    fn commands_with_quotes() {
        let folder = TempFolder::new();
        let file = folder.path().join("with space.txt");
        let process = run_like_this(&format!("echo \"a b\"> \"{}\"", file.display())).unwrap();
        assert_eq!(process.wait(Duration::from_secs(20)), Some(0));
        assert_eq!(std::fs::read_to_string(file).unwrap().trim(), "\"a b\"");
    }

    #[test]
    fn only_with_a_pipe() {
        assert!(Pipe::connect("0123").is_err());
        assert!(own_session().is_ok());
        idle_seconds();
    }
}
