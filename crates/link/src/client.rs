// SPDX-License-Identifier: Apache-2.0

//! The TV's side in Rust, for tests. The real one is `tv-app/src/link`.

use std::{net::TcpStream, time::Duration};

use tungstenite::{protocol::Role, HandshakeError};

use crate::{
    connection::{upgrade_error, Receiver, Sender},
    crypto::{self, Ephemeral},
    message::Frame,
    wire::Input,
    LinkError, PairingKey, PcMessage, TvMessage,
};

pub struct TvReceiver(Receiver<PcMessage, TvMessage>);

#[derive(Clone)]
pub struct TvSender(Sender<TvMessage>);

/// Connects to a PC the way the TV app does.
pub fn connect(
    stream: TcpStream,
    key: &PairingKey,
    timeout: Duration,
) -> Result<(TvReceiver, TvSender), LinkError> {
    let (mut input, output) = Input::start(stream, Role::Client, timeout, |socket, config| {
        match tungstenite::client::client_with_config("ws://pc/", socket, Some(config)) {
            Ok((websocket, _)) => Ok(websocket),
            Err(HandshakeError::Interrupted(_)) => Err(LinkError::Timeout),
            Err(HandshakeError::Failure(e)) => Err(upgrade_error(e)),
        }
    })?;
    let ephemeral = Ephemeral::generate()?;
    let client_hello = ephemeral.client_hello(key.id());
    output.send(client_hello.clone())?;

    let server_hello = input.read()?.ok_or(LinkError::Timeout)?;
    let server_point = crypto::parse_server_hello(&server_hello)?;
    let mut keys = ephemeral.agree(&server_point, key, &client_hello, &server_hello);
    let proof = keys
        .server
        .open(&input.read()?.ok_or(LinkError::Timeout)?)?;
    if Frame::<PcMessage>::decode(&proof)? != Frame::Ready {
        return Err(LinkError::Protocol(
            "a message came before the handshake was finished",
        ));
    }
    let sender = Sender::new(output, keys.client);
    sender.send(Frame::Ready)?;
    Ok((
        TvReceiver(Receiver::new(input, keys.server, sender.clone())),
        TvSender(sender),
    ))
}

impl TvReceiver {
    pub fn recv(&mut self) -> Result<PcMessage, LinkError> {
        self.0.recv()
    }
}

impl TvSender {
    pub fn send(&self, message: TvMessage) -> Result<(), LinkError> {
        self.0.send(Frame::Message(message))
    }

    pub fn close(&self) {
        self.0.close();
    }
}
