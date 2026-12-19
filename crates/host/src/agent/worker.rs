// SPDX-License-Identifier: Apache-2.0

//! The loop that carries out the commands of the service. It is the same for the agent and for running without the service.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use super::{
    command::Command,
    injector::{Injector, InputSink},
    pointer::{Pointer, PointerControl},
};
use crate::{
    log,
    win::sync::{wait_any, Event, PreciseTimer},
    Result,
};

/// How often the cursor moves on.
const STEP: Duration = Duration::from_millis(1);
/// More than that is not waiting anywhere. Whoever sends has to wait then.
const MAX_WAITING: usize = 1024;

/// Commands on their way to the worker.
pub struct Queue {
    commands: Mutex<VecDeque<Command>>,
    /// Signalled while there are commands.
    ready: Event,
    room: Condvar,
}

impl Queue {
    pub fn new() -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            commands: Mutex::default(),
            ready: Event::new()?,
            room: Condvar::new(),
        }))
    }

    /// Waits if too many commands are waiting already.
    pub fn push(&self, command: Command) {
        let mut commands = self.lock();
        while commands.len() >= MAX_WAITING {
            commands = self
                .room
                .wait(commands)
                .unwrap_or_else(PoisonError::into_inner);
        }
        commands.push_back(command);
        self.ready.set();
    }

    fn take_all(&self) -> VecDeque<Command> {
        let mut commands = self.lock();
        self.ready.reset();
        self.room.notify_all();
        std::mem::take(&mut commands)
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<Command>> {
        self.commands.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub type RunCommand = dyn Fn(&str) -> Result<()> + Send + Sync;

/// What the worker needs from its surroundings.
pub struct Surroundings {
    pub sink: Box<dyn InputSink>,
    pub pointer: Box<dyn PointerControl>,
    /// Runs a command line as the user.
    pub run_command: Arc<RunCommand>,
    /// Called with [`super::command::Settings::report_idle`].
    pub report_idle: Box<dyn FnMut(bool) + Send>,
}

/// Works until [`Command::Stop`]. After that nothing is pressed and the user has their cursor back.
pub fn run(queue: &Queue, surroundings: Surroundings) -> Result<()> {
    let Surroundings {
        sink,
        pointer,
        run_command,
        mut report_idle,
    } = surroundings;
    let timer = PreciseTimer::new()?;
    let mut injector = Injector::new(sink);
    let pointer = Pointer::new(pointer)?;
    let start = Instant::now();
    let mut next_step = Duration::ZERO;
    loop {
        if injector.is_moving() {
            // Counted from the last step, so that the time for a step does not add up. But nothing is caught up.
            next_step = (next_step + STEP).max(start.elapsed());
            timer.start(next_step.saturating_sub(start.elapsed()))?;
            wait_any(&[queue.ready.handle(), timer.handle()], None);
        } else {
            wait_any(&[queue.ready.handle()], None);
        }
        for command in queue.take_all() {
            injector.handle(&command, start.elapsed());
            match command {
                Command::Settings(settings) => {
                    pointer.set_keep_cursor(settings.keep_cursor);
                    pointer.set_size(settings.pointer_size);
                    report_idle(settings.report_idle);
                }
                Command::Connected(connected) => pointer.set_connected(connected),
                Command::PointerVisible(visible) => pointer.set_visible(visible),
                Command::SessionChanged => pointer.session_changed(),
                Command::Run { command } => run_aside(&run_command, command),
                Command::Stop => {
                    injector.release_all();
                    return pointer.finish();
                }
                _ => {}
            }
        }
        injector.step(start.elapsed());
    }
}

/// Starting a program takes long enough to make the cursor stutter.
fn run_aside(run_command: &Arc<RunCommand>, command: String) {
    let run_command = run_command.clone();
    let work = move || {
        if let Err(e) = run_command(&command) {
            log::warning!("The command of a button does not start: {e}");
        }
    };
    if let Err(e) = thread::Builder::new().name("command".into()).spawn(work) {
        log::error!("Cannot start a thread for a command: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::{
        super::{
            command::Settings,
            injector::{testing::Recorder, InputEvent},
            pointer::testing::FakePointer,
        },
        *,
    };
    use crate::config::{MotionBuffer, MouseButton};

    #[test]
    fn works_and_stops() {
        let (recorder, pointer) = (Recorder::default(), FakePointer::default());
        let (commands, started) = mpsc::channel();
        let queue = Queue::new().unwrap();
        let worker = thread::spawn({
            let (queue, recorder, pointer) = (queue.clone(), recorder.clone(), pointer.clone());
            move || {
                let surroundings = Surroundings {
                    sink: Box::new(recorder),
                    pointer: Box::new(pointer),
                    run_command: Arc::new(move |command: &str| {
                        commands.send(command.to_owned()).unwrap();
                        Ok(())
                    }),
                    report_idle: Box::new(|_| {}),
                };
                run(&queue, surroundings).unwrap();
            }
        });
        queue.push(Command::Settings(Settings {
            motion_buffer: MotionBuffer::Fixed(100),
            ..Settings::default()
        }));
        queue.push(Command::Connected(true));
        queue.push(Command::PointerVisible(true));
        queue.push(Command::Run {
            command: "notepad".into(),
        });
        let begin = Instant::now();
        // Measured every 10 ms and sent at once.
        for i in 0..10 {
            let measured = Some(i * 10_000);
            queue.push(Command::Move {
                dx: 30,
                dy: 0,
                measured,
            });
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            started.recv_timeout(Duration::from_secs(5)).unwrap(),
            "notepad"
        );

        let mut moves = Vec::new();
        let total = |moves: &[InputEvent]| -> i32 {
            moves
                .iter()
                .map(|e| {
                    if let InputEvent::Move { dx, .. } = e {
                        *dx
                    } else {
                        0
                    }
                })
                .sum()
        };
        while total(&moves) < 300 {
            assert!(begin.elapsed() < Duration::from_secs(10));
            moves.extend(recorder.take());
            thread::sleep(STEP);
        }
        assert!(begin.elapsed() >= Duration::from_millis(100), "it waited");
        assert!(moves.len() > 30, "{} steps are not smooth", moves.len());

        queue.push(Command::Mouse {
            button: MouseButton::Left,
            pressed: true,
        });
        queue.push(Command::Stop);
        worker.join().unwrap();
        assert_eq!(
            recorder.take().last(),
            Some(&InputEvent::Button {
                button: MouseButton::Left,
                pressed: false
            })
        );
        assert_eq!(pointer.calls(), ["show", "neutral", "restore all"]);
    }
}
