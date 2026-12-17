// SPDX-License-Identifier: Apache-2.0

//! The network side: takes connections, lets only known TVs in and passes on what they say.

use std::{
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::windows::io::AsRawSocket,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::SyncSender,
        Arc, Mutex, PoisonError, RwLock,
    },
    thread,
    time::{Duration, Instant},
};

use mrb_link::{LinkError, LinkSender, PcMessage};
use windows::Win32::Networking::WinSock::{WSAPoll, POLLRDNORM, SOCKET, WSAPOLLFD};

use super::{
    director::{Event, TvLink},
    mapping::ConnectionId,
};
use crate::{config::Config, log, net, status::Problem};

/// For the whole handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections that have not proved yet that they are a TV.
const MAX_STRANGERS: usize = 8;
/// So that one device that misbehaves cannot use up all the places.
const MAX_STRANGERS_PER_ADDRESS: usize = 4;
/// How long it may take until the thread notices that it should stop.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const RETRY_INTERVAL: Duration = Duration::from_secs(3);
/// How often to look whether the chosen network adapter is there.
const ADAPTER_INTERVAL: Duration = Duration::from_secs(10);

/// Shared between all threads of the network side. The director replaces the configuration.
pub struct Shared {
    pub config: RwLock<Arc<Config>>,
    events: SyncSender<Event>,
    strangers: Mutex<Vec<IpAddr>>,
    next_connection: AtomicU64,
    last_refusal: Mutex<Option<(IpAddr, String)>>,
}

impl Shared {
    pub fn new(config: Arc<Config>, events: SyncSender<Event>) -> Arc<Self> {
        Arc::new(Self {
            config: RwLock::new(config),
            events,
            strangers: Mutex::default(),
            next_connection: AtomicU64::new(1),
            last_refusal: Mutex::default(),
        })
    }

    fn config(&self) -> Arc<Config> {
        self.config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set_config(&self, config: Arc<Config>) {
        *self.config.write().unwrap_or_else(PoisonError::into_inner) = config;
    }

    /// The director is gone only when the service ends. Then nobody needs the event.
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

/// Listens on one port until it is dropped.
pub struct Server {
    stop: Arc<AtomicBool>,
}

impl Server {
    /// `listening` is called with the address each time the port was opened.
    pub fn start(
        shared: Arc<Shared>,
        port: u16,
        listening: impl Fn(SocketAddr) + Send + 'static,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        thread::Builder::new().name("listener".into()).spawn({
            let stop = stop.clone();
            move || listen(&shared, port, &stop, &listening)
        })?;
        Ok(Self { stop })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread ends a little later. Waiting for it here could be a deadlock, if it waits for the director.
    }
}

fn listen(shared: &Arc<Shared>, port: u16, stop: &AtomicBool, listening: &dyn Fn(SocketAddr)) {
    let mut problems = Problems::new(shared);
    while !stop.load(Ordering::Relaxed) {
        // All interfaces, also those that appear later.
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
            Ok(listener) => {
                log::info!("Listening on port {port}");
                problems.set_port(None);
                if let Ok(address) = listener.local_addr() {
                    listening(address);
                }
                if let Err(e) = accept_all(shared, &listener, stop, &mut problems) {
                    log::warning!("The port has to be opened again: {e}");
                }
            }
            Err(e) => problems.set_port(Some(match e.kind() {
                // Windows reports the second one if the other program does not share the port.
                ErrorKind::AddrInUse | ErrorKind::PermissionDenied => Problem::PortInUse { port },
                _ => Problem::CannotListen {
                    port,
                    reason: e.to_string(),
                },
            })),
        }
        let retry = Instant::now() + RETRY_INTERVAL;
        while Instant::now() < retry && !stop.load(Ordering::Relaxed) {
            thread::sleep(POLL_INTERVAL / 5);
        }
    }
}

/// Returns only when it should stop or when the socket does not work any more.
fn accept_all(
    shared: &Arc<Shared>,
    listener: &TcpListener,
    stop: &AtomicBool,
    problems: &mut Problems,
) -> io::Result<()> {
    // A connection can disappear between the moment it is announced and the one it is accepted.
    listener.set_nonblocking(true)?;
    let mut failures = 0;
    while !stop.load(Ordering::Relaxed) {
        problems.check_adapter();
        if !wait_for_connection(listener)? {
            continue;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                failures = 0;
                welcome(shared, stream, peer.ip());
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            // Usually the fault of the other side. If it goes on, the socket is broken.
            Err(e) => {
                failures += 1;
                if failures > 10 {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

fn wait_for_connection(listener: &TcpListener) -> io::Result<bool> {
    let mut poll = WSAPOLLFD {
        fd: SOCKET(listener.as_raw_socket() as usize),
        events: POLLRDNORM,
        revents: Default::default(),
    };
    // SAFETY: The structure is valid and there is one.
    match unsafe { WSAPoll(&mut poll, 1, POLL_INTERVAL.as_millis() as i32) } {
        -1 => Err(io::Error::last_os_error()),
        0 => Ok(false),
        _ if poll.revents.contains(POLLRDNORM) => Ok(true),
        _ => Err(io::Error::other("the socket reports an error")),
    }
}

/// Lets a connection prove that it is a TV, in a thread of its own.
fn welcome(shared: &Arc<Shared>, stream: TcpStream, peer: IpAddr) {
    let config = shared.config();
    if !arrived_on_allowed_adapter(&stream, config.adapter.as_deref()) {
        return;
    }
    let Some(place) = Place::take(shared, peer) else {
        return;
    };
    let connection = shared.next_connection.fetch_add(1, Ordering::Relaxed);
    let work = {
        let shared = shared.clone();
        move || serve(&shared, connection, stream, peer, place)
    };
    if let Err(e) = thread::Builder::new().name("connection".into()).spawn(work) {
        log::error!("Cannot start a thread for a connection: {e}");
    }
}

fn arrived_on_allowed_adapter(stream: &TcpStream, chosen: Option<&str>) -> bool {
    let Some(chosen) = chosen else { return true };
    let Ok(SocketAddr::V4(local)) = stream.local_addr() else {
        return false;
    };
    net::adapters()
        .iter()
        .any(|a| a.id == chosen && a.address == *local.ip())
}

fn serve(shared: &Shared, connection: ConnectionId, stream: TcpStream, peer: IpAddr, place: Place) {
    let config = shared.config();
    let find_key = |id: &_| config.tv_with_key(id).map(|tv| tv.pairing_key.clone());
    let result = mrb_link::accept(stream, &find_key, HANDSHAKE_TIMEOUT);
    drop(place);
    let (key, mut receiver, sender) = match result {
        Ok(accepted) => accepted,
        Err(e) => {
            log_refusal(shared, peer, &e);
            if matches!(e, LinkError::UnknownKey) {
                shared.send(Event::UnknownTv(peer));
            }
            return;
        }
    };
    // The key was found in this configuration a moment ago.
    let Some(tv) = config.tv_with_key(&key) else {
        return;
    };
    shared.send(Event::TvConnected {
        connection,
        tv: tv.id.clone(),
        key,
        link: Box::new(sender),
    });
    let _end = ReportEnd { shared, connection };
    log::info!("TV {:?} connected from {peer}", tv.name);
    let end = loop {
        match receiver.recv() {
            Ok(message) => shared.send(Event::TvMessage {
                connection,
                message,
            }),
            Err(e) => break e,
        }
    };
    log::info!("TV {:?} disconnected: {end}", tv.name);
}

/// Tells the director that a connection has ended, even if its thread has crashed. What the TV held gets released then.
struct ReportEnd<'a> {
    shared: &'a Shared,
    connection: ConnectionId,
}

impl Drop for ReportEnd<'_> {
    fn drop(&mut self) {
        self.shared.send(Event::TvDisconnected {
            connection: self.connection,
        });
    }
}

/// A TV that is not allowed in tries every second. Once in the log is enough.
fn log_refusal(shared: &Shared, peer: IpAddr, error: &LinkError) {
    let refusal = (peer, error.to_string());
    let mut last = shared
        .last_refusal
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if last.as_ref() != Some(&refusal) {
        log::warning!("Connection from {peer} refused: {}", refusal.1);
        *last = Some(refusal);
    }
}

impl TvLink for LinkSender {
    fn send(&self, message: PcMessage) {
        // If it fails the connection is closed, which the receiving side notices.
        let _ = LinkSender::send(self, message);
    }

    fn close(&self) {
        LinkSender::close(self);
    }
}

/// One of the places for connections that have not proved anything yet.
struct Place {
    shared: Arc<Shared>,
    peer: IpAddr,
}

impl Place {
    fn take(shared: &Arc<Shared>, peer: IpAddr) -> Option<Self> {
        let mut strangers = shared
            .strangers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let from_peer = strangers.iter().filter(|&&s| s == peer).count();
        if strangers.len() >= MAX_STRANGERS || from_peer >= MAX_STRANGERS_PER_ADDRESS {
            return None;
        }
        strangers.push(peer);
        Some(Self {
            shared: shared.clone(),
            peer,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut strangers = self
            .shared
            .strangers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(position) = strangers.iter().position(|&s| s == self.peer) {
            strangers.swap_remove(position);
        }
    }
}

/// Tells the director what is wrong with the network, but only when it changes.
struct Problems<'a> {
    shared: &'a Shared,
    port: Option<Problem>,
    adapter_missing: bool,
    adapter_checked: Option<Instant>,
}

impl<'a> Problems<'a> {
    fn new(shared: &'a Shared) -> Self {
        Self {
            shared,
            port: None,
            adapter_missing: false,
            adapter_checked: None,
        }
    }

    fn set_port(&mut self, problem: Option<Problem>) {
        if self.port != problem {
            match &problem {
                Some(Problem::PortInUse { port }) => {
                    log::error!("Port {port} is used by another program")
                }
                Some(Problem::CannotListen { port, reason }) => {
                    log::error!("Cannot open port {port}: {reason}")
                }
                _ => {}
            }
            self.port = problem;
        }
        self.report();
    }

    fn check_adapter(&mut self) {
        if self
            .adapter_checked
            .is_some_and(|t| t.elapsed() < ADAPTER_INTERVAL)
        {
            return;
        }
        self.adapter_checked = Some(Instant::now());
        let chosen = self.shared.config().adapter.clone();
        let missing = chosen.is_some_and(|id| !net::adapters().iter().any(|a| a.id == id));
        if missing != self.adapter_missing {
            self.adapter_missing = missing;
            self.report();
        }
    }

    fn report(&self) {
        let adapter = self.adapter_missing.then_some(Problem::AdapterMissing);
        self.shared
            .send(Event::Network(self.port.clone().or(adapter)));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use mrb_link::{PairingKey, TvMessage};

    use super::*;
    use crate::config::TvConfig;

    const SECOND: Duration = Duration::from_secs(1);

    struct Fixture {
        _server: Server,
        address: SocketAddr,
        events: mpsc::Receiver<Event>,
        key: PairingKey,
        shared: Arc<Shared>,
    }

    fn start() -> Fixture {
        let tv = TvConfig::new(Ipv4Addr::LOCALHOST);
        let key = tv.pairing_key.clone();
        let mut config = Config::default();
        config.tvs.push(tv);
        let (sender, events) = mpsc::sync_channel(100);
        let shared = Shared::new(Arc::new(config), sender);
        let (ready, address) = mpsc::channel();
        let server = Server::start(shared.clone(), 0, move |a| ready.send(a).unwrap()).unwrap();
        let port = address.recv_timeout(5 * SECOND).unwrap().port();
        let address = (Ipv4Addr::LOCALHOST, port).into();
        Fixture {
            _server: server,
            address,
            events,
            key,
            shared,
        }
    }

    impl Fixture {
        fn next(&self) -> Event {
            loop {
                match self.events.recv_timeout(5 * SECOND).unwrap() {
                    Event::Network(None) => {}
                    event => return event,
                }
            }
        }
    }

    #[test]
    fn known_tvs_are_let_in() {
        let fixture = start();
        let stream = TcpStream::connect(fixture.address).unwrap();
        let (_receiver, sender) = mrb_link::connect(stream, &fixture.key, 5 * SECOND).unwrap();
        assert!(matches!(fixture.next(), Event::TvConnected { .. }));
        sender.send(TvMessage::LongPress).unwrap();
        assert!(matches!(
            fixture.next(),
            Event::TvMessage {
                message: TvMessage::LongPress,
                ..
            }
        ));
        sender.close();
        assert!(matches!(fixture.next(), Event::TvDisconnected { .. }));
    }

    #[test]
    fn others_are_not() {
        let fixture = start();
        let stream = TcpStream::connect(fixture.address).unwrap();
        assert!(mrb_link::connect(stream, &PairingKey::generate(), 5 * SECOND).is_err());
        assert!(matches!(
            fixture.next(),
            Event::UnknownTv(IpAddr::V4(Ipv4Addr::LOCALHOST))
        ));
    }

    #[test]
    fn places_for_strangers_are_limited() {
        let fixture = start();
        let (a, b, c) = (
            [10, 0, 0, 1].into(),
            [10, 0, 0, 2].into(),
            [10, 0, 0, 3].into(),
        );
        let mut places: Vec<_> = (0..10)
            .filter_map(|_| Place::take(&fixture.shared, a))
            .collect();
        assert_eq!(places.len(), MAX_STRANGERS_PER_ADDRESS);
        places.extend((0..10).filter_map(|_| Place::take(&fixture.shared, b)));
        assert_eq!(places.len(), MAX_STRANGERS);
        assert!(Place::take(&fixture.shared, c).is_none());
        places.pop();
        assert!(Place::take(&fixture.shared, c).is_some());
    }

    #[test]
    fn a_used_port_is_reported_and_tried_again() {
        let other = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = other.local_addr().unwrap().port();
        let (sender, events) = mpsc::sync_channel(100);
        let shared = Shared::new(Arc::new(Config::default()), sender);
        let _server = Server::start(shared, port, |_| {}).unwrap();
        let event = events.recv_timeout(5 * SECOND).unwrap();
        assert!(matches!(event, Event::Network(Some(Problem::PortInUse { port: p })) if p == port));
        drop(other);
        let event = events.recv_timeout(10 * SECOND).unwrap();
        assert!(matches!(event, Event::Network(None)));
    }

    #[test]
    fn only_the_chosen_adapter() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        assert!(arrived_on_allowed_adapter(&stream, None));
        assert!(!arrived_on_allowed_adapter(&stream, Some("any other")));
    }
}
