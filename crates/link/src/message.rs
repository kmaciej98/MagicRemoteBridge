// SPDX-License-Identifier: Apache-2.0

//! The messages and their binary form. Every message fills one block of [`BLOCK`] bytes, so that the length of what goes
//! over the network does not tell typing from pointing.

use crate::LinkError;

pub const BLOCK: usize = 8;

/// What the TV tells the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TvMessage {
    /// Relative movement of the pointer in pixels. `time` is when the TV measured it, in ms of a clock that wraps around:
    /// the network delivers moves in bunches, and the PC can play them back in the rhythm in which they were made.
    Move { dx: i16, dy: i16, time: u16 },
    /// The wheel button (OK).
    Button { pressed: bool },
    /// The wheel button was held without moving the pointer. No [`TvMessage::Button`] is sent for that press.
    LongPress,
    /// Rotation of the wheel in Windows units: 120 is one notch, positive is away from the user.
    Wheel { delta: i16 },
    /// A button of the remote, with the key code the TV gives it.
    Key { code: u16, pressed: bool },
    /// A character from the keyboard on the TV's screen.
    Text { ch: char },
    /// Whether the pointer of the remote is active.
    PointerVisible(bool),
    /// The user agreed to [`PcMessage::ConfirmShutDown`].
    ShutDownConfirmed,
}

/// What the PC tells the TV.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcMessage {
    /// Ask the user whether the PC should be shut down.
    ConfirmShutDown,
    /// Show the keyboard on the TV's screen, or hide it.
    ToggleKeyboard,
    /// Whether the display of the PC is on. `false` while it is off or the screensaver of the PC runs, so that the TV may start its
    /// own. Sent after connecting and whenever it changes.
    PcDisplay { active: bool },
}

/// Everything that can be inside an encrypted block. `M` is what the sending side has to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame<M> {
    /// First message of each side: it proves that the sender has the pairing key.
    Ready,
    Ping,
    Pong,
    Message(M),
}

/// The binary form of one side's messages.
pub trait Wire: Sized {
    /// Returns the type byte and the content.
    fn encode(&self) -> (u8, Vec<u8>);
    fn decode(kind: u8, content: &mut Content) -> Result<Self, LinkError>;
}

impl<M: Wire> Frame<M> {
    pub fn encode(&self) -> [u8; BLOCK] {
        let (kind, content) = match self {
            Self::Ready => (0x00, Vec::new()),
            Self::Ping => (0x01, Vec::new()),
            Self::Pong => (0x02, Vec::new()),
            Self::Message(message) => message.encode(),
        };
        let mut block = [0; BLOCK];
        block[0] = kind;
        block[1..=content.len()].copy_from_slice(&content);
        block
    }

    pub fn decode(block: &[u8; BLOCK]) -> Result<Self, LinkError> {
        let mut content = Content(&block[1..]);
        let frame = match block[0] {
            0x00 => Self::Ready,
            0x01 => Self::Ping,
            0x02 => Self::Pong,
            kind => Self::Message(M::decode(kind, &mut content)?),
        };
        if content.0.iter().any(|&b| b != 0) {
            return Err(LinkError::Protocol(
                "a message is longer than its type allows",
            ));
        }
        Ok(frame)
    }
}

impl Wire for TvMessage {
    fn encode(&self) -> (u8, Vec<u8>) {
        match *self {
            Self::Move { dx, dy, time } => (
                0x10,
                [dx.to_be_bytes(), dy.to_be_bytes(), time.to_be_bytes()].concat(),
            ),
            Self::Button { pressed } => (0x11, vec![pressed.into()]),
            Self::LongPress => (0x12, Vec::new()),
            Self::Wheel { delta } => (0x13, delta.to_be_bytes().to_vec()),
            Self::Key { code, pressed } => {
                let [high, low] = code.to_be_bytes();
                (0x14, vec![high, low, pressed.into()])
            }
            Self::Text { ch } => (0x15, u32::from(ch).to_be_bytes().to_vec()),
            Self::PointerVisible(visible) => (0x16, vec![visible.into()]),
            Self::ShutDownConfirmed => (0x17, Vec::new()),
        }
    }

    fn decode(kind: u8, content: &mut Content) -> Result<Self, LinkError> {
        Ok(match kind {
            0x10 => Self::Move {
                dx: i16::from_be_bytes(content.take()?),
                dy: i16::from_be_bytes(content.take()?),
                time: u16::from_be_bytes(content.take()?),
            },
            0x11 => Self::Button {
                pressed: content.bool()?,
            },
            0x12 => Self::LongPress,
            0x13 => Self::Wheel {
                delta: i16::from_be_bytes(content.take()?),
            },
            0x14 => Self::Key {
                code: u16::from_be_bytes(content.take()?),
                pressed: content.bool()?,
            },
            0x15 => Self::Text {
                ch: char::from_u32(u32::from_be_bytes(content.take()?))
                    .ok_or(LinkError::Protocol("not a Unicode character"))?,
            },
            0x16 => Self::PointerVisible(content.bool()?),
            0x17 => Self::ShutDownConfirmed,
            _ => return Err(LinkError::Protocol("unknown message type")),
        })
    }
}

impl Wire for PcMessage {
    fn encode(&self) -> (u8, Vec<u8>) {
        match *self {
            Self::ConfirmShutDown => (0x20, Vec::new()),
            Self::ToggleKeyboard => (0x21, Vec::new()),
            Self::PcDisplay { active } => (0x22, vec![active.into()]),
        }
    }

    fn decode(kind: u8, content: &mut Content) -> Result<Self, LinkError> {
        match kind {
            0x20 => Ok(Self::ConfirmShutDown),
            0x21 => Ok(Self::ToggleKeyboard),
            0x22 => Ok(Self::PcDisplay {
                active: content.bool()?,
            }),
            _ => Err(LinkError::Protocol("unknown message type")),
        }
    }
}

/// The part of a block that has not been read yet.
pub struct Content<'a>(&'a [u8]);

impl Content<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], LinkError> {
        let (bytes, rest) = self
            .0
            .split_first_chunk()
            .ok_or(LinkError::Protocol("a message is too short"))?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn bool(&mut self) -> Result<bool, LinkError> {
        match self.take()? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(LinkError::Protocol("not a truth value")),
        }
    }
}
