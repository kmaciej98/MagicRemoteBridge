// SPDX-License-Identifier: Apache-2.0

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use tungstenite::{client::IntoClientRequest, Message, WebSocket};

use crate::{
    accept, connect,
    crypto::{parse_server_hello, Ephemeral, SessionKeys},
    message::{Frame, Wire, BLOCK},
    KeyId, LinkError, LinkReceiver, LinkSender, PairingKey, PcMessage, TvMessage,
};

const TIMEOUT: Duration = Duration::from_secs(5);

const TV_MESSAGES: [TvMessage; 15] = [
    TvMessage::Move {
        dx: i16::MIN,
        dy: i16::MAX,
        time: u16::MAX,
    },
    TvMessage::Move {
        dx: -1,
        dy: 0,
        time: 0,
    },
    TvMessage::Button { pressed: true },
    TvMessage::Button { pressed: false },
    TvMessage::LongPress,
    TvMessage::Wheel { delta: -120 },
    TvMessage::Wheel { delta: 120 },
    TvMessage::Key {
        code: 461,
        pressed: true,
    },
    TvMessage::Key {
        code: u16::MAX,
        pressed: false,
    },
    TvMessage::Text { ch: 'a' },
    TvMessage::Text { ch: 'ż' },
    TvMessage::Text { ch: char::MAX },
    TvMessage::PointerVisible(true),
    TvMessage::PointerVisible(false),
    TvMessage::ShutDownConfirmed,
];
const PC_MESSAGES: [PcMessage; 4] = [
    PcMessage::ConfirmShutDown,
    PcMessage::ToggleKeyboard,
    PcMessage::PcDisplay { active: false },
    PcMessage::PcDisplay { active: true },
];

/// Small deterministic random numbers, so that a failure can be repeated.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let length = self.next() as usize % (max + 1);
        (0..length).map(|_| self.next() as u8).collect()
    }
}

fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    (client, listener.accept().unwrap().0)
}

type Accepted = Result<(KeyId, LinkReceiver, LinkSender), LinkError>;

/// Accepts in another thread with `key` as the only known one, while `client` runs.
fn with_server<T>(key: &PairingKey, client: impl FnOnce(TcpStream) -> T) -> (T, Accepted) {
    with_server_timeout(key, TIMEOUT, client)
}

fn with_server_timeout<T>(
    key: &PairingKey,
    timeout: Duration,
    client: impl FnOnce(TcpStream) -> T,
) -> (T, Accepted) {
    let (client_socket, server_socket) = sockets();
    let key = key.clone();
    let server = thread::spawn(move || {
        accept(
            server_socket,
            &|id| (*id == key.id()).then(|| key.clone()),
            timeout,
        )
    });
    let result = client(client_socket);
    (result, server.join().expect("the server must not panic"))
}

fn upgraded(socket: TcpStream) -> WebSocket<TcpStream> {
    tungstenite::client("ws://pc/", socket).unwrap().0
}

/// Does the handshake up to the point where the keys are known, and leaves the rest to the test.
fn agree(websocket: &mut WebSocket<TcpStream>, key: &PairingKey) -> SessionKeys {
    let ephemeral = Ephemeral::generate().unwrap();
    let hello = ephemeral.client_hello(key.id());
    websocket.send(Message::binary(hello.clone())).unwrap();
    let reply = websocket.read().unwrap().into_data();
    ephemeral.agree(&parse_server_hello(&reply).unwrap(), key, &hello, &reply)
}

/// A finished handshake whose client side is in the hands of the test.
fn manual_client(
    key: &PairingKey,
) -> (WebSocket<TcpStream>, SessionKeys, LinkReceiver, LinkSender) {
    let ((websocket, keys), accepted) = with_server(key, |socket| {
        let mut websocket = upgraded(socket);
        let mut keys = agree(&mut websocket, key);
        keys.server
            .open(&websocket.read().unwrap().into_data())
            .unwrap();
        let ready = keys
            .client
            .seal(&Frame::<TvMessage>::Ready.encode())
            .unwrap();
        websocket.send(Message::binary(ready)).unwrap();
        (websocket, keys)
    });
    let (_, receiver, sender) = accepted.unwrap();
    (websocket, keys, receiver, sender)
}

fn seal(keys: &mut SessionKeys, message: TvMessage) -> Vec<u8> {
    keys.client.seal(&Frame::Message(message).encode()).unwrap()
}

#[test]
fn messages_arrive_in_both_directions() {
    let key = PairingKey::generate();
    let (client, server) = with_server(&key, |socket| connect(socket, &key, TIMEOUT).unwrap());
    let (mut tv_receiver, tv_sender) = client;
    let (id, mut receiver, sender) = server.unwrap();
    assert_eq!(id, key.id());
    for message in TV_MESSAGES {
        tv_sender.send(message).unwrap();
    }
    for message in TV_MESSAGES {
        assert_eq!(receiver.recv().unwrap(), message);
    }
    for message in PC_MESSAGES {
        sender.send(message).unwrap();
        assert_eq!(tv_receiver.recv().unwrap(), message);
    }
}

#[test]
fn senders_can_be_used_from_many_threads() {
    let key = PairingKey::generate();
    let (client, server) = with_server(&key, |socket| connect(socket, &key, TIMEOUT).unwrap());
    let (mut tv_receiver, _tv_sender) = client;
    let (_, _receiver, sender) = server.unwrap();
    thread::scope(|scope| {
        for _ in 0..8 {
            let sender = sender.clone();
            scope.spawn(move || {
                (0..200).for_each(|_| sender.send(PcMessage::ToggleKeyboard).unwrap())
            });
        }
        (0..1600).for_each(|_| assert_eq!(tv_receiver.recv().unwrap(), PcMessage::ToggleKeyboard));
    });
}

#[test]
fn close_wakes_the_receiver() {
    let key = PairingKey::generate();
    let (client, server) = with_server(&key, |socket| connect(socket, &key, TIMEOUT).unwrap());
    let (_, mut receiver, sender) = server.unwrap();
    let started = Instant::now();
    let waiting = thread::spawn(move || receiver.recv());
    thread::sleep(Duration::from_millis(100));
    sender.close();
    assert!(waiting.join().unwrap().is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(sender.send(PcMessage::ToggleKeyboard).is_err());
    drop(client);
}

#[test]
fn dropping_the_receiver_ends_the_connection() {
    let key = PairingKey::generate();
    let (client, server) = with_server(&key, |socket| connect(socket, &key, TIMEOUT).unwrap());
    let (_, receiver, _sender) = server.unwrap();
    drop(receiver);
    assert!({ client.0 }.recv().is_err());
}

#[test]
fn an_idle_connection_stays_alive() {
    let key = PairingKey::generate();
    let (client, server) = with_server(&key, |socket| connect(socket, &key, TIMEOUT).unwrap());
    let (mut tv_receiver, tv_sender) = client;
    let (_, mut receiver, _sender) = server.unwrap();
    let tv = thread::spawn(move || tv_receiver.recv());
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(13));
        tv_sender.send(TvMessage::LongPress).unwrap();
    });
    assert_eq!(receiver.recv().unwrap(), TvMessage::LongPress);
    drop(receiver);
    assert!(tv.join().unwrap().is_err());
}

#[test]
fn a_silent_peer_is_dropped() {
    let key = PairingKey::generate();
    let (_websocket, _keys, mut receiver, _sender) = manual_client(&key);
    let started = Instant::now();
    assert!(matches!(receiver.recv(), Err(LinkError::PeerSilent)));
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[test]
fn an_unknown_key_is_refused_with_a_code() {
    let (mut websocket, accepted) = with_server(&PairingKey::generate(), |socket| {
        let mut websocket = upgraded(socket);
        let hello = Ephemeral::generate()
            .unwrap()
            .client_hello(PairingKey::generate().id());
        websocket.send(Message::binary(hello)).unwrap();
        websocket
    });
    assert!(matches!(accepted, Err(LinkError::UnknownKey)));
    let Message::Close(Some(frame)) = websocket.read().unwrap() else {
        panic!("no reason given")
    };
    assert_eq!(u16::from(frame.code), 4001);
}

#[test]
fn another_version_is_refused_with_a_code() {
    let key = PairingKey::generate();
    let (mut websocket, accepted) = with_server(&key, |socket| {
        let mut websocket = upgraded(socket);
        websocket
            .send(Message::binary(b"MRB\x01as the first TV apps".to_vec()))
            .unwrap();
        websocket
    });
    assert!(matches!(accepted, Err(LinkError::Version(1))));
    let Message::Close(Some(frame)) = websocket.read().unwrap() else {
        panic!("no reason given")
    };
    assert_eq!(u16::from(frame.code), 4002);
}

/// Somebody who has seen the key id on the network, but does not have the key.
#[test]
fn knowing_only_the_key_id_is_not_enough() {
    let key = PairingKey::generate();
    let (_, accepted) = with_server(&key, |socket| {
        let mut websocket = upgraded(socket);
        let ephemeral = Ephemeral::generate().unwrap();
        let hello = ephemeral.client_hello(key.id());
        websocket.send(Message::binary(hello.clone())).unwrap();
        let reply = websocket.read().unwrap().into_data();
        let point = parse_server_hello(&reply).unwrap();
        let mut keys = ephemeral.agree(&point, &PairingKey::generate(), &hello, &reply);
        assert!(keys
            .server
            .open(&websocket.read().unwrap().into_data())
            .is_err());
        let ready = keys
            .client
            .seal(&Frame::<TvMessage>::Ready.encode())
            .unwrap();
        websocket.send(Message::binary(ready)).unwrap();
    });
    assert!(matches!(accepted, Err(LinkError::Authentication)));
}

#[test]
fn the_tv_notices_a_wrong_pc() {
    let key = PairingKey::generate();
    let (client_socket, server_socket) = sockets();
    // Claims to know every key.
    let server =
        thread::spawn(move || accept(server_socket, &|_| Some(PairingKey::generate()), TIMEOUT));
    assert!(matches!(
        connect(client_socket, &key, TIMEOUT),
        Err(LinkError::Authentication)
    ));
    assert!(server.join().unwrap().is_err());
}

#[test]
fn a_changed_hello_is_noticed() {
    let key = PairingKey::generate();
    let ephemeral = Ephemeral::generate().unwrap();
    let other = Ephemeral::generate().unwrap();
    let hello = ephemeral.client_hello(key.id());
    let reply = other.server_hello();
    let (_, client_point) = crate::crypto::parse_client_hello(&hello).unwrap();
    let server_point = parse_server_hello(&reply).unwrap();
    let mut changed = hello.clone();
    changed[4] ^= 1;
    let mut client = ephemeral.agree(&server_point, &key, &hello, &reply);
    let mut server = other.agree(&client_point, &key, &changed, &reply);
    let sealed = client.client.seal(&[0; BLOCK]).unwrap();
    assert!(matches!(
        server.client.open(&sealed),
        Err(LinkError::Authentication)
    ));
}

#[test]
fn messages_before_the_proof_are_refused() {
    let key = PairingKey::generate();
    let (_, accepted) = with_server(&key, |socket| {
        let mut websocket = upgraded(socket);
        let mut keys = agree(&mut websocket, &key);
        let message = seal(&mut keys, TvMessage::Button { pressed: true });
        websocket.send(Message::binary(message)).unwrap();
    });
    assert!(matches!(accepted, Err(LinkError::Protocol(_))));
}

#[test]
fn tampered_repeated_and_reordered_messages_end_the_connection() {
    let key = PairingKey::generate();
    type Messages = Vec<Vec<u8>>;
    let attacks: [fn(Messages) -> Messages; 6] = [
        |mut m| {
            m[0][3] ^= 0x10;
            m
        },
        |mut m| {
            m[0].pop();
            m
        },
        |mut m| {
            m.remove(0);
            m
        },
        |mut m| {
            m.swap(0, 1);
            m
        },
        |_| vec![Vec::new()],
        |_| vec![vec![0; 24]],
    ];
    for attack in attacks {
        let (mut websocket, mut keys, mut receiver, _sender) = manual_client(&key);
        let messages = (0..2)
            .map(|_| seal(&mut keys, TvMessage::LongPress))
            .collect();
        for message in attack(messages) {
            let _ = websocket.send(Message::binary(message));
        }
        assert!(matches!(receiver.recv(), Err(LinkError::Authentication)));
        assert!(receiver.recv().is_err());
    }

    let (mut websocket, mut keys, mut receiver, _sender) = manual_client(&key);
    let message = Message::binary(seal(&mut keys, TvMessage::LongPress));
    websocket.send(message.clone()).unwrap();
    websocket.send(message).unwrap();
    assert_eq!(receiver.recv().unwrap(), TvMessage::LongPress);
    assert!(matches!(receiver.recv(), Err(LinkError::Authentication)));
}

#[test]
fn messages_of_one_connection_mean_nothing_in_another() {
    let key = PairingKey::generate();
    let (_, mut old_keys, _receiver, _sender) = manual_client(&key);
    let (mut websocket, _, mut receiver, _sender2) = manual_client(&key);
    websocket
        .send(Message::binary(seal(&mut old_keys, TvMessage::LongPress)))
        .unwrap();
    assert!(matches!(receiver.recv(), Err(LinkError::Authentication)));
}

#[test]
fn a_message_cannot_be_sent_back() {
    let key = PairingKey::generate();
    let (mut websocket, _keys, mut receiver, sender) = manual_client(&key);
    sender.send(PcMessage::ToggleKeyboard).unwrap();
    let message = websocket.read().unwrap();
    websocket.send(message).unwrap();
    assert!(matches!(receiver.recv(), Err(LinkError::Authentication)));
}

#[test]
fn text_and_long_messages_end_the_connection() {
    let key = PairingKey::generate();
    for message in [
        Message::text("hello"),
        Message::binary(vec![0; 129]),
        Message::Ping(vec![1].into()),
    ] {
        let (mut websocket, _keys, mut receiver, _sender) = manual_client(&key);
        websocket.send(message).unwrap();
        assert!(matches!(
            receiver.recv(),
            Err(LinkError::Protocol(_) | LinkError::WebSocket(_))
        ));
    }
}

#[test]
fn web_pages_are_refused() {
    let key = PairingKey::generate();
    for (origin, allowed) in [
        ("https://example.com", false),
        ("HTTP://localhost", false),
        ("file://", true),
        ("null", true),
    ] {
        let (connected, _) = with_server(&key, |socket| {
            let mut request = "ws://pc/".into_client_request().unwrap();
            request
                .headers_mut()
                .insert("Origin", origin.parse().unwrap());
            tungstenite::client(request, socket).is_ok()
        });
        assert_eq!(connected, allowed, "{origin}");
    }
}

#[test]
fn the_timeout_covers_the_whole_handshake() {
    let key = PairingKey::generate();
    let timeout = Duration::from_millis(600);
    let silent: fn(TcpStream) = |socket| {
        thread::sleep(Duration::from_millis(1500));
        drop(socket);
    };
    let dripping: fn(TcpStream) = |mut socket| {
        for byte in b"GET / HTTP/1.1\r\n" {
            if socket.write_all(&[*byte]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    };
    let silent_after_upgrade: fn(TcpStream) = |socket| {
        let _websocket = upgraded(socket);
        thread::sleep(Duration::from_millis(1500));
    };
    for client in [silent, dripping, silent_after_upgrade] {
        let started = Instant::now();
        let (client_socket, server_socket) = sockets();
        let client = thread::spawn(move || client(client_socket));
        let result = accept(server_socket, &|_| Some(key.clone()), timeout);
        assert!(
            matches!(result, Err(LinkError::Timeout)),
            "{:?}",
            result.err()
        );
        assert!(started.elapsed() < Duration::from_millis(1300));
        client.join().unwrap();
    }
}

#[test]
fn random_bytes_do_no_harm() {
    let key = PairingKey::generate();
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for round in 0..300 {
        let junk = random.bytes(2000);
        // Into the socket, as the first message, and instead of an encrypted message.
        let (_, accepted) = with_server(&key, |mut socket| match round % 3 {
            0 => {
                let _ = socket.write_all(&junk);
            }
            1 => {
                let mut websocket = upgraded(socket);
                let mut hello = b"MRB\x02".to_vec();
                hello.extend(key.id().0);
                hello.extend(junk);
                hello.truncate(77);
                let _ = websocket.send(Message::binary(hello));
            }
            _ => {
                let mut websocket = upgraded(socket);
                agree(&mut websocket, &key);
                let _ = websocket.get_mut().write_all(&junk);
                let _ = websocket.get_mut().shutdown(std::net::Shutdown::Write);
                let _ = websocket.get_mut().read_to_end(&mut Vec::new());
            }
        });
        assert!(accepted.is_err());
    }
}

#[test]
fn every_block_decodes_to_one_message_or_to_an_error() {
    let mut random = Random(42);
    for _ in 0..200_000 {
        let mut block = [0; BLOCK];
        // Mostly zeros, so that valid messages come up as well.
        block[0] = random.next() as u8 & 0x3f;
        for byte in &mut block[1..] {
            if random.next().is_multiple_of(3) {
                *byte = random.next() as u8;
            }
        }
        if let Ok(frame) = Frame::<TvMessage>::decode(&block) {
            assert_eq!(frame.encode(), block);
        }
        if let Ok(frame) = Frame::<PcMessage>::decode(&block) {
            assert_eq!(frame.encode(), block);
        }
    }
}

#[test]
fn blocks_match_the_protocol_description() {
    fn check<M: Wire + std::fmt::Debug + PartialEq>(message: M, expected: [u8; BLOCK]) {
        let frame = Frame::Message(message);
        assert_eq!(frame.encode(), expected);
        assert_eq!(Frame::decode(&expected).unwrap(), frame);
    }
    check(
        TvMessage::Move {
            dx: 1,
            dy: -2,
            time: 0x1234,
        },
        [0x10, 0, 1, 0xff, 0xfe, 0x12, 0x34, 0],
    );
    check(
        TvMessage::Button { pressed: true },
        [0x11, 1, 0, 0, 0, 0, 0, 0],
    );
    check(TvMessage::LongPress, [0x12, 0, 0, 0, 0, 0, 0, 0]);
    check(
        TvMessage::Wheel { delta: -120 },
        [0x13, 0xff, 0x88, 0, 0, 0, 0, 0],
    );
    check(
        TvMessage::Key {
            code: 461,
            pressed: true,
        },
        [0x14, 1, 0xcd, 1, 0, 0, 0, 0],
    );
    check(TvMessage::Text { ch: '😀' }, [0x15, 0, 1, 0xf6, 0, 0, 0, 0]);
    check(TvMessage::PointerVisible(true), [0x16, 1, 0, 0, 0, 0, 0, 0]);
    check(TvMessage::ShutDownConfirmed, [0x17, 0, 0, 0, 0, 0, 0, 0]);
    check(PcMessage::ConfirmShutDown, [0x20, 0, 0, 0, 0, 0, 0, 0]);
    check(PcMessage::ToggleKeyboard, [0x21, 0, 0, 0, 0, 0, 0, 0]);
    check(
        PcMessage::PcDisplay { active: true },
        [0x22, 1, 0, 0, 0, 0, 0, 0],
    );
    check(
        PcMessage::PcDisplay { active: false },
        [0x22, 0, 0, 0, 0, 0, 0, 0],
    );
    for invalid in [
        [0x11, 2, 0, 0, 0, 0, 0, 0],
        [0x15, 0, 0, 0xd8, 0, 0, 0, 0],
        [0x12, 0, 0, 0, 0, 0, 0, 1],
    ] {
        assert!(Frame::<TvMessage>::decode(&invalid).is_err());
    }
}

#[test]
fn a_pairing_key_survives_its_text_form_and_stays_out_of_logs() {
    let key = PairingKey::generate();
    let hex = key.to_hex();
    assert_eq!(hex.len(), 64);
    assert!(PairingKey::from_hex(&hex).unwrap() == key);
    assert!(PairingKey::from_hex(&hex.to_uppercase()).unwrap() == key);
    assert!(!format!("{key:?}").contains(&hex[..8]));
    for invalid in [
        "",
        "00",
        &hex[1..],
        &format!("{}g", &hex[1..]),
        &format!("{}é", &hex[2..]),
    ] {
        assert!(PairingKey::from_hex(invalid).is_err());
    }
}
