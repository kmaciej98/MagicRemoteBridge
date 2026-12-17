// SPDX-License-Identifier: Apache-2.0

use std::{
    marker::PhantomData,
    net::TcpStream,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use tungstenite::{
    handshake::server::{ErrorResponse, Request, Response},
    http::{header::ORIGIN, StatusCode},
    protocol::{frame::coding::CloseCode, CloseFrame, Role},
    HandshakeError,
};

use crate::{
    crypto::{self, Cipher, Ephemeral},
    message::{Frame, Wire},
    wire::{Input, Output},
    KeyId, LinkError, PairingKey, PcMessage, TvMessage,
};

/// How long to wait for a sign of life before asking for one, and how often to ask before giving up.
const PING_INTERVAL: Duration = Duration::from_secs(4);
const MAX_SILENT_INTERVALS: u32 = 3;

/// WebSocket close codes that tell the TV what to show. They are not authenticated and nothing else depends on them.
const CLOSE_UNKNOWN_KEY: u16 = 4001;
const CLOSE_VERSION: u16 = 4002;

/// The receiving half of a connection to a TV. Dropping it ends the connection.
pub struct LinkReceiver(Receiver<TvMessage, PcMessage>);

/// The sending half of a connection to a TV.
#[derive(Clone)]
pub struct LinkSender(Sender<PcMessage>);

/// Takes a connection from a TV and returns when the TV has proved that it knows the pairing key.
///
/// `timeout` is for all of it together. `find_key` is asked for the key with the id that the TV names.
pub fn accept(
    stream: TcpStream,
    find_key: &dyn Fn(&KeyId) -> Option<PairingKey>,
    timeout: Duration,
) -> Result<(KeyId, LinkReceiver, LinkSender), LinkError> {
    let (mut input, output) = Input::start(stream, Role::Server, timeout, |socket, config| {
        tungstenite::accept_hdr_with_config(socket, refuse_web_pages, Some(config)).map_err(|e| {
            match e {
                HandshakeError::Interrupted(_) => LinkError::Timeout,
                HandshakeError::Failure(e) => upgrade_error(e),
            }
        })
    })?;
    match authenticate(&mut input, &output, find_key) {
        Ok((id, incoming, outgoing)) => {
            let sender = Sender::new(output, outgoing);
            Ok((
                id,
                LinkReceiver(Receiver::new(input, incoming, sender.clone())),
                LinkSender(sender),
            ))
        }
        Err(e) => {
            let code = match e {
                LinkError::UnknownKey => Some(CLOSE_UNKNOWN_KEY),
                LinkError::Version(_) => Some(CLOSE_VERSION),
                _ => None,
            };
            if let Some(code) = code {
                let reason = CloseFrame {
                    code: CloseCode::from(code),
                    reason: "".into(),
                };
                // The connection ends anyway, the TV just does not learn why.
                let _ = output.send_frame(tungstenite::protocol::frame::Frame::close(Some(reason)));
            }
            output.close();
            Err(e)
        }
    }
}

fn authenticate(
    input: &mut Input,
    output: &Output,
    find_key: &dyn Fn(&KeyId) -> Option<PairingKey>,
) -> Result<(KeyId, Cipher, Cipher), LinkError> {
    let client_hello = input.read()?.ok_or(LinkError::Timeout)?;
    let (id, client_point) = crypto::parse_client_hello(&client_hello)?;
    let key = find_key(&id).ok_or(LinkError::UnknownKey)?;

    let ephemeral = Ephemeral::generate()?;
    let server_hello = ephemeral.server_hello();
    let mut keys = ephemeral.agree(&client_point, &key, &client_hello, &server_hello);
    output.send(server_hello)?;
    output.send(keys.server.seal(&Frame::<PcMessage>::Ready.encode())?)?;

    let proof = keys
        .client
        .open(&input.read()?.ok_or(LinkError::Timeout)?)?;
    match Frame::<TvMessage>::decode(&proof)? {
        Frame::Ready => Ok((id, keys.client, keys.server)),
        _ => Err(LinkError::Protocol(
            "a message came before the handshake was finished",
        )),
    }
}

/// Browsers say which site a connection comes from. The TV app is a local file, so a site on the web has no business here.
/// It could not do anything without the pairing key, this only ends it earlier.
#[allow(clippy::result_large_err)] // The signature is given by the library.
fn refuse_web_pages(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    let from_web = request.headers().get_all(ORIGIN).iter().any(|origin| {
        let origin = origin.as_bytes().to_ascii_lowercase();
        origin.starts_with(b"http:") || origin.starts_with(b"https:")
    });
    if from_web {
        let mut refusal = ErrorResponse::new(None);
        *refusal.status_mut() = StatusCode::FORBIDDEN;
        return Err(refusal);
    }
    Ok(response)
}

pub(crate) fn upgrade_error(e: tungstenite::Error) -> LinkError {
    match LinkError::from(e) {
        LinkError::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => LinkError::Timeout,
        other => other,
    }
}

impl LinkReceiver {
    /// Waits for the next message. Also keeps the connection alive, so call it again soon after it returned.
    /// After an error the connection is closed.
    pub fn recv(&mut self) -> Result<TvMessage, LinkError> {
        self.0.recv()
    }
}

impl LinkSender {
    pub fn send(&self, message: PcMessage) -> Result<(), LinkError> {
        self.0.send(Frame::Message(message))
    }

    /// Ends the connection. [`LinkReceiver::recv`] returns at once, whatever thread it is waiting in.
    pub fn close(&self) {
        self.0.output.close();
    }
}

/// Receives `In` messages, and knows how to answer pings among the `Out` messages. Both sides of a connection work the same.
pub(crate) struct Receiver<In, Out: Wire> {
    input: Input,
    cipher: Cipher,
    sender: Sender<Out>,
    ended: bool,
    _messages: PhantomData<fn() -> In>,
}

impl<In: Wire, Out: Wire> Receiver<In, Out> {
    pub fn new(input: Input, cipher: Cipher, sender: Sender<Out>) -> Self {
        Self {
            input,
            cipher,
            sender,
            ended: false,
            _messages: PhantomData,
        }
    }

    pub fn recv(&mut self) -> Result<In, LinkError> {
        // Messages that were received before the error may still be in the buffer, and must not count any more.
        if self.ended {
            return Err(LinkError::Closed);
        }
        self.next_message().inspect_err(|_| {
            self.ended = true;
            self.sender.output.close();
        })
    }

    fn next_message(&mut self) -> Result<In, LinkError> {
        let mut silent_intervals = 0;
        loop {
            self.input.set_deadline(Instant::now() + PING_INTERVAL);
            let Some(sealed) = self.input.read()? else {
                silent_intervals += 1;
                if silent_intervals == MAX_SILENT_INTERVALS {
                    return Err(LinkError::PeerSilent);
                }
                self.sender.send(Frame::Ping)?;
                continue;
            };
            silent_intervals = 0;
            match Frame::decode(&self.cipher.open(&sealed)?)? {
                Frame::Message(message) => return Ok(message),
                Frame::Ping => self.sender.send(Frame::Pong)?,
                Frame::Pong => {}
                Frame::Ready => {
                    return Err(LinkError::Protocol("the handshake was already finished"))
                }
            }
        }
    }
}

impl<In, Out: Wire> Drop for Receiver<In, Out> {
    fn drop(&mut self) {
        self.sender.output.close();
    }
}

pub(crate) struct Sender<Out> {
    output: Arc<Output>,
    /// Locked until the message is written, because the order on the wire has to be the order of the nonces.
    cipher: Arc<Mutex<Cipher>>,
    _messages: PhantomData<fn(Out)>,
}

impl<Out: Wire> Sender<Out> {
    pub fn new(output: Arc<Output>, cipher: Cipher) -> Self {
        Self {
            output,
            cipher: Arc::new(Mutex::new(cipher)),
            _messages: PhantomData,
        }
    }

    pub fn send(&self, frame: Frame<Out>) -> Result<(), LinkError> {
        let mut cipher = self.cipher.lock().unwrap_or_else(PoisonError::into_inner);
        let sealed = cipher.seal(&frame.encode())?;
        self.output.send(sealed)
    }

    #[cfg(any(test, feature = "client"))]
    pub fn close(&self) {
        self.output.close();
    }
}

impl<Out> Clone for Sender<Out> {
    fn clone(&self) -> Self {
        Self {
            output: self.output.clone(),
            cipher: self.cipher.clone(),
            _messages: PhantomData,
        }
    }
}
