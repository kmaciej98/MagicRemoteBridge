// SPDX-License-Identifier: Apache-2.0

//! WebSocket messages over TCP, with a deadline for reading and with writing from several threads.

use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

use tungstenite::{
    protocol::{
        frame::{
            coding::{Data, OpCode},
            Frame,
        },
        Role, WebSocketConfig,
    },
    Message, WebSocket,
};

use crate::LinkError;

/// No valid message is longer than the first one, which has 77 bytes.
const MAX_MESSAGE: usize = 128;
/// The peer does not read. Waiting longer would block whoever wants to send.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Windows does not wake a thread that waits for data when another thread shuts the socket down, so the waiting one looks
/// from time to time whether it should stop.
const CLOSE_CHECK_INTERVAL: Duration = Duration::from_millis(200);

/// The writing half, shared by everything that sends.
pub struct Output {
    socket: TcpStream,
    role: Role,
    whole_frames: Mutex<()>,
    closed: AtomicBool,
}

impl Output {
    pub fn send(&self, message: Vec<u8>) -> Result<(), LinkError> {
        self.send_frame(Frame::message(message, OpCode::Data(Data::Binary), true))
    }

    pub fn send_frame(&self, mut frame: Frame) -> Result<(), LinkError> {
        if self.role == Role::Client {
            // Clients have to mask what they send, to protect proxies from chosen content. This content is encrypted.
            frame.header_mut().mask = Some([0; 4]);
        }
        let mut bytes = Vec::with_capacity(frame.len());
        frame.format(&mut bytes)?;
        Ok(self.write(&bytes)?)
    }

    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let _lock = self
            .whole_frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (&self.socket).write_all(bytes).inspect_err(|_| {
            // Part of the frame may be on its way, so nothing that follows could be understood.
            self.close();
        })
    }

    /// Ends the connection at once, also for a thread that is waiting in [`Input::read`].
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        // Fails only if the connection is already gone.
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

/// What the WebSocket library reads from and writes to.
pub struct Socket {
    output: Arc<Output>,
    deadline: Instant,
}

impl Read for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.output.closed.load(Ordering::Acquire) {
                return Ok(0);
            }
            // The deadline is for the whole message: a peer that sends a byte now and then must not get around it.
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // Zero would mean "no timeout" to the operating system, which counts in milliseconds.
            let wait = left.clamp(Duration::from_millis(1), CLOSE_CHECK_INTERVAL);
            self.output.socket.set_read_timeout(Some(wait))?;
            match (&self.output.socket).read(buffer) {
                // The name depends on the operating system.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                result => return result,
            }
        }
    }
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.output.write(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The reading half.
pub struct Input {
    websocket: WebSocket<Socket>,
}

impl Input {
    /// Starts a connection. `upgrade` does the WebSocket handshake over the socket.
    pub fn start(
        socket: TcpStream,
        role: Role,
        timeout: Duration,
        upgrade: impl FnOnce(Socket, WebSocketConfig) -> Result<WebSocket<Socket>, LinkError>,
    ) -> Result<(Self, Arc<Output>), LinkError> {
        socket.set_nonblocking(false)?;
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(WRITE_TIMEOUT.min(timeout)))?;
        let output = Arc::new(Output {
            socket,
            role,
            whole_frames: Mutex::new(()),
            closed: AtomicBool::new(false),
        });
        let config = WebSocketConfig::default()
            .read_buffer_size(1024)
            .write_buffer_size(0)
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let socket = Socket {
            output: output.clone(),
            deadline: Instant::now() + timeout,
        };
        Ok((
            Self {
                websocket: upgrade(socket, config)?,
            },
            output,
        ))
    }

    /// Returns the next message, or `None` if the deadline passes first. Reading can go on after that.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>, LinkError> {
        match self.websocket.read() {
            Ok(Message::Binary(bytes)) => Ok(Some(bytes.into())),
            Ok(Message::Close(_)) => Err(LinkError::Closed),
            Ok(_) => Err(LinkError::Protocol("only binary messages are allowed")),
            Err(tungstenite::Error::Io(e)) if e.kind() == io::ErrorKind::TimedOut => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.websocket.get_mut().deadline = deadline;
    }
}
