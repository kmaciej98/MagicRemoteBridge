// SPDX-License-Identifier: Apache-2.0

//! The service and the agent in one ordinary process, for development and tests.
//!
//! The network side, the decisions and the work of the agent are the real ones. What differs is everything that needs
//! SYSTEM: there is no other process, and the PC is never shut down.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, SyncSender},
        Arc, Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use crate::{
    agent::{
        self, cursor, Command, InputEvent, InputSink, PointerControl, Queue, Report, Surroundings,
        WindowsInput,
    },
    config::Config,
    error::Context,
    log,
    service::{
        director::{AgentHandle, AgentId, Director, Event, Host, ShutDownReason},
        Network,
    },
    status::Published,
    user_task,
    win::sync::Event as Signal,
    Error, Result,
};

/// What happens to the input and the pointer.
pub struct Output {
    pub input: Box<dyn InputSink>,
    pub pointer: Box<dyn PointerControl>,
    /// Gets the commands that are bound to buttons.
    pub run_command: Box<dyn Fn(&str) + Send + Sync>,
}

impl Output {
    /// Controls this PC. What has administrator rights does not react, because this process has none.
    pub fn windows() -> Self {
        Self {
            input: Box::new(WindowsInput::new()),
            pointer: Box::new(OwnPointer),
            run_command: Box::new(|command| {
                if let Err(e) = agent::run_like_this(command) {
                    log::warning!("The command does not start: {e}");
                }
            }),
        }
    }

    /// Only prints what would happen.
    pub fn console() -> Self {
        Self {
            input: Box::new(Console),
            pointer: Box::new(Console),
            run_command: Box::new(|command| println!("run {command}")),
        }
    }
}

/// Runs until the process ends, and controls this PC. The settings are only read once. Ctrl+C or closing the console
/// leaves the pointer as it is at that moment, so stop it by disconnecting the TV first, or use [`start`].
pub fn run(config_path: &Path) -> Result<()> {
    run_with(config_path, Output::windows())
}

pub fn run_with(config_path: &Path, output: Output) -> Result<()> {
    log::to_console();
    let running = start(config_path, output)?;
    log::info!("Press Enter to stop");
    // Waits for a line, or forever if there is no console.
    if std::io::stdin().read_line(&mut String::new()).unwrap_or(0) == 0 {
        loop {
            thread::park();
        }
    }
    running.stop();
    Ok(())
}

/// A service that runs inside this process. Port 0 in the settings lets Windows choose one.
pub struct Running {
    address: SocketAddr,
    events: SyncSender<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// Reads the settings again.
    pub fn reload(&self) {
        // Fails only if the thread has crashed, which `stop` reports.
        let _ = self.events.send(Event::Reload);
    }

    /// Returns when nothing is pressed any more and the pointer is restored.
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop {
            windows_ends: false,
        });
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                log::error!("The service has crashed");
            }
        }
    }
}

pub fn start(config_path: &Path, output: Output) -> Result<Running> {
    let (events, receiver) = mpsc::sync_channel(1024);
    let (listening, address) = mpsc::channel();
    let host = DevHost {
        config_path: config_path.to_owned(),
        events: events.clone(),
        network: None,
        listening,
        output: Arc::new(Mutex::new(output)),
    };
    // The first time here, so that the caller gets the error.
    Config::load_from(config_path)?;
    let thread = thread::Builder::new()
        .name("director".into())
        .spawn(move || Director::new(host).run(&receiver))
        .context("starting a thread")?;
    let mut running = Running {
        address: SocketAddr::from(([0, 0, 0, 0], 0)),
        events,
        thread: Some(thread),
    };
    running.address = address
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| Error::Other("the port cannot be opened, another program uses it".into()))?;
    Ok(running)
}

struct DevHost {
    config_path: PathBuf,
    events: SyncSender<Event>,
    network: Option<Network>,
    listening: mpsc::Sender<SocketAddr>,
    /// Goes from one agent to the next, because there can be several one after the other.
    output: Arc<Mutex<Output>>,
}

impl Host for DevHost {
    fn load_config(&mut self) -> Result<Config> {
        Config::load_from(&self.config_path)
    }

    fn configure(&mut self, config: &Arc<Config>) {
        let listening = self.listening.clone();
        // Nobody asks for the address after the first time.
        let report = move |address| {
            let _ = listening.send(address);
        };
        if let Err(e) = Network::configure(&mut self.network, config, &self.events, report) {
            log::error!("The network side does not start: {e}");
        }
    }

    fn active_session(&self) -> Option<u32> {
        Some(0)
    }

    fn stops_for_sleep(&self) -> bool {
        false
    }

    fn start_agent(&mut self, id: AgentId, _session: u32) -> Result<Box<dyn AgentHandle>> {
        let (queue, end) = (Queue::new()?, Arc::new(Signal::new()?));
        let surroundings = {
            let output = self.output.clone();
            let (wanted, events) = (Arc::new(Mutex::new(false)), self.events.clone());
            start_reports(id, wanted.clone(), end.clone(), events)?;
            Surroundings {
                sink: Box::new(Shared(self.output.clone())),
                pointer: Box::new(Shared(self.output.clone())),
                run_command: Arc::new(move |command| {
                    (lock(&output).run_command)(command);
                    Ok(())
                }),
                report_idle: Box::new(move |on| {
                    *wanted.lock().unwrap_or_else(PoisonError::into_inner) = on
                }),
            }
        };
        let (events, for_agent) = (self.events.clone(), queue.clone());
        thread::Builder::new()
            .name("agent".into())
            .spawn(move || {
                let result = agent::work(&for_agent, surroundings);
                end.set();
                let _ = events.send(Event::AgentEnded { agent: id, result });
            })
            .context("starting a thread")?;
        Ok(Box::new(LocalAgent(queue)))
    }

    fn shut_down(&mut self, reason: ShutDownReason) {
        log::info!("The PC would shut down now: {reason:?}");
    }

    fn cancel_shut_down(&mut self) {
        log::info!("The PC would not shut down any more");
    }

    fn start_tray(&mut self) {}

    fn publish(&mut self, status: &Published) {
        log::info!("{status:?}");
    }
}

fn start_reports(
    agent: AgentId,
    wanted: Arc<Mutex<bool>>,
    end: Arc<Signal>,
    events: SyncSender<Event>,
) -> Result<()> {
    let work = move || {
        while crate::win::sync::wait_any(&[end.handle()], Some(Duration::from_secs(1))).is_none() {
            if *wanted.lock().unwrap_or_else(PoisonError::into_inner) {
                let report = Report::Idle {
                    seconds: agent::idle_seconds(),
                };
                let _ = events.send(Event::AgentReport { agent, report });
            }
        }
    };
    thread::Builder::new()
        .name("reports".into())
        .spawn(work)
        .context("starting a thread")
        .map(drop)
}

struct LocalAgent(Arc<Queue>);

impl AgentHandle for LocalAgent {
    fn send(&self, command: Command) -> bool {
        self.0.push(command);
        true
    }

    fn terminate(&self) {}
}

fn lock(output: &Mutex<Output>) -> std::sync::MutexGuard<'_, Output> {
    output.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The output of this run, for one agent.
struct Shared(Arc<Mutex<Output>>);

impl InputSink for Shared {
    fn send(&mut self, events: &[InputEvent]) {
        lock(&self.0).input.send(events);
    }
}

impl PointerControl for Shared {
    fn show_app_cursor(&mut self, size: u8) -> Result<()> {
        lock(&self.0).pointer.show_app_cursor(size)
    }

    fn set_neutral_speed(&mut self) -> Result<()> {
        lock(&self.0).pointer.set_neutral_speed()
    }

    fn restore_all(&mut self) -> Result<()> {
        lock(&self.0).pointer.restore_all()
    }

    fn restore_speed(&mut self) -> Result<()> {
        lock(&self.0).pointer.restore_speed()
    }

    fn cursor_size(&mut self, size: u8) -> u32 {
        lock(&self.0).pointer.cursor_size(size)
    }
}

/// The pointer of the user who runs this.
struct OwnPointer;

impl PointerControl for OwnPointer {
    fn show_app_cursor(&mut self, size: u8) -> Result<()> {
        cursor::show(size)
    }

    fn set_neutral_speed(&mut self) -> Result<()> {
        cursor::set_neutral_speed()
    }

    fn restore_all(&mut self) -> Result<()> {
        user_task::run(user_task::RESTORE_POINTER)
    }

    fn restore_speed(&mut self) -> Result<()> {
        user_task::run(user_task::RESTORE_SPEED)
    }

    fn cursor_size(&mut self, size: u8) -> u32 {
        cursor::wanted_size(size)
    }
}

/// Any size, because nothing is shown.
const CURSOR_SIZE: u32 = 64;

struct Console;

impl InputSink for Console {
    fn send(&mut self, events: &[InputEvent]) {
        for event in events {
            println!("{event:?}");
        }
    }
}

impl PointerControl for Console {
    fn show_app_cursor(&mut self, size: u8) -> Result<()> {
        println!("show the cursor of the app, {size} %");
        Ok(())
    }

    fn set_neutral_speed(&mut self) -> Result<()> {
        println!("neutral pointer speed");
        Ok(())
    }

    fn restore_all(&mut self) -> Result<()> {
        println!("restore the cursor and the pointer speed of the user");
        Ok(())
    }

    fn restore_speed(&mut self) -> Result<()> {
        println!("restore the pointer speed of the user");
        Ok(())
    }

    fn cursor_size(&mut self, _size: u8) -> u32 {
        CURSOR_SIZE
    }
}
