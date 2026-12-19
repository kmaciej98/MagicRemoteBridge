// SPDX-License-Identifier: Apache-2.0

//! A TV connects over the network and uses the PC. Everything is real except for the input and the pointer of Windows.

use std::{
    net::{Ipv4Addr, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use mrb_host::{
    agent::{InputEvent, InputSink, PointerControl},
    config::{Action, Config, MouseButton, RemoteButton, TvConfig},
    dev::{self, Output, Running},
};
use mrb_link::{PairingKey, PcMessage, TvMessage, TvReceiver, TvSender};

const PATIENCE: Duration = Duration::from_secs(10);

/// Everything that would have happened on the PC.
#[derive(Clone, Default)]
struct Pc(Arc<Mutex<Seen>>);

#[derive(Default)]
struct Seen {
    input: Vec<InputEvent>,
    pointer: Vec<&'static str>,
    commands: Vec<String>,
}

impl Pc {
    /// Waits until something is the case.
    fn wait_for(&self, what: &str, condition: impl Fn(&Seen) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !condition(&self.0.lock().unwrap()) {
            assert!(
                Instant::now() < deadline,
                "{what} did not happen: {:?}",
                self.0.lock().unwrap().input
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn call(&self, name: &'static str) -> mrb_host::Result<()> {
        self.0.lock().unwrap().pointer.push(name);
        Ok(())
    }
}

impl InputSink for Pc {
    fn send(&mut self, events: &[InputEvent]) {
        self.0.lock().unwrap().input.extend_from_slice(events);
    }
}

impl PointerControl for Pc {
    fn show_app_cursor(&mut self, _size: u8) -> mrb_host::Result<()> {
        self.call("show")
    }

    fn set_neutral_speed(&mut self) -> mrb_host::Result<()> {
        self.call("neutral")
    }

    fn restore_all(&mut self) -> mrb_host::Result<()> {
        self.call("restore all")
    }

    fn restore_speed(&mut self) -> mrb_host::Result<()> {
        self.call("restore speed")
    }

    fn cursor_size(&mut self, _size: u8) -> u32 {
        64
    }
}

struct Fixture {
    folder: std::path::PathBuf,
    config: Config,
    pc: Pc,
    service: Option<Running>,
    port: u16,
}

impl Fixture {
    fn start(change: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config::default();
        config.port = 0;
        let mut tv = TvConfig::new(Ipv4Addr::LOCALHOST);
        tv.name = "Test TV".into();
        config.tvs.push(tv);
        change(&mut config);
        let folder = std::env::temp_dir().join(format!("mrb-host-e2e-{}", config.tvs[0].id));
        std::fs::create_dir(&folder).unwrap();
        config.save_to(&folder.join("config.json")).unwrap();

        let pc = Pc::default();
        let commands = pc.clone();
        let output = Output {
            input: Box::new(pc.clone()),
            pointer: Box::new(pc.clone()),
            run_command: Box::new(move |command| {
                commands.0.lock().unwrap().commands.push(command.into())
            }),
        };
        let service = dev::start(&folder.join("config.json"), output).unwrap();
        let port = service.port();
        Self {
            folder,
            config,
            pc,
            service: Some(service),
            port,
        }
    }

    fn connect(&self, key: &PairingKey) -> Result<(TvReceiver, TvSender), mrb_link::LinkError> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        mrb_link::connect(stream, key, PATIENCE)
    }

    fn connect_tv(&self) -> (TvReceiver, TvSender) {
        let (mut receiver, sender) = self.connect(&self.config.tvs[0].pairing_key).unwrap();
        // The first thing every TV hears.
        assert_eq!(
            receiver.recv().unwrap(),
            PcMessage::PcDisplay { active: true }
        );
        (receiver, sender)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.service.take());
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn button(button: MouseButton, pressed: bool) -> InputEvent {
    InputEvent::Button { button, pressed }
}

fn key(code: u16, pressed: bool) -> InputEvent {
    InputEvent::Key { code, pressed }
}

#[test]
fn a_session_with_the_remote() {
    let fixture = Fixture::start(|config| {
        let action = Action::Command {
            command: "start notepad".into(),
        };
        config.bindings.set(RemoteButton::Key(404), action);
        config
            .bindings
            .set(RemoteButton::Key(403), Action::ShutDown);
    });
    let (mut receiver, tv) = fixture.connect_tv();
    let send = |message| tv.send(message).unwrap();

    send(TvMessage::PointerVisible(true));
    fixture
        .pc
        .wait_for("the cursor", |pc| pc.pointer == ["show", "neutral"]);

    for time in 0..20 {
        send(TvMessage::Move {
            dx: 15,
            dy: -5,
            time: time * 10,
        });
        thread::sleep(Duration::from_millis(5));
    }
    send(TvMessage::Button { pressed: true });
    send(TvMessage::Button { pressed: false });
    fixture.pc.wait_for("the click", |pc| {
        pc.input.last() == Some(&button(MouseButton::Left, false))
    });
    {
        let mut seen = fixture.pc.0.lock().unwrap();
        let clicked = seen
            .input
            .iter()
            .position(|e| *e == button(MouseButton::Left, true))
            .unwrap();
        let moved = seen.input[..clicked]
            .iter()
            .fold((0, 0), |(x, y), event| match event {
                InputEvent::Move { dx, dy } => (x + dx, y + dy),
                other => panic!("{other:?}"),
            });
        assert_eq!(moved, (300, -100), "all of it, and before the click");
        assert!(clicked > 20, "smoothed");
        seen.input.clear();
    }

    send(TvMessage::LongPress);
    send(TvMessage::Wheel { delta: -120 });
    send(TvMessage::Key {
        code: 461,
        pressed: true,
    });
    send(TvMessage::Key {
        code: 461,
        pressed: false,
    });
    send(TvMessage::Text { ch: 'ą' });
    let expected = [
        button(MouseButton::Right, true),
        button(MouseButton::Right, false),
        InputEvent::Wheel { delta: -120 },
        key(0x1B, true),
        key(0x1B, false),
        InputEvent::Text { ch: 'ą' },
    ];
    fixture.pc.wait_for("the input", |pc| pc.input == expected);

    send(TvMessage::Key {
        code: 404,
        pressed: true,
    });
    fixture
        .pc
        .wait_for("the command", |pc| pc.commands == ["start notepad"]);
    send(TvMessage::Key {
        code: 406,
        pressed: true,
    });
    assert_eq!(receiver.recv().unwrap(), PcMessage::ToggleKeyboard);
    send(TvMessage::Key {
        code: 403,
        pressed: true,
    });
    assert_eq!(receiver.recv().unwrap(), PcMessage::ConfirmShutDown);

    // The TV disappears while something is held.
    send(TvMessage::Key {
        code: 37,
        pressed: true,
    });
    fixture
        .pc
        .wait_for("the arrow", |pc| pc.input.last() == Some(&key(0x25, true)));
    tv.close();
    fixture.pc.wait_for("the release", |pc| {
        pc.input.last() == Some(&key(0x25, false))
    });
    fixture.pc.wait_for("the cursor of the user", |pc| {
        pc.pointer == ["show", "neutral", "restore all"]
    });
}

#[test]
fn other_keys_are_refused() {
    let fixture = Fixture::start(|_| {});
    assert!(fixture.connect(&PairingKey::generate()).is_err());
    let (_receiver, tv) = fixture.connect_tv();
    tv.send(TvMessage::LongPress).unwrap();
    fixture.pc.wait_for("the click", |pc| pc.input.len() == 2);
}

#[test]
fn a_tv_that_is_removed_is_disconnected() {
    let mut fixture = Fixture::start(|config| config.tvs.push(TvConfig::new(Ipv4Addr::LOCALHOST)));
    let (mut removed, _tv) = fixture.connect_tv();
    let (_receiver, other) = fixture.connect(&fixture.config.tvs[1].pairing_key).unwrap();
    other.send(TvMessage::LongPress).unwrap();
    fixture.pc.wait_for("the click", |pc| pc.input.len() == 2);

    fixture.config.tvs.remove(0);
    fixture
        .config
        .save_to(&fixture.folder.join("config.json"))
        .unwrap();
    fixture.service.as_ref().unwrap().reload();
    assert!(removed.recv().is_err());
    other.send(TvMessage::LongPress).unwrap();
    fixture
        .pc
        .wait_for("another click", |pc| pc.input.len() == 4);
}

#[test]
fn stopping_restores_everything() {
    let mut fixture = Fixture::start(|config| config.keep_cursor = true);
    let (mut receiver, tv) = fixture.connect_tv();
    tv.send(TvMessage::PointerVisible(true)).unwrap();
    tv.send(TvMessage::Button { pressed: true }).unwrap();
    fixture.pc.wait_for("the button", |pc| {
        pc.input.len() == 1 && pc.pointer.len() == 2
    });
    tv.send(TvMessage::PointerVisible(false)).unwrap();
    fixture.pc.wait_for("the speed", |pc| {
        pc.pointer.last() == Some(&"restore speed")
    });
    fixture.service.take().unwrap().stop();
    assert!(receiver.recv().is_err());
    let seen = fixture.pc.0.lock().unwrap();
    assert_eq!(seen.input.last(), Some(&button(MouseButton::Left, false)));
    assert_eq!(seen.pointer.last(), Some(&"restore all"));
}
