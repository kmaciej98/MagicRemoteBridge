// SPDX-License-Identifier: Apache-2.0

//! The middle of the service: one thread that gets every event and decides what happens.
//!
//! It never waits for anything but the next event. Everything slow happens in other threads, which report back.

use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{
        mpsc::{Receiver, RecvTimeoutError},
        Arc,
    },
    time::{Duration, Instant},
};

use mrb_link::{KeyId, PcMessage, TvMessage};

use super::{
    idle::{AutoShutDown, Decision},
    mapping::{ConnectionId, Effect, Mapper},
    pressed::Pressed,
};
use crate::{
    agent::{Command, Report, Settings},
    config::Config,
    log,
    status::{ConnectedTv, Problem, Published},
    Result,
};

/// TVs come back quickly, for example after somebody looked at another channel. Starting the agent again is not free.
const AGENT_LINGER: Duration = Duration::from_secs(30);
/// An agent that ran this long was fine. The next crash counts as the first one.
const AGENT_STABLE: Duration = Duration::from_secs(30);
const RETRY_DELAYS: [Duration; 5] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];
/// From this many crashes in a row on, the user is told.
const FAILURES_TO_REPORT: usize = 3;
/// How often to look for a session while there is none. Windows also reports it, but maybe a little too early.
const SESSION_INTERVAL: Duration = Duration::from_secs(1);
/// A TV with a wrong key tries again all the time. When it stops, the problem is over.
const UNKNOWN_TV_INTERVAL: Duration = Duration::from_secs(60);
/// How long to tell that the PC did not shut down, for a user who comes back later.
const REFUSAL_INTERVAL: Duration = Duration::from_secs(3600);
/// Longer than an agent needs to restore everything. With the time for cancelling a shutdown, the service stops well before
/// the setup gives up waiting.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

pub type AgentId = u64;

pub enum Event {
    TvConnected {
        connection: ConnectionId,
        tv: String,
        key: KeyId,
        link: Box<dyn TvLink>,
    },
    TvMessage {
        connection: ConnectionId,
        message: TvMessage,
    },
    TvDisconnected {
        connection: ConnectionId,
    },
    /// A TV whose key is not known.
    UnknownTv(IpAddr),
    /// A TV whose app speaks an older version of the protocol.
    TvAppOutdated(IpAddr),
    /// Whether the screens of the PC are on. Dimmed counts as off.
    ConsoleDisplay {
        on: bool,
    },
    /// What is wrong with the network now.
    Network(Option<Problem>),
    AgentReport {
        agent: AgentId,
        report: Report,
    },
    /// The agent has ended and the pointer of the user is restored, whoever did it.
    AgentEnded {
        agent: AgentId,
        result: Result<()>,
    },
    /// Another session may be on the screens.
    SessionChanged,
    /// Somebody logged on or unlocked a session.
    LoggedOn,
    /// The PC is about to sleep.
    Suspend,
    Reload,
    StartTray,
    /// What Windows said to [`Host::shut_down`].
    ShutDownAnswered {
        reason: ShutDownReason,
        answer: ShutDownAnswer,
    },
    /// The service has to end, maybe because Windows shuts down.
    Stop {
        windows_ends: bool,
    },
}

/// The way back to a TV.
pub trait TvLink: Send {
    fn send(&self, message: PcMessage);
    /// The connection reports [`Event::TvDisconnected`] afterwards.
    fn close(&self);
}

/// A running agent. It reports [`Event::AgentEnded`] exactly once, whatever happens to it.
pub trait AgentHandle: Send {
    /// Returns false if the agent does not keep up, which means that it hangs.
    fn send(&self, command: Command) -> bool;
    fn terminate(&self);
}

/// What the director needs from Windows.
pub trait Host {
    fn load_config(&mut self) -> Result<Config>;
    /// Uses another configuration for the network side.
    fn configure(&mut self, config: &Arc<Config>);
    fn active_session(&self) -> Option<u32>;
    /// Whether the service should end before the PC sleeps, because it was not meant to start with Windows. Windows could
    /// otherwise wake it up with a fast startup.
    fn stops_for_sleep(&self) -> bool;
    fn start_agent(&mut self, id: AgentId, session: u32) -> Result<Box<dyn AgentHandle>>;
    /// Does not wait. The answer is an [`Event::ShutDownAnswered`], unless it is certain that Windows agrees.
    fn shut_down(&mut self, reason: ShutDownReason);
    fn cancel_shut_down(&mut self);
    fn start_tray(&mut self);
    fn publish(&mut self, status: &Published);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutDownReason {
    /// The user confirmed it on the TV. Now.
    Asked,
    /// Nobody used the PC for a long time. With a warning.
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutDownAnswer {
    Accepted,
    /// Windows refuses, because they could lose their work.
    OtherUsersLoggedOn,
    /// For another reason, which is in the log.
    Failed,
}

struct Tv {
    connection: ConnectionId,
    id: String,
    key: KeyId,
    link: Box<dyn TvLink>,
    pointer_visible: bool,
    asked_to_shut_down: bool,
}

struct Agent {
    id: AgentId,
    session: u32,
    started: Instant,
    handle: Box<dyn AgentHandle>,
    pressed: Pressed,
}

/// An agent that was told to end.
struct Ending {
    id: AgentId,
    session: u32,
    /// Released by the agent, unless it ends badly.
    pressed: Pressed,
}

#[derive(Default)]
struct Problems {
    config: Option<Problem>,
    network: Option<Problem>,
    input: Option<Problem>,
    unknown_tv: Option<(IpAddr, Instant)>,
    tv_app_outdated: Option<(IpAddr, Instant)>,
    shut_down_refused: Option<Instant>,
}

pub struct Director<H> {
    host: H,
    config: Arc<Config>,
    tvs: Vec<Tv>,
    mapper: Mapper,
    agent: Option<Agent>,
    next_agent: AgentId,
    /// A new agent in the same session has to wait for these.
    ending: Vec<Ending>,
    /// What agents that ended badly may have left pressed, by session. The next agent there lets go of it, and one is
    /// started only for that if no TV is connected.
    stuck: BTreeMap<u32, Pressed>,
    /// What the TVs know about the screens of the PC, so that they can start their own screen saver when the PC does.
    display_on: bool,
    screen_saver: bool,
    display_active: bool,
    /// Set when the service has to end without being told by Windows.
    ending_service: bool,
    /// The agent stays until then, although no TV is connected.
    linger_until: Option<Instant>,
    failures: usize,
    retry_at: Option<Instant>,
    idle: AutoShutDown,
    problems: Problems,
    published: Option<Published>,
}

impl<H: Host> Director<H> {
    pub fn new(host: H) -> Self {
        let mut director = Self {
            host,
            config: Arc::default(),
            tvs: Vec::new(),
            mapper: Mapper::default(),
            agent: None,
            next_agent: 1,
            ending: Vec::new(),
            stuck: BTreeMap::new(),
            display_on: true,
            screen_saver: false,
            display_active: true,
            ending_service: false,
            linger_until: None,
            failures: 0,
            retry_at: None,
            idle: AutoShutDown::default(),
            problems: Problems::default(),
            published: None,
        };
        director.reload(Instant::now());
        director.publish();
        director
    }

    /// Works until [`Event::Stop`], and then until everything is as it was before.
    pub fn run(mut self, events: &Receiver<Event>) {
        let windows_ends = loop {
            let event = match self.next_deadline() {
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match event {
                Ok(Event::Stop { windows_ends }) => break windows_ends,
                Err(RecvTimeoutError::Disconnected) => break false,
                Ok(event) => self.handle(event, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.ending_service {
                break false;
            }
            self.tick(Instant::now());
        };
        self.stop(events, windows_ends);
    }

    fn stop(&mut self, events: &Receiver<Event>, windows_ends: bool) {
        self.tvs.iter().for_each(|tv| tv.link.close());
        self.tvs.clear();
        self.stop_agent();
        self.idle.set_connected(Instant::now(), false);
        if !windows_ends {
            // Nobody could cancel it later. If Windows ends already it is too late for that.
            self.decide_about_shut_down(None, Instant::now());
        }
        let deadline = Instant::now() + STOP_TIMEOUT;
        while !self.ending.is_empty() {
            match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::AgentEnded { agent, .. }) => self.ending.retain(|e| e.id != agent),
                // The connections still report their end. Nobody else can connect any more when they are refused here.
                Ok(Event::TvConnected { link, .. }) => link.close(),
                Ok(_) => {}
                Err(_) => {
                    log::error!("The agent does not end");
                    break;
                }
            }
        }
        self.publish();
    }

    /// When to call [`Self::tick`] although nothing happens.
    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        // Also asks for the session again if there is none. Never a time that has passed, because that would never end.
        let wants_agent = self.agent.is_none() && self.needs_agent(self.host.active_session());
        let start_agent = wants_agent.then(|| {
            self.retry_at
                .filter(|&at| at > now)
                .unwrap_or(now + SESSION_INTERVAL)
        });
        let stable = self
            .agent
            .as_ref()
            .filter(|_| self.failures > 0)
            .map(|a| a.started + AGENT_STABLE);
        let unknown_tv = [self.problems.unknown_tv, self.problems.tv_app_outdated]
            .into_iter()
            .flatten()
            .map(|(_, at)| at + UNKNOWN_TV_INTERVAL)
            .min();
        let refusal = self
            .problems
            .shut_down_refused
            .map(|at| at + REFUSAL_INTERVAL);
        [start_agent, stable, self.linger_until, unknown_tv, refusal]
            .into_iter()
            .flatten()
            .min()
    }

    fn handle(&mut self, event: Event, now: Instant) {
        match event {
            Event::TvConnected {
                connection,
                tv,
                key,
                link,
            } => self.connected(connection, tv, key, link, now),
            Event::TvMessage {
                connection,
                message,
            } => self.message(connection, message, now),
            Event::TvDisconnected { connection } => self.disconnected(connection, now),
            Event::UnknownTv(address) => self.problems.unknown_tv = Some((address, now)),
            Event::TvAppOutdated(address) => self.problems.tv_app_outdated = Some((address, now)),
            Event::ConsoleDisplay { on } => {
                self.display_on = on;
                self.tell_display();
            }
            Event::Network(problem) => self.problems.network = problem,
            Event::AgentReport { agent, report } => {
                if self.agent.as_ref().is_some_and(|a| a.id == agent) {
                    match report {
                        Report::Idle { seconds } => {
                            self.decide_about_shut_down(
                                Some(Duration::from_secs(seconds.into())),
                                now,
                            );
                        }
                        Report::ScreenSaver { running } => {
                            self.screen_saver = running;
                            self.tell_display();
                        }
                    }
                }
            }
            Event::AgentEnded { agent, result } => self.agent_ended(agent, result, now),
            // `tick` looks at the session after every event.
            Event::SessionChanged => self.retry_at = None,
            Event::LoggedOn => self.tell_agent(Command::SessionChanged),
            Event::Suspend => {
                // They will not survive it. Closing them now releases everything and lets the TVs connect again at once.
                log::info!("The PC goes to sleep");
                self.tvs.iter().for_each(|tv| tv.link.close());
                self.ending_service = self.host.stops_for_sleep();
            }
            Event::Reload => self.reload(now),
            Event::StartTray => self.host.start_tray(),
            Event::ShutDownAnswered { reason, answer } => {
                self.shut_down_answered(reason, answer, now)
            }
            Event::Stop { .. } => {}
        }
    }

    /// Does what is due by now and tells others what is new.
    fn tick(&mut self, now: Instant) {
        for problem in [
            &mut self.problems.unknown_tv,
            &mut self.problems.tv_app_outdated,
        ] {
            if problem.is_some_and(|(_, at)| now >= at + UNKNOWN_TV_INTERVAL) {
                *problem = None;
            }
        }
        if self
            .problems
            .unknown_tv
            .is_some_and(|(_, at)| now >= at + UNKNOWN_TV_INTERVAL)
        {
            self.problems.unknown_tv = None;
        }
        if self
            .problems
            .shut_down_refused
            .is_some_and(|at| now >= at + REFUSAL_INTERVAL)
        {
            self.problems.shut_down_refused = None;
        }
        self.ensure_agent(now);
        self.publish();
    }

    fn connected(
        &mut self,
        connection: ConnectionId,
        id: String,
        key: KeyId,
        link: Box<dyn TvLink>,
        now: Instant,
    ) {
        if !is_known(&self.config, &id, &key) {
            // Removed from the settings while it was connecting.
            return link.close();
        }
        // The same TV again: it has restarted, and nobody noticed yet that the old connection is dead.
        let old: Vec<_> = self
            .tvs
            .iter()
            .filter(|tv| tv.key == key)
            .map(|tv| tv.connection)
            .collect();
        link.send(PcMessage::PcDisplay {
            active: self.display_active,
        });
        self.tvs.push(Tv {
            connection,
            id,
            key,
            link,
            pointer_visible: false,
            asked_to_shut_down: false,
        });
        for connection in old {
            self.tvs
                .iter()
                .filter(|tv| tv.connection == connection)
                .for_each(|tv| tv.link.close());
            self.disconnected(connection, now);
        }
        self.problems.unknown_tv = None;
        self.problems.tv_app_outdated = None;
        self.linger_until = None;
        self.idle.set_connected(now, true);
        self.tell_agent(Command::Connected(true));
    }

    fn disconnected(&mut self, connection: ConnectionId, now: Instant) {
        let Some(position) = self.tvs.iter().position(|tv| tv.connection == connection) else {
            return;
        };
        let was_visible = self.tvs.remove(position).pointer_visible;
        for command in self.mapper.disconnect(connection) {
            self.tell_agent(command);
        }
        if was_visible {
            self.tell_visibility();
        }
        if self.tvs.is_empty() {
            self.tell_agent(Command::Connected(false));
            self.linger_until = self.agent.is_some().then(|| now + AGENT_LINGER);
            self.idle.set_connected(now, false);
            self.decide_about_shut_down(None, now);
        }
    }

    fn message(&mut self, connection: ConnectionId, message: TvMessage, now: Instant) {
        // A connection that was replaced may still have something in the queue.
        let Some(tv) = self.tvs.iter_mut().find(|tv| tv.connection == connection) else {
            return;
        };
        match message {
            TvMessage::PointerVisible(visible) => {
                tv.pointer_visible = visible;
                return self.tell_visibility();
            }
            TvMessage::ShutDownConfirmed => {
                // Only as an answer. What the buttons may do is decided in the settings and not by the TV.
                if std::mem::take(&mut tv.asked_to_shut_down) {
                    log::info!("Shutting down, confirmed on the TV");
                    if self.idle.used(now) {
                        // Windows takes only one request at a time.
                        self.host.cancel_shut_down();
                    }
                    self.host.shut_down(ShutDownReason::Asked);
                }
                return;
            }
            _ => {}
        }
        for effect in self.mapper.map(connection, message, &self.config.bindings) {
            match effect {
                Effect::Input(command) => self.tell_agent(command),
                Effect::AskToShutDown => {
                    tv_by(&mut self.tvs, connection, |tv| {
                        tv.asked_to_shut_down = true;
                        tv.link.send(PcMessage::ConfirmShutDown);
                    });
                }
                Effect::ToggleKeyboard => {
                    tv_by(&mut self.tvs, connection, |tv| {
                        tv.link.send(PcMessage::ToggleKeyboard)
                    });
                }
            }
        }
    }

    fn tell_visibility(&mut self) {
        self.tell_agent(Command::PointerVisible(
            self.tvs.iter().any(|tv| tv.pointer_visible),
        ));
    }

    fn reload(&mut self, now: Instant) {
        let old_adapter = self.config.adapter.clone();
        match self.host.load_config() {
            Ok(config) => {
                self.config = Arc::new(config);
                self.problems.config = None;
            }
            Err(e) => {
                log::error!("The old settings stay in use: {e}");
                self.problems.config = Some(Problem::BadConfig {
                    reason: e.to_string(),
                });
            }
        }
        self.host.configure(&self.config);
        // Removed, paired again, or maybe connected through a network that is not allowed any more. The last ones come back
        // at once if it is. All others go on without an interruption.
        let other_adapter = self.config.adapter.is_some() && self.config.adapter != old_adapter;
        for tv in &self.tvs {
            if other_adapter || !is_known(&self.config, &tv.id, &tv.key) {
                tv.link.close();
            }
        }
        self.problems.unknown_tv = None;
        self.idle.set_minutes(self.config.auto_shutdown_minutes);
        self.decide_about_shut_down(None, now);
        self.tell_agent(Command::Settings(self.settings()));
    }

    fn settings(&self) -> Settings {
        Settings {
            motion_buffer: self.config.motion_buffer,
            keep_cursor: self.config.keep_cursor,
            pointer_size: self.config.pointer_size,
            report_idle: self.idle.needs_reports(),
        }
    }

    fn decide_about_shut_down(&mut self, idle: Option<Duration>, now: Instant) {
        match self.idle.update(now, idle) {
            Some(Decision::Announce) => {
                log::info!("Nobody uses the PC, it will shut down");
                self.host.shut_down(ShutDownReason::Idle);
            }
            Some(Decision::Cancel) => {
                log::info!("The PC does not shut down");
                self.host.cancel_shut_down();
            }
            None => {}
        }
    }

    fn shut_down_answered(&mut self, reason: ShutDownReason, answer: ShutDownAnswer, now: Instant) {
        self.problems.shut_down_refused =
            (answer == ShutDownAnswer::OtherUsersLoggedOn).then_some(now);
        if self.problems.shut_down_refused.is_some() {
            log::warning!("The PC stays on, because other users are logged on");
        }
        if answer != ShutDownAnswer::Accepted && reason == ShutDownReason::Idle {
            self.idle.refused(now);
        }
    }

    /// Makes sure that the agent runs where it is needed, and only there.
    fn ensure_agent(&mut self, now: Instant) {
        if self.linger_until.is_some_and(|until| now >= until) {
            self.linger_until = None;
            self.stop_agent();
        }
        let session = self.host.active_session();
        if let Some(agent) = &self.agent {
            if now >= agent.started + AGENT_STABLE {
                self.failures = 0;
                self.problems.input = None;
            }
            if Some(agent.session) == session {
                return;
            }
            log::info!("The session on the screen has changed");
            self.stop_agent();
        }
        let Some(session) = session.filter(|&s| self.needs_agent(Some(s))) else {
            return;
        };
        let must_wait = self.ending.iter().any(|e| e.session == session)
            || self.retry_at.is_some_and(|at| now < at);
        if must_wait {
            return;
        }
        self.retry_at = None;
        let id = self.next_agent;
        self.next_agent += 1;
        match self.host.start_agent(id, session) {
            Ok(handle) => {
                self.agent = Some(Agent {
                    id,
                    session,
                    started: now,
                    handle,
                    pressed: Pressed::default(),
                });
                self.tell_agent(Command::Settings(self.settings()));
                if let Some(release) = self.stuck.remove(&session).and_then(Pressed::release) {
                    self.tell_agent(release);
                }
                if self.tvs.is_empty() {
                    // It was only needed for that.
                    self.stop_agent();
                } else {
                    self.tell_agent(Command::Connected(true));
                    self.tell_visibility();
                }
            }
            Err(e) => self.agent_failed(&e, now),
        }
    }

    /// The agent may take some time to restore everything, so nobody waits for it here.
    fn stop_agent(&mut self) {
        if let Some(agent) = self.agent.take() {
            if !agent.handle.send(Command::Stop) {
                agent.handle.terminate();
            }
            self.ending.push(Ending {
                id: agent.id,
                session: agent.session,
                pressed: agent.pressed,
            });
            // It releases everything.
            self.mapper = Mapper::default();
        }
    }

    fn agent_ended(&mut self, id: AgentId, result: Result<()>, now: Instant) {
        let (session, pressed, current) =
            if let Some(position) = self.ending.iter().position(|e| e.id == id) {
                let ending = self.ending.swap_remove(position);
                (ending.session, ending.pressed, false)
            } else if let Some(agent) = self.agent.take_if(|a| a.id == id) {
                (agent.session, agent.pressed, true)
            } else {
                return;
            };
        if result.is_err() && !pressed.is_empty() {
            self.stuck.entry(session).or_default().merge(pressed);
        }
        if current {
            if result.is_err() {
                // What the TVs hold was pressed in that agent. They have to press it again.
                self.mapper = Mapper::default();
            }
            match result {
                // It only ends like this if it is told to, or if Windows ends the session.
                Ok(()) => self.retry_at = Some(now + RETRY_DELAYS[0]),
                Err(e) => self.agent_failed(&e, now),
            }
            // Not known any more. The next agent says it.
            self.screen_saver = false;
            self.tell_display();
        }
    }

    fn agent_failed(&mut self, error: &crate::Error, now: Instant) {
        self.retry_at = Some(now + RETRY_DELAYS[self.failures.min(RETRY_DELAYS.len() - 1)]);
        self.failures += 1;
        if self.failures == FAILURES_TO_REPORT {
            log::error!("The agent has failed {FAILURES_TO_REPORT} times: {error}");
        } else {
            log::warning!("The agent has failed: {error}");
        }
        if self.failures >= FAILURES_TO_REPORT && self.tvs.is_empty() {
            // Only for letting go of something. That is not worth trying forever.
            self.stuck.clear();
        }
        if self.failures >= FAILURES_TO_REPORT {
            self.problems.input = Some(Problem::NoInput {
                reason: error.to_string(),
            });
        }
    }

    /// Whether an agent is needed in this session.
    fn needs_agent(&self, session: Option<u32>) -> bool {
        !self.tvs.is_empty() || session.is_some_and(|s| self.stuck.contains_key(&s))
    }

    fn tell_agent(&mut self, command: Command) {
        let Some(agent) = &mut self.agent else { return };
        if agent.handle.send(command.clone()) {
            agent.pressed.apply(&command);
        } else {
            // Ends it, which is reported like a crash.
            agent.handle.terminate();
        }
    }

    /// Tells the TVs when the screens of the PC go dark or come back: then the TV may start its own screen saver. The lock
    /// screen counts as active.
    fn tell_display(&mut self) {
        let active = self.display_on && !self.screen_saver;
        if active != self.display_active {
            self.display_active = active;
            for tv in &self.tvs {
                tv.link.send(PcMessage::PcDisplay { active });
            }
        }
    }

    fn publish(&mut self) {
        let problems = &self.problems;
        let unknown_tv = problems
            .unknown_tv
            .map(|(address, _)| Problem::UnknownTv { address });
        let outdated = problems
            .tv_app_outdated
            .map(|(address, _)| Problem::TvAppOutdated { address });
        let refusal = problems
            .shut_down_refused
            .map(|_| Problem::OtherUsersLoggedOn);
        let status = Published {
            process: std::process::id(),
            connected: self.tvs.iter().map(|tv| self.describe(tv)).collect(),
            // The most basic one first.
            problem: [
                &problems.config,
                &problems.network,
                &problems.input,
                &outdated,
                &unknown_tv,
                &refusal,
            ]
            .into_iter()
            .flatten()
            .next()
            .cloned(),
        };
        if self.published.as_ref() != Some(&status) {
            self.host.publish(&status);
            self.published = Some(status);
        }
    }

    fn describe(&self, tv: &Tv) -> ConnectedTv {
        let known = self.config.tvs.iter().find(|known| known.id == tv.id);
        ConnectedTv {
            id: tv.id.clone(),
            name: known.map(|known| known.name.clone()).unwrap_or_default(),
        }
    }
}

fn is_known(config: &Config, id: &str, key: &KeyId) -> bool {
    config.tv_with_key(key).is_some_and(|tv| tv.id == id)
}

fn tv_by(tvs: &mut [Tv], connection: ConnectionId, act: impl FnOnce(&mut Tv)) {
    tvs.iter_mut()
        .find(|tv| tv.connection == connection)
        .map(act);
}

#[cfg(test)]
mod tests {
    use std::{
        net::Ipv4Addr,
        sync::{mpsc, Mutex},
    };

    use super::*;
    use crate::{
        config::{Action, MotionBuffer, MouseButton, RemoteButton, TvConfig},
        Error,
    };

    const SECOND: Duration = Duration::from_secs(1);

    /// Everything that happened, in order.
    #[derive(Clone, Default)]
    struct World(Arc<Mutex<WorldState>>);

    #[derive(Default)]
    struct WorldState {
        /// What the TVs were told about the screens of the PC.
        display: Vec<(ConnectionId, bool)>,
        config: Option<Config>,
        session: Option<u32>,
        agents: Vec<(AgentId, u32)>,
        commands: Vec<(AgentId, Command)>,
        /// Agents that do not keep up.
        hanging: bool,
        cannot_start: bool,
        manual_start: bool,
        terminated: Vec<AgentId>,
        to_tv: Vec<(ConnectionId, &'static str)>,
        power: Vec<&'static str>,
        status: Published,
    }

    struct FakeLink(ConnectionId, World);

    impl TvLink for FakeLink {
        fn send(&self, message: PcMessage) {
            let name = match message {
                PcMessage::ConfirmShutDown => "confirm",
                PcMessage::ToggleKeyboard => "keyboard",
                PcMessage::PcDisplay { active } => {
                    self.1 .0.lock().unwrap().display.push((self.0, active));
                    return;
                }
            };
            self.1 .0.lock().unwrap().to_tv.push((self.0, name));
        }

        fn close(&self) {
            self.1 .0.lock().unwrap().to_tv.push((self.0, "close"));
        }
    }

    struct FakeAgent(AgentId, World);

    impl AgentHandle for FakeAgent {
        fn send(&self, command: Command) -> bool {
            let mut world = self.1 .0.lock().unwrap();
            world.commands.push((self.0, command));
            !world.hanging
        }

        fn terminate(&self) {
            self.1 .0.lock().unwrap().terminated.push(self.0);
        }
    }

    impl Host for World {
        fn load_config(&mut self) -> Result<Config> {
            self.0
                .lock()
                .unwrap()
                .config
                .clone()
                .ok_or(Error::NewerConfig)
        }

        fn configure(&mut self, _config: &Arc<Config>) {}

        fn active_session(&self) -> Option<u32> {
            self.0.lock().unwrap().session
        }

        fn stops_for_sleep(&self) -> bool {
            self.0.lock().unwrap().manual_start
        }

        fn start_agent(&mut self, id: AgentId, session: u32) -> Result<Box<dyn AgentHandle>> {
            let mut world = self.0.lock().unwrap();
            if world.cannot_start {
                return Err(Error::Other("on purpose".into()));
            }
            world.agents.push((id, session));
            Ok(Box::new(FakeAgent(id, self.clone())))
        }

        fn shut_down(&mut self, reason: ShutDownReason) {
            self.0.lock().unwrap().power.push(match reason {
                ShutDownReason::Asked => "now",
                ShutDownReason::Idle => "warning",
            });
        }

        fn cancel_shut_down(&mut self) {
            self.0.lock().unwrap().power.push("cancel");
        }

        fn start_tray(&mut self) {}

        fn publish(&mut self, status: &Published) {
            self.0.lock().unwrap().status = status.clone();
        }
    }

    struct Test {
        world: World,
        director: Director<World>,
        now: Instant,
        keys: Vec<KeyId>,
    }

    impl Test {
        /// Two TVs are known, "a" and "b".
        fn new() -> Self {
            let world = World::default();
            let tvs = ["a", "b"].map(|id| {
                let mut tv = TvConfig::new(Ipv4Addr::LOCALHOST);
                (tv.id, tv.name) = (id.into(), format!("TV {id}"));
                tv
            });
            let keys = tvs.iter().map(|tv| tv.pairing_key.id()).collect();
            let mut config = Config::default();
            config.tvs = tvs.into();
            // No longer a default, but what the tests about shutting down use.
            config
                .bindings
                .set(RemoteButton::Key(403), Action::ShutDown);
            {
                let mut state = world.0.lock().unwrap();
                (state.config, state.session) = (Some(config), Some(1));
            }
            Self {
                director: Director::new(world.clone()),
                world,
                now: Instant::now(),
                keys,
            }
        }

        fn event(&mut self, event: Event) {
            self.director.handle(event, self.now);
            self.director.tick(self.now);
        }

        fn wait(&mut self, time: Duration) {
            self.now += time;
            self.director.tick(self.now);
        }

        fn connect(&mut self, connection: ConnectionId, tv: usize) {
            let link = Box::new(FakeLink(connection, self.world.clone()));
            let id = ["a", "b"][tv].into();
            self.event(Event::TvConnected {
                connection,
                tv: id,
                key: self.keys[tv],
                link,
            });
        }

        fn message(&mut self, connection: ConnectionId, message: TvMessage) {
            self.event(Event::TvMessage {
                connection,
                message,
            });
        }

        fn crash(&mut self, agent: AgentId) {
            self.event(Event::AgentEnded {
                agent,
                result: Err(Error::Other("crash".into())),
            });
        }

        fn state<T>(&self, read: impl FnOnce(&mut WorldState) -> T) -> T {
            read(&mut self.world.0.lock().unwrap())
        }

        fn commands(&self) -> Vec<Command> {
            self.state(|s| std::mem::take(&mut s.commands))
                .into_iter()
                .map(|(_, c)| c)
                .collect()
        }

        fn agents(&self) -> Vec<(AgentId, u32)> {
            self.state(|s| s.agents.clone())
        }

        fn problem(&self) -> Option<Problem> {
            self.state(|s| s.status.problem.clone())
        }
    }

    #[test]
    fn the_agent_runs_while_a_tv_is_connected() {
        let mut test = Test::new();
        assert!(test.agents().is_empty());
        test.connect(1, 0);
        assert_eq!(test.agents(), [(1, 1)]);
        let settings = Settings {
            motion_buffer: MotionBuffer::Auto,
            keep_cursor: false,
            pointer_size: crate::config::DEFAULT_POINTER_SIZE,
            report_idle: false,
        };
        assert_eq!(
            test.commands(),
            [
                Command::Settings(settings),
                Command::Connected(true),
                Command::PointerVisible(false)
            ]
        );
        test.message(1, TvMessage::PointerVisible(true));
        test.message(
            1,
            TvMessage::Move {
                dx: 1,
                dy: 2,
                time: 7,
            },
        );
        assert_eq!(
            test.commands(),
            [
                Command::PointerVisible(true),
                Command::Move {
                    dx: 1,
                    dy: 2,
                    measured: Some(0)
                }
            ]
        );
        assert_eq!(test.state(|s| s.status.connected[0].name.clone()), "TV a");

        test.event(Event::TvDisconnected { connection: 1 });
        assert_eq!(
            test.commands(),
            [Command::PointerVisible(false), Command::Connected(false)]
        );
        // Quickly back: the same agent.
        test.wait(5 * SECOND);
        test.connect(2, 0);
        test.wait(AGENT_LINGER);
        assert_eq!(test.agents().len(), 1);
        assert!(!test.commands().contains(&Command::Stop));
        // Gone for longer.
        test.event(Event::TvDisconnected { connection: 2 });
        test.wait(AGENT_LINGER);
        assert_eq!(test.commands().last(), Some(&Command::Stop));
        assert!(test.state(|s| s.status.connected.is_empty()));
    }

    #[test]
    fn moves_to_the_session_on_the_screen() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(1, TvMessage::PointerVisible(true));
        test.commands();
        test.state(|s| s.session = None);
        test.event(Event::SessionChanged);
        assert_eq!(test.commands(), [Command::Stop]);
        test.state(|s| s.session = Some(2));
        test.event(Event::SessionChanged);
        assert_eq!(
            test.agents(),
            [(1, 1), (2, 2)],
            "another session, so there is no need to wait"
        );
        assert_eq!(test.commands().last(), Some(&Command::PointerVisible(true)));
        // Back to the first one, where the first agent has not ended yet.
        test.state(|s| s.session = Some(1));
        test.event(Event::SessionChanged);
        assert_eq!(test.agents().len(), 2);
        test.event(Event::AgentEnded {
            agent: 1,
            result: Ok(()),
        });
        assert_eq!(test.agents().last(), Some(&(3, 1)));
        assert!(test.problem().is_none());
    }

    #[test]
    fn starts_again_after_a_crash() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(1, TvMessage::Button { pressed: true });
        test.commands();
        test.crash(1);
        assert_eq!(test.agents().len(), 1);
        test.wait(RETRY_DELAYS[0]);
        assert_eq!(test.agents().len(), 2);
        let stuck = Command::ReleaseStuck {
            keys: vec![],
            buttons: vec![MouseButton::Left],
        };
        assert!(test.commands().contains(&stuck));
        // The button is released now. The new agent knows nothing of it.
        test.message(1, TvMessage::Button { pressed: false });
        assert!(test.commands().is_empty());
    }

    #[test]
    fn repeated_crashes_are_reported_until_it_works() {
        let mut test = Test::new();
        test.connect(1, 0);
        for agent in 1..=4 {
            assert_eq!(test.problem().is_some(), agent > 3);
            test.crash(agent);
            test.wait(10 * SECOND);
        }
        assert!(matches!(test.problem(), Some(Problem::NoInput { .. })));
        test.wait(AGENT_STABLE);
        assert_eq!(test.problem(), None);
        test.state(|s| s.cannot_start = true);
        test.crash(5);
        for _ in 0..5 {
            test.wait(10 * SECOND);
        }
        assert!(matches!(test.problem(), Some(Problem::NoInput { .. })));
        assert!(test.director.next_deadline().is_some());
    }

    #[test]
    fn waits_for_a_session_without_spinning() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.crash(1);
        test.state(|s| s.session = None);
        test.now = Instant::now() + SECOND * 5;
        test.wait(Duration::ZERO);
        test.director.retry_at = Some(Instant::now() - SECOND);
        assert!(test.director.next_deadline().unwrap() > Instant::now());
        // Nothing to wait for at all.
        test.event(Event::TvDisconnected { connection: 1 });
        assert_eq!(test.director.next_deadline(), None);
    }

    #[test]
    fn what_a_hanging_agent_held_is_released_later() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(
            1,
            TvMessage::Key {
                code: 37,
                pressed: true,
            },
        );
        test.message(1, TvMessage::Button { pressed: true });
        test.state(|s| s.hanging = true);
        // The release does not get through any more.
        test.message(
            1,
            TvMessage::Key {
                code: 37,
                pressed: false,
            },
        );
        test.event(Event::TvDisconnected { connection: 1 });
        test.state(|s| s.hanging = false);
        test.commands();
        test.crash(1);
        test.wait(RETRY_DELAYS[0]);
        // Without a TV, only for this.
        let release = Command::ReleaseStuck {
            keys: vec![0x25],
            buttons: vec![MouseButton::Left],
        };
        assert_eq!(test.agents().last(), Some(&(2, 1)));
        let commands = test.commands();
        assert_eq!(commands[1..], [release, Command::Stop]);
        test.event(Event::AgentEnded {
            agent: 2,
            result: Ok(()),
        });
        test.wait(AGENT_LINGER);
        assert_eq!(test.agents().len(), 2);
    }

    #[test]
    fn only_the_session_of_the_agent_is_released() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(1, TvMessage::Button { pressed: true });
        test.state(|s| s.session = Some(2));
        test.event(Event::SessionChanged);
        assert_eq!(test.agents(), [(1, 1), (2, 2)]);
        test.event(Event::TvDisconnected { connection: 1 });
        // It did not end well, while it was ending.
        test.crash(1);
        test.wait(AGENT_LINGER);
        assert_eq!(test.agents().len(), 2, "session 1 is not on the screen");
        test.state(|s| s.session = Some(1));
        test.event(Event::SessionChanged);
        assert_eq!(test.agents().last(), Some(&(3, 1)));
        assert!(test.commands().contains(&Command::ReleaseStuck {
            keys: vec![],
            buttons: vec![MouseButton::Left]
        }));
    }

    #[test]
    fn a_service_that_does_not_start_with_windows_ends_before_sleep() {
        for manual_start in [false, true] {
            let mut test = Test::new();
            test.state(|s| s.manual_start = manual_start);
            test.connect(1, 0);
            test.event(Event::Suspend);
            assert_eq!(test.director.ending_service, manual_start);
        }
    }

    #[test]
    fn an_agent_that_hangs_is_terminated() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.state(|s| s.hanging = true);
        test.message(1, TvMessage::Wheel { delta: 120 });
        assert_eq!(test.state(|s| s.terminated.clone()), [1]);
    }

    #[test]
    fn a_tv_that_connects_again_replaces_itself() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(
            1,
            TvMessage::Key {
                code: 37,
                pressed: true,
            },
        );
        test.commands();
        test.connect(2, 0);
        assert_eq!(test.state(|s| s.to_tv.clone()), [(1, "close")]);
        assert_eq!(
            test.commands(),
            [
                Command::Keys {
                    keys: vec![37],
                    pressed: false
                },
                Command::Connected(true)
            ],
            "never disconnected in between"
        );
        test.message(1, TvMessage::LongPress);
        assert!(
            test.commands().is_empty(),
            "the old connection has no say any more"
        );
        test.connect(3, 1);
        assert_eq!(test.state(|s| s.status.connected.len()), 2);
    }

    #[test]
    fn shut_down_only_after_asking() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(1, TvMessage::ShutDownConfirmed);
        assert!(test.state(|s| s.power.is_empty()));
        test.message(
            1,
            TvMessage::Key {
                code: 403,
                pressed: true,
            },
        );
        assert_eq!(test.state(|s| s.to_tv.clone()), [(1, "confirm")]);
        test.message(1, TvMessage::ShutDownConfirmed);
        test.message(1, TvMessage::ShutDownConfirmed);
        assert_eq!(test.state(|s| s.power.clone()), ["now"]);
    }

    #[test]
    fn idle_pcs_are_shut_down() {
        let mut test = Test::new();
        test.state(|s| s.config.as_mut().unwrap().auto_shutdown_minutes = Some(10));
        test.event(Event::Reload);
        test.connect(1, 0);
        assert!(matches!(
            test.commands()[0],
            Command::Settings(Settings {
                report_idle: true,
                ..
            })
        ));
        let idle = |seconds| Event::AgentReport {
            agent: 1,
            report: Report::Idle { seconds },
        };
        test.wait(600 * SECOND);
        test.event(idle(600));
        assert_eq!(test.state(|s| s.power.clone()), ["warning"]);
        test.wait(100 * SECOND);
        test.event(idle(0));
        assert_eq!(test.state(|s| s.power.clone()), ["warning", "cancel"]);
    }

    fn refused(reason: ShutDownReason) -> Event {
        Event::ShutDownAnswered {
            reason,
            answer: ShutDownAnswer::OtherUsersLoggedOn,
        }
    }

    #[test]
    fn stays_on_for_other_users() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.message(
            1,
            TvMessage::Key {
                code: 403,
                pressed: true,
            },
        );
        test.message(1, TvMessage::ShutDownConfirmed);
        assert_eq!(test.problem(), None, "there is no answer yet");
        test.event(refused(ShutDownReason::Asked));
        assert_eq!(test.state(|s| s.power.clone()), ["now"], "asked only once");
        assert_eq!(test.problem(), Some(Problem::OtherUsersLoggedOn));
        assert!(test.agents().len() == 1, "everything else goes on");
        test.wait(REFUSAL_INTERVAL);
        assert_eq!(test.problem(), None);
        // The others have logged off.
        test.event(refused(ShutDownReason::Asked));
        let answer = ShutDownAnswer::Accepted;
        test.event(Event::ShutDownAnswered {
            reason: ShutDownReason::Asked,
            answer,
        });
        assert_eq!(test.problem(), None);
    }

    /// The PC was not used for ten minutes and is about to shut down.
    fn idle_for_ten_minutes() -> Test {
        let mut test = Test::new();
        test.state(|s| s.config.as_mut().unwrap().auto_shutdown_minutes = Some(10));
        test.event(Event::Reload);
        test.connect(1, 0);
        test.wait(600 * SECOND);
        test.event(Event::AgentReport {
            agent: 1,
            report: Report::Idle { seconds: 600 },
        });
        assert_eq!(test.state(|s| s.power.clone()), ["warning"]);
        test
    }

    #[test]
    fn stays_on_for_other_users_when_idle() {
        let mut test = idle_for_ten_minutes();
        test.event(refused(ShutDownReason::Idle));
        assert_eq!(test.problem(), Some(Problem::OtherUsersLoggedOn));
        test.wait(100 * SECOND);
        test.event(Event::AgentReport {
            agent: 1,
            report: Report::Idle { seconds: 0 },
        });
        assert_eq!(
            test.state(|s| s.power.clone()),
            ["warning"],
            "nothing to cancel"
        );
        assert_eq!(
            test.problem(),
            Some(Problem::OtherUsersLoggedOn),
            "for the user who came back"
        );
    }

    #[test]
    fn confirming_replaces_an_announced_shut_down() {
        let mut test = idle_for_ten_minutes();
        test.message(
            1,
            TvMessage::Key {
                code: 403,
                pressed: true,
            },
        );
        test.message(1, TvMessage::ShutDownConfirmed);
        assert_eq!(
            test.state(|s| s.power.clone()),
            ["warning", "cancel", "now"]
        );
    }

    #[test]
    fn stopping_cancels_an_announced_shut_down() {
        for (windows_ends, expected) in
            [(false, vec!["warning", "cancel"]), (true, vec!["warning"])]
        {
            let test = idle_for_ten_minutes();
            let (sender, events) = mpsc::channel();
            sender.send(Event::Stop { windows_ends }).unwrap();
            sender
                .send(Event::AgentEnded {
                    agent: 1,
                    result: Ok(()),
                })
                .unwrap();
            let world = test.world.clone();
            test.director.run(&events);
            assert_eq!(world.0.lock().unwrap().power, expected);
        }
    }

    #[test]
    fn changed_settings() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.connect(2, 1);
        test.commands();
        test.state(|s| {
            let config = s.config.as_mut().unwrap();
            config.motion_buffer = MotionBuffer::Fixed(2);
            config.tvs.remove(1);
        });
        test.event(Event::Reload);
        assert!(matches!(
            test.commands()[..],
            [Command::Settings(Settings {
                motion_buffer: MotionBuffer::Fixed(2),
                ..
            })]
        ));
        assert_eq!(test.state(|s| s.to_tv.clone()), [(2, "close")]);
        // The other TV may be connected through a network that is not allowed any more.
        test.state(|s| s.config.as_mut().unwrap().adapter = Some("cable".into()));
        test.event(Event::Reload);
        assert_eq!(test.state(|s| s.to_tv.last().copied()), Some((2, "close")));
        assert_eq!(test.state(|s| s.to_tv.len()), 3);
        // Unreadable settings change nothing.
        test.state(|s| s.config = None);
        test.event(Event::Reload);
        assert_eq!(test.director.config.motion_buffer, MotionBuffer::Fixed(2));
        assert!(matches!(test.problem(), Some(Problem::BadConfig { .. })));
    }

    #[test]
    fn the_tvs_know_when_the_screens_of_the_pc_go_dark() {
        let mut test = Test::new();
        test.connect(1, 0);
        assert!(
            test.state(|s| s.display.clone()) == [(1, true)],
            "told right away"
        );
        let saver = |running| Event::AgentReport {
            agent: 1,
            report: Report::ScreenSaver { running },
        };
        test.event(saver(true));
        test.event(Event::ConsoleDisplay { on: false });
        test.event(saver(false));
        assert_eq!(
            test.state(|s| s.display.clone()),
            [(1, true), (1, false)],
            "only changes"
        );
        test.connect(2, 1);
        assert_eq!(
            test.state(|s| s.display.last().copied()),
            Some((2, false)),
            "told right away"
        );
        test.event(Event::ConsoleDisplay { on: true });
        assert_eq!(
            test.state(|s| s.display[3..].to_vec()),
            [(1, true), (2, true)]
        );
        // An agent that ends cannot say any more that the screen saver runs.
        test.event(saver(true));
        test.crash(1);
        assert_eq!(test.state(|s| s.display.last().copied()), Some((2, true)));
    }

    #[test]
    fn outdated_tv_apps_are_a_problem_until_they_connect() {
        let mut test = Test::new();
        test.event(Event::TvAppOutdated(Ipv4Addr::LOCALHOST.into()));
        assert!(matches!(
            test.problem(),
            Some(Problem::TvAppOutdated { .. })
        ));
        test.connect(1, 0);
        assert_eq!(test.problem(), None);
        test.event(Event::TvAppOutdated(Ipv4Addr::LOCALHOST.into()));
        test.wait(UNKNOWN_TV_INTERVAL);
        assert_eq!(test.problem(), None);
    }

    #[test]
    fn unknown_tvs_are_a_problem_for_a_while() {
        let mut test = Test::new();
        test.event(Event::UnknownTv(Ipv4Addr::LOCALHOST.into()));
        assert!(matches!(test.problem(), Some(Problem::UnknownTv { .. })));
        test.wait(UNKNOWN_TV_INTERVAL);
        assert_eq!(test.problem(), None);
    }

    #[test]
    fn sleeping_closes_the_connections() {
        let mut test = Test::new();
        test.connect(1, 0);
        test.event(Event::Suspend);
        assert_eq!(test.state(|s| s.to_tv.clone()), [(1, "close")]);
    }

    #[test]
    fn stopping_waits_for_the_agent() {
        let mut test = Test::new();
        test.connect(1, 0);
        let (sender, events) = mpsc::channel();
        sender
            .send(Event::Stop {
                windows_ends: false,
            })
            .unwrap();
        sender
            .send(Event::TvDisconnected { connection: 1 })
            .unwrap();
        sender
            .send(Event::AgentEnded {
                agent: 1,
                result: Ok(()),
            })
            .unwrap();
        let world = test.world.clone();
        let begin = Instant::now();
        test.director.run(&events);
        assert!(begin.elapsed() < SECOND);
        let world = world.0.lock().unwrap();
        assert_eq!(world.commands.last(), Some(&(1, Command::Stop)));
        assert!(world.status.connected.is_empty());
    }
}
