// SPDX-License-Identifier: Apache-2.0

//! The PC's side for `tv-app/test/interop.test.ts`.
//!
//! Prints its port and pairing key, then one line for everything that happens on a connection. Runs until its standard
//! input is closed. Two key codes that no remote has make it send something.

use std::{
    io::{self, Read},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process, thread,
    time::Duration,
};

use mrb_link::{accept, PairingKey, PcMessage, TvMessage};

const ASK_CONFIRM_SHUT_DOWN: u16 = 60_001;
const ASK_TOGGLE_KEYBOARD: u16 = 60_002;
const ASK_CLOSE: u16 = 60_003;
const ASK_DISPLAY_OFF: u16 = 60_004;
const ASK_DISPLAY_ON: u16 = 60_005;

fn main() -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let key = PairingKey::generate();
    println!(
        "listening {} {}",
        listener.local_addr()?.port(),
        key.to_hex()
    );

    thread::spawn(|| {
        let _ = io::stdin().read_to_end(&mut Vec::new());
        process::exit(0);
    });
    for (number, stream) in listener.incoming().enumerate() {
        let (stream, key) = (stream?, key.clone());
        thread::spawn(move || serve(number, stream, &key));
    }
    Ok(())
}

fn serve(number: usize, stream: TcpStream, key: &PairingKey) {
    let find_key = |id: &_| (*id == key.id()).then(|| key.clone());
    let (mut receiver, sender) = match accept(stream, &find_key, Duration::from_secs(3)) {
        Ok((_, receiver, sender)) => (receiver, sender),
        Err(e) => return println!("{number} refused {e:?}"),
    };
    println!("{number} connected");
    loop {
        let answer = match receiver.recv() {
            Ok(TvMessage::Key {
                code: ASK_CONFIRM_SHUT_DOWN,
                ..
            }) => PcMessage::ConfirmShutDown,
            Ok(TvMessage::Key {
                code: ASK_TOGGLE_KEYBOARD,
                ..
            }) => PcMessage::ToggleKeyboard,
            Ok(TvMessage::Key {
                code: ASK_DISPLAY_OFF,
                ..
            }) => PcMessage::PcDisplay { active: false },
            Ok(TvMessage::Key {
                code: ASK_DISPLAY_ON,
                ..
            }) => PcMessage::PcDisplay { active: true },
            Ok(TvMessage::Key {
                code: ASK_CLOSE, ..
            }) => {
                sender.close();
                continue;
            }
            Ok(message) => {
                println!("{number} {message:?}");
                continue;
            }
            Err(e) => return println!("{number} ended {e:?}"),
        };
        if let Err(e) = sender.send(answer) {
            return println!("{number} ended {e:?}");
        }
    }
}
