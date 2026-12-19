// SPDX-License-Identifier: Apache-2.0

//! Starts the agent in the session of the user and talks to it.

use std::{
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::Duration,
};

use super::director::{AgentHandle, AgentId, Event};
use crate::{
    agent::{restore_in_session, Command},
    error::Context,
    log, user_task,
    win::{self, pipe::Pipe, process, process::Process, sync::Event as Signal},
    Error, Result,
};

/// Nobody but SYSTEM can connect to the pipe: what comes through it is typed on the desktop of the user.
const PIPE_RIGHTS: &str = "D:P(A;;GA;;;SY)";
/// A PC that has just started is slow.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
/// Includes the time for restoring the cursor, which starts another process.
const END_TIMEOUT: Duration = Duration::from_secs(8);
/// Enough for a second of movement. More means that the agent hangs.
const MAX_WAITING: usize = 256;

struct Handle {
    commands: SyncSender<Outgoing>,
    process: Arc<Process>,
}

enum Outgoing {
    Command(Command),
    /// The agent has closed the pipe.
    Closed,
}

impl AgentHandle for Handle {
    fn send(&self, command: Command) -> bool {
        match self.commands.try_send(Outgoing::Command(command)) {
            Err(mpsc::TrySendError::Full(_)) => false,
            // If it has ended that is reported already.
            _ => true,
        }
    }

    fn terminate(&self) {
        self.process.terminate();
    }
}

/// Starts an agent. A thread looks after it and reports when it has ended.
pub fn start(id: AgentId, session: u32, events: SyncSender<Event>) -> Result<Box<dyn AgentHandle>> {
    let exe = std::env::current_exe().context("finding this program")?;
    let name = win::random_hex(16);
    // The pipe is there before the agent, so nobody can be faster and wait for the agent with a pipe of that name.
    let pipe = Pipe::create(&name, PIPE_RIGHTS)?;
    let command = win::command_line(&exe, &["--agent", &name]);
    let process = process::start_as_system(session, &exe, &command)?;
    log::info!("Started agent {id} in session {session}");
    supervise(id, pipe, process, events, move || restore(session))
}

/// Talks to an agent that has just been started, in a thread of its own. `restore` gives the user their pointer back when
/// the agent could not do it.
fn supervise(
    id: AgentId,
    pipe: Pipe,
    process: Process,
    events: SyncSender<Event>,
    restore: impl FnOnce() + Send + 'static,
) -> Result<Box<dyn AgentHandle>> {
    let process = Arc::new(process);
    let (sender, receiver) = mpsc::sync_channel(MAX_WAITING);
    let handle = Handle {
        commands: sender.clone(),
        process: process.clone(),
    };
    let guard = process.clone();
    thread::Builder::new()
        .name("agent".into())
        .spawn(move || {
            let result = look_after(id, &pipe, &process, &sender, receiver, &events);
            let result = result.and_then(|()| ended_well(&process));
            if let Err(e) = &result {
                log::warning!("Agent {id} did not end properly: {e}");
                process.terminate();
                process.wait(END_TIMEOUT);
                restore();
            }
            // The director is gone only if the service ends without waiting any longer.
            let _ = events.send(Event::AgentEnded { agent: id, result });
        })
        .inspect_err(|_| guard.terminate())
        .context("starting a thread")?;
    Ok(Box::new(handle))
}

/// Gives the user their pointer back, when the agent could not.
pub fn restore(session: u32) {
    match restore_in_session(session, user_task::RESTORE_POINTER) {
        Ok(()) => {}
        Err(e) => log::warning!("The pointer of the user could not be restored: {e}"),
    }
}

/// Passes on commands and reports until the agent was told to stop or has ended.
fn look_after(
    id: AgentId,
    pipe: &Pipe,
    process: &Process,
    sender: &SyncSender<Outgoing>,
    receiver: Receiver<Outgoing>,
    events: &SyncSender<Event>,
) -> Result<()> {
    pipe.accept(process.handle(), CONNECT_TIMEOUT)?;
    if pipe.client_process()? != process.id() {
        return Err(Error::Other(
            "another process has connected to the pipe".into(),
        ));
    }
    let end = Signal::new()?;
    thread::scope(|scope| {
        scope.spawn(|| {
            read_reports(id, pipe, &end, events);
            // Wakes up the loop below if it has nothing to send. It may have ended already.
            let _ = sender.try_send(Outgoing::Closed);
        });
        let result = send_commands(pipe, process, receiver);
        if result.is_ok() {
            // It may still write a report, and would take a closed pipe for a crash of the service.
            process.wait(END_TIMEOUT);
        }
        end.set();
        result
    })
}

fn read_reports(id: AgentId, pipe: &Pipe, end: &Signal, events: &SyncSender<Event>) {
    while let Ok(message) = pipe.read(end.handle()) {
        match serde_json::from_slice(&message) {
            Ok(report) => {
                let _ = events.send(Event::AgentReport { agent: id, report });
            }
            Err(e) => log::error!("Unknown report from the agent: {e}"),
        }
    }
}

fn send_commands(pipe: &Pipe, process: &Process, receiver: Receiver<Outgoing>) -> Result<()> {
    for outgoing in receiver {
        let Outgoing::Command(command) = outgoing else {
            return Ok(());
        };
        let last = command == Command::Stop;
        let message = serde_json::to_vec(&command)
            .map_err(|_| Error::Other("cannot write a command".into()))?;
        pipe.write(&message, process.handle(), WRITE_TIMEOUT)
            .context("sending to the agent")?;
        if last {
            break;
        }
    }
    Ok(())
}

/// For an agent that had its time to end.
fn ended_well(process: &Process) -> Result<()> {
    match process.wait(Duration::ZERO) {
        Some(0) => Ok(()),
        Some(code) => Err(Error::Other(format!("it ended with code {code:#x}"))),
        None => Err(Error::Other("it does not end".into())),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        process::exit,
        sync::atomic::{AtomicBool, Ordering},
    };

    use super::*;
    use crate::{
        agent::{
            injector::testing::Recorder, pointer::testing::FakePointer, serve, InputEvent, Report,
            Settings,
        },
        config::MouseButton,
    };

    /// Like the real one, but the user who runs the tests may connect too.
    const TEST_RIGHTS: &str = "D:P(A;;GA;;;SY)(A;;GA;;;OW)";
    const PATIENCE: Duration = Duration::from_secs(20);

    struct Agent {
        handle: Box<dyn AgentHandle>,
        events: Receiver<Event>,
        restored: Arc<AtomicBool>,
    }

    /// Starts a second process of the tests as the agent.
    fn start_child() -> Agent {
        let exe = std::env::current_exe().unwrap();
        let name = win::random_hex(16);
        let pipe = Pipe::create(&name, TEST_RIGHTS).unwrap();
        let test = "service::agents::tests::agent_process";
        let command = win::command_line(&exe, &["--ignored", "--exact", test, &name]);
        let process = process::start_like_this(&exe, &command).unwrap();
        let (sender, events) = mpsc::sync_channel(100);
        let restored = Arc::new(AtomicBool::new(false));
        let restore = {
            let restored = restored.clone();
            move || restored.store(true, Ordering::Relaxed)
        };
        Agent {
            handle: supervise(1, pipe, process, sender, restore).unwrap(),
            events,
            restored,
        }
    }

    #[test]
    #[ignore = "the agent for the tests below, which start it themselves"]
    fn agent_process() {
        let pipe = std::env::args().next_back().unwrap();
        let (recorder, pointer) = (Recorder::default(), FakePointer::default());
        let crash = Arc::new(|_: &str| exit(3));
        serve(
            &pipe,
            Box::new(recorder.clone()),
            Box::new(pointer.clone()),
            crash,
        )
        .unwrap();
        // However it ended, nothing is left pressed and the pointer is restored.
        let left = MouseButton::Left;
        let expected = [true, false].map(|pressed| InputEvent::Button {
            button: left,
            pressed,
        });
        assert_eq!(recorder.take(), expected);
        assert_eq!(pointer.calls(), ["show", "neutral", "restore all"]);
    }

    fn use_pointer(agent: &Agent) {
        assert!(agent.handle.send(Command::Settings(Settings {
            report_idle: true,
            ..Settings::default()
        })));
        assert!(agent.handle.send(Command::Connected(true)));
        assert!(agent.handle.send(Command::PointerVisible(true)));
        assert!(agent.handle.send(Command::Mouse {
            button: MouseButton::Left,
            pressed: true
        }));
        // Also proves that it works in the other direction. The screen saver is reported first.
        loop {
            match agent.events.recv_timeout(PATIENCE).unwrap() {
                Event::AgentReport {
                    agent: 1,
                    report: Report::Idle { .. },
                } => break,
                Event::AgentReport {
                    agent: 1,
                    report: Report::ScreenSaver { .. },
                } => {}
                _ => panic!("another event"),
            }
        }
    }

    fn end_of(agent: &Agent) -> Result<()> {
        loop {
            if let Event::AgentEnded { agent: 1, result } =
                agent.events.recv_timeout(PATIENCE).unwrap()
            {
                return result;
            }
        }
    }

    #[test]
    fn works_until_it_is_stopped() {
        let agent = start_child();
        use_pointer(&agent);
        assert!(agent.handle.send(Command::Stop));
        end_of(&agent).unwrap();
        assert!(
            !agent.restored.load(Ordering::Relaxed),
            "it did that itself"
        );
    }

    #[test]
    fn cleans_up_when_the_service_is_gone() {
        let exe = std::env::current_exe().unwrap();
        let name = win::random_hex(16);
        let pipe = Pipe::create(&name, TEST_RIGHTS).unwrap();
        let test = "service::agents::tests::agent_process";
        let command = win::command_line(&exe, &["--ignored", "--exact", test, &name]);
        let process = process::start_like_this(&exe, &command).unwrap();
        pipe.accept(process.handle(), PATIENCE).unwrap();
        let mouse = Command::Mouse {
            button: MouseButton::Left,
            pressed: true,
        };
        for command in [
            Command::Connected(true),
            Command::PointerVisible(true),
            mouse,
        ] {
            pipe.write(
                &serde_json::to_vec(&command).unwrap(),
                process.handle(),
                PATIENCE,
            )
            .unwrap();
        }
        // The cursor has to be shown before it can be restored.
        assert!(process.wait(Duration::from_millis(500)).is_none());
        drop(pipe);
        assert_eq!(process.wait(PATIENCE), Some(0));
    }

    #[test]
    fn crashes_are_noticed_and_cleaned_up() {
        let agent = start_child();
        use_pointer(&agent);
        // Lets the test agent end at once.
        assert!(agent.handle.send(Command::Run {
            command: "crash".into()
        }));
        assert!(end_of(&agent).is_err());
        assert!(agent.restored.load(Ordering::Relaxed));
        // Nobody reads this any more, but it is not the fault of an agent that hangs.
        assert!(agent.handle.send(Command::Connected(false)));
    }

    #[test]
    fn programs_that_do_not_connect_are_noticed() {
        let cmd = crate::paths::system_folder().join("cmd.exe");
        let process = process::start_like_this(&cmd, "cmd /d /c exit 0").unwrap();
        let pipe = Pipe::create(&win::random_hex(16), TEST_RIGHTS).unwrap();
        let (sender, events) = mpsc::sync_channel(100);
        let _handle = supervise(1, pipe, process, sender, || {}).unwrap();
        let event = events.recv_timeout(PATIENCE).unwrap();
        assert!(matches!(event, Event::AgentEnded { result: Err(_), .. }));
    }
}
