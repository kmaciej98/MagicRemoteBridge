// SPDX-License-Identifier: Apache-2.0

//! Tests the connection against an SSH server that only knows what the one of a TV knows, and that answers like a TV.

use std::{
    borrow::Cow,
    collections::HashMap,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use mrb_tv::{InstallStep, TvAccess, TvConnection, TvError, APP_ID};
use russh::{
    cipher, kex,
    keys::{decode_secret_key, Algorithm},
    mac,
    server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey},
    Channel, ChannelId, Preferred,
};
use serde_json::{json, Value};
use tokio::runtime::Runtime;

/// Made for this test only, encrypted like the keys of the TV.
const CLIENT_KEY: &str = include_str!("client_key.pem");
const PASSPHRASE: &str = "AbC123";
const HOST_KEY: &str = include_str!("host_key.pem");

#[derive(Default)]
struct State {
    commands: Vec<String>,
    files: HashMap<String, Vec<u8>>,
    /// What an installation or a removal reports, instead of success.
    failure: Option<Value>,
    disk_full: bool,
    refuse_login: bool,
    /// No Luna call gets an answer.
    mute: bool,
    signature: Option<Algorithm>,
    installed: Vec<u8>,
    /// Calls that got the end of their input after the answer, so that nothing of them stays behind on the TV.
    finished_calls: usize,
}

struct FakeTv {
    port: u16,
    state: Arc<Mutex<State>>,
    _runtime: Runtime,
}

impl FakeTv {
    fn start() -> Self {
        Self::start_with(
            &[kex::ECDH_SHA2_NISTP256],
            cipher::AES_128_CTR,
            mac::HMAC_SHA256,
        )
    }

    fn start_with(kex: &[kex::Name], cipher: cipher::Name, mac: mac::Name) -> Self {
        let runtime = Runtime::new().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let config = Arc::new(server::Config {
            keys: vec![decode_secret_key(HOST_KEY, None).unwrap()],
            preferred: Preferred {
                kex: Cow::Owned(kex.to_vec()),
                key: Cow::Owned(vec![Algorithm::Rsa { hash: None }]),
                cipher: Cow::Owned(vec![cipher]),
                mac: Cow::Owned(vec![mac]),
                ..Preferred::DEFAULT
            },
            ..Default::default()
        });
        let state = Arc::new(Mutex::new(State::default()));
        let handler_state = state.clone();
        runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let handler = Handler {
                    state: handler_state.clone(),
                    uploads: HashMap::new(),
                    calls: HashMap::new(),
                };
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, stream, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        Self {
            port,
            state,
            _runtime: runtime,
        }
    }

    fn access(&self) -> TvAccess {
        TvAccess {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: self.port,
            user: "prisoner".to_owned(),
            private_key: CLIENT_KEY.to_owned(),
            passphrase: PASSPHRASE.to_owned(),
            host_key: None,
        }
    }

    fn connect(&self) -> TvConnection {
        TvConnection::open(&self.access()).unwrap()
    }
}

struct Handler {
    state: Arc<Mutex<State>>,
    /// Channels whose input goes to a file.
    uploads: HashMap<ChannelId, (String, Vec<u8>)>,
    calls: HashMap<ChannelId, Arc<Mutex<LunaCall>>>,
}

/// How long the TV takes for an answer. The input of the call has to stay open until then.
const LUNA_DELAY: Duration = Duration::from_millis(50);

/// A running `luna-send-pub`. Measured on webOS 6.5: if its input ends before the answer is there, it prints nothing, and
/// otherwise it runs until its input ends, also if it was asked for only one answer.
#[derive(Default)]
struct LunaCall {
    input_ended: bool,
    answered: bool,
}

impl Handler {
    fn answer(&self, uri: &str, parameters: &Value) -> Vec<Value> {
        let mut state = self.state.lock().unwrap();
        let last = |normal: Value, failure: &Option<Value>| failure.clone().unwrap_or(normal);
        match uri {
            "luna://com.webos.service.tv.systemproperty/getSystemInfo" => {
                vec![
                    json!({ "modelName": "OLED55C15LA", "sdkVersion": "6.5.0", "returnValue": true }),
                ]
            }
            "luna://com.webos.applicationManager/dev/listApps" => {
                let apps = json!([{ "id": "com.example.app", "version": "1.0.0", "title": "It's", "extra": 1 }]);
                vec![json!({ "subscribed": true, "apps": apps })]
            }
            "luna://com.webos.applicationManager/launch" if parameters["id"] != APP_ID => {
                vec![json!({ "returnValue": false, "errorCode": -101, "errorText": "not exist" })]
            }
            "luna://com.webos.appInstallService/dev/install" => {
                let path = parameters["ipkUrl"].as_str().unwrap();
                state.installed = state.files[path].clone();
                vec![
                    json!({ "returnValue": true, "subscribed": true }),
                    json!({ "id": "com.ares.defaultName", "details": { "state": "installing" } }),
                    last(
                        json!({ "details": { "state": "installed", "packageId": APP_ID } }),
                        &state.failure,
                    ),
                ]
            }
            "luna://com.webos.appInstallService/dev/remove" => {
                vec![
                    json!({ "returnValue": true }),
                    last(json!({ "details": { "state": "removed" } }), &state.failure),
                ]
            }
            _ => vec![json!({ "returnValue": true })],
        }
    }
}

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let mut state = self.state.lock().unwrap();
        state.signature = Some(key.algorithm.clone());
        let expected = decode_secret_key(CLIENT_KEY, Some(PASSPHRASE)).unwrap();
        let known =
            user == "prisoner" && key.public_key.key_data() == expected.public_key().key_data();
        Ok(if known && !state.refuse_login {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8(data.to_vec()).unwrap();
        self.state.lock().unwrap().commands.push(command.clone());

        if let Some((_, path)) = command.split_once("/bin/cat > ") {
            self.uploads
                .insert(channel, (unquote(path).remove(0), Vec::new()));
            return Ok(());
        }
        if let Some(path) = command.strip_prefix("/bin/cat ") {
            let content = self.state.lock().unwrap().files[&unquote(path)[0]].clone();
            session.data(channel, content)?;
        } else if let Some(path) = command.strip_prefix("/bin/rm -f ") {
            self.state.lock().unwrap().files.remove(&unquote(path)[0]);
        } else if let Some(arguments) = command.strip_prefix("/usr/bin/luna-send-pub ") {
            let words = unquote(arguments);
            let [.., uri, parameters] = &words[..] else {
                panic!("{command}")
            };
            let replies = self.answer(uri, &serde_json::from_str(parameters).unwrap());
            let mute = self.state.lock().unwrap().mute;
            let handle = session.handle();
            let call = Arc::new(Mutex::new(LunaCall::default()));
            self.calls.insert(channel, call.clone());
            tokio::spawn(async move {
                tokio::time::sleep(LUNA_DELAY).await;
                if mute || call.lock().unwrap().input_ended {
                    // This is what the tool on the TV does: it ends successfully without having said anything.
                    return end(channel, &handle).await;
                }
                for reply in replies {
                    let _ = handle
                        .data(channel, format!("{reply}\n").into_bytes())
                        .await;
                }
                let input_ended = {
                    let mut call = call.lock().unwrap();
                    call.answered = true;
                    call.input_ended
                };
                if input_ended {
                    end(channel, &handle).await;
                }
            });
            return Ok(());
        } else {
            panic!("{command}");
        }
        finish(channel, session)
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some((_, content)) = self.uploads.get_mut(&channel) {
            content.extend_from_slice(data);
        }
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(call) = self.calls.remove(&channel) {
            let mut call = call.lock().unwrap();
            call.input_ended = true;
            if call.answered {
                self.state.lock().unwrap().finished_calls += 1;
                return finish(channel, session);
            }
        }
        if let Some((path, mut content)) = self.uploads.remove(&channel) {
            let mut state = self.state.lock().unwrap();
            if state.disk_full {
                content.truncate(1000);
            }
            state.files.insert(path, content);
            drop(state);
            finish(channel, session)?;
        }
        Ok(())
    }
}

async fn end(channel: ChannelId, handle: &server::Handle) {
    let _ = handle.exit_status_request(channel, 0).await;
    let _ = handle.eof(channel).await;
    let _ = handle.close(channel).await;
}

fn finish(channel: ChannelId, session: &mut Session) -> Result<(), russh::Error> {
    session.exit_status_request(channel, 0)?;
    session.eof(channel)?;
    session.close(channel)
}

/// Splits words like a shell does, as far as this crate uses that.
fn unquote(text: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => quoted = !quoted,
            '\\' if !quoted => word.extend(chars.next()),
            ' ' if !quoted => words.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    words.push(word);
    words
}

#[test]
fn every_algorithm_of_the_tv_works() {
    for kex in [
        kex::ECDH_SHA2_NISTP256,
        kex::ECDH_SHA2_NISTP384,
        kex::ECDH_SHA2_NISTP521,
        kex::DH_GEX_SHA256,
        kex::DH_G14_SHA1,
    ] {
        let tv = FakeTv::start_with(&[kex], cipher::AES_256_CTR, mac::HMAC_SHA1);
        assert_eq!(tv.connect().info().unwrap().sdk_version, "6.5.0");
    }
    for (cipher, mac) in [
        (cipher::AES_128_CTR, mac::HMAC_SHA256),
        (cipher::AES_192_CTR, mac::HMAC_SHA512),
    ] {
        let tv = FakeTv::start_with(&[kex::ECDH_SHA2_NISTP256], cipher, mac);
        assert_eq!(tv.connect().info().unwrap().name(), "LG OLED55C15LA");
        // That is, ssh-rsa with SHA-1.
        assert_eq!(
            tv.state.lock().unwrap().signature,
            Some(Algorithm::Rsa { hash: None })
        );
    }
}

/// Passes one connection on and returns everything that the client sends.
fn listen_in(port: u16) -> (u16, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let own_port = listener.local_addr().unwrap().port();
    let relay = thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut server = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (mut from_server, mut to_client) =
            (server.try_clone().unwrap(), client.try_clone().unwrap());
        let back = thread::spawn(move || {
            let _ = io::copy(&mut from_server, &mut to_client);
            let _ = to_client.shutdown(Shutdown::Both);
        });
        let (mut sent, mut part) = (Vec::new(), [0; 4096]);
        while let Ok(length @ 1..) = client.read(&mut part) {
            sent.extend_from_slice(&part[..length]);
            if server.write_all(&part[..length]).is_err() {
                break;
            }
        }
        let _ = server.shutdown(Shutdown::Both);
        back.join().unwrap();
        sent
    });
    (own_port, relay)
}

/// The TV needs more than 15 seconds for a large finite-field group, and no time for an elliptic curve. The first messages are not
/// encrypted, so they show what the client has chosen.
#[test]
fn a_tv_with_all_algorithms_gets_the_fast_key_exchange() {
    // The slow ones first, because the order of the TV must not matter.
    let all = [
        kex::DH_GEX_SHA256,
        kex::DH_G14_SHA1,
        kex::ECDH_SHA2_NISTP521,
        kex::ECDH_SHA2_NISTP384,
        kex::ECDH_SHA2_NISTP256,
    ];
    let tv = FakeTv::start_with(&all, cipher::AES_128_CTR, mac::HMAC_SHA256);
    let (port, relay) = listen_in(tv.port);
    TvConnection::open(&TvAccess {
        port,
        ..tv.access()
    })
    .unwrap()
    .info()
    .unwrap();

    let sent = relay.join().unwrap();
    let version_end = sent.iter().position(|&b| b == b'\n').unwrap() + 1;
    // Length of the packet, length of the padding, type of the message, content.
    let packet = |start: usize| {
        let length = u32::from_be_bytes(sent[start..start + 4].try_into().unwrap()) as usize;
        (
            sent[start + 5],
            &sent[start + 6..start + 4 + length],
            start + 4 + length,
        )
    };
    let (kind, _, next) = packet(version_end);
    assert_eq!(kind, 20, "SSH_MSG_KEXINIT");
    let (kind, content, _) = packet(next);
    assert_eq!(kind, 30, "SSH_MSG_KEX_ECDH_INIT");
    assert_eq!(
        content[..5],
        [0, 0, 0, 65, 4],
        "an uncompressed point of P-256"
    );
}

#[test]
fn only_the_tv_that_was_paired_is_accepted() {
    let tv = FakeTv::start();
    let host_key = tv.connect().host_key().to_owned();
    assert!(host_key.starts_with("SHA256:"));
    let again = TvAccess {
        host_key: Some(host_key),
        ..tv.access()
    };
    assert!(TvConnection::open(&again).is_ok());
    tv.state.lock().unwrap().signature = None;
    let other = TvAccess {
        host_key: Some("SHA256:somethingelse".to_owned()),
        ..tv.access()
    };
    assert!(matches!(
        TvConnection::open(&other),
        Err(TvError::HostKeyChanged)
    ));
    assert!(
        tv.state.lock().unwrap().signature.is_none(),
        "it must not even try to log in"
    );
}

#[test]
fn login_errors_say_what_to_do() {
    let tv = FakeTv::start();
    let wrong = TvAccess {
        passphrase: "abc123".to_owned(),
        ..tv.access()
    };
    assert!(matches!(
        TvConnection::open(&wrong),
        Err(TvError::WrongPassphrase)
    ));
    tv.state.lock().unwrap().refuse_login = true;
    assert!(matches!(
        TvConnection::open(&tv.access()),
        Err(TvError::DevModeExpired)
    ));

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let closed = TvAccess {
        port,
        ..tv.access()
    };
    assert!(matches!(
        TvConnection::open(&closed),
        Err(TvError::DevModeExpired)
    ));
}

#[test]
fn apps_are_listed_and_started() {
    let tv = FakeTv::start();
    let connection = tv.connect();
    let apps = connection.apps().unwrap();
    assert_eq!(apps.len(), 1);
    assert_eq!(
        (
            apps[0].id.as_str(),
            apps[0].version.as_str(),
            apps[0].title.as_str()
        ),
        ("com.example.app", "1.0.0", "It's")
    );
    connection.launch(APP_ID).unwrap();
    connection.close_app(APP_ID).unwrap();
    assert!(
        matches!(connection.launch("com.example.none"), Err(TvError::Rejected(text)) if text == "not exist (-101)")
    );
    connection.add_input("It's a PC", "'$(reboot)'").unwrap();
    connection.remove_input().unwrap();
    let commands = &tv.state.lock().unwrap().commands;
    let parameters = unquote(&commands[commands.len() - 2]).pop().unwrap();
    let parameters: Value = serde_json::from_str(&parameters).unwrap();
    assert_eq!(
        (&parameters["label"], &parameters["description"]),
        (&json!("It's a PC"), &json!("'$(reboot)'"))
    );
}

/// A call that is not answered is another problem than a TV that is not there.
#[test]
fn a_call_without_an_answer_names_the_call() {
    let tv = FakeTv::start();
    tv.state.lock().unwrap().mute = true;
    let Err(TvError::Connection(text)) = tv.connect().info() else {
        panic!("no error")
    };
    assert!(
        text.starts_with("no answer to luna://") && text.contains("getSystemInfo"),
        "{text}"
    );
}

#[test]
fn calls_do_not_stay_behind_on_the_tv() {
    let tv = FakeTv::start();
    let connection = tv.connect();
    connection.info().unwrap();
    connection.remove(APP_ID).unwrap();
    assert!(connection.launch("com.example.none").is_err());
    // The next call is served after the end of the one before.
    connection.apps().unwrap();
    assert!(tv.state.lock().unwrap().finished_calls >= 3);
}

#[test]
fn a_package_is_uploaded_installed_and_deleted() {
    let tv = FakeTv::start();
    let package: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut steps = Vec::new();
    tv.connect()
        .install(&package, &mut |step| steps.push(step))
        .unwrap();

    assert!(tv.state.lock().unwrap().installed == package);
    assert!(tv.state.lock().unwrap().files.is_empty());
    let commands = tv.state.lock().unwrap().commands.clone();
    let upload = commands.iter().find(|c| c.contains("/bin/cat > ")).unwrap();
    assert!(
        upload.starts_with("umask 077 && ") && upload.contains("/bin/rm -f "),
        "{upload}"
    );
    assert_eq!(steps.pop(), Some(InstallStep::Installing));
    assert_eq!(
        steps.last(),
        Some(&InstallStep::Uploading {
            sent: package.len(),
            total: package.len()
        })
    );
    assert!(steps.is_sorted_by_key(|step| match step {
        InstallStep::Uploading { sent, .. } => *sent,
        InstallStep::Installing => unreachable!(),
    }));
    tv.connect().remove(APP_ID).unwrap();
}

#[test]
fn a_refused_package_gives_the_reason_and_is_deleted() {
    let tv = FakeTv::start();
    tv.state.lock().unwrap().failure = Some(
        json!({ "details": { "state": "install FAILED", "reason": "FAILED_IPKG_INSTALL", "errorCode": -5 } }),
    );
    let error = tv.connect().install(b"package", &mut |_| {}).unwrap_err();
    assert!(matches!(error, TvError::Rejected(reason) if reason == "FAILED_IPKG_INSTALL"));
    assert!(tv.state.lock().unwrap().files.is_empty());
}

#[test]
fn a_package_that_does_not_fit_is_not_installed() {
    let tv = FakeTv::start();
    tv.state.lock().unwrap().disk_full = true;
    assert!(matches!(
        tv.connect().install(&[1; 5000], &mut |_| {}),
        Err(TvError::Rejected(_))
    ));
    let state = tv.state.lock().unwrap();
    assert!(state.installed.is_empty() && state.files.is_empty());
}

/// Programs with an async runtime call this crate from its threads, where blocking in the wrong way panics.
#[test]
fn it_works_inside_another_runtime() {
    let tv = FakeTv::start();
    Runtime::new().unwrap().block_on(async {
        let connection = tv.connect();
        assert!(connection.info().is_ok());
    });
}

#[test]
fn closing_is_quick() {
    let tv = FakeTv::start();
    let connection = tv.connect();
    let started = Instant::now();
    drop(connection);
    assert!(started.elapsed().as_millis() < 1000);
}
