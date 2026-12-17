// SPDX-License-Identifier: Apache-2.0

//! The encrypted connection between the TV app and the PC.
//!
//! The TV connects to the PC with a WebSocket. Both sides prove inside it that they know the same [`PairingKey`], and
//! every message after that is encrypted and authenticated. `docs/protocol.md` describes the bytes on the wire.
//!
//! What arrives here steers a PC, so nothing from the network is trusted: every message has one exact size, and the first
//! thing that is out of order ends the connection.

mod connection;
mod crypto;
mod error;
mod key;
mod message;
mod ports;
mod wire;

#[cfg(any(test, feature = "client"))]
mod client;
#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "client"))]
pub use client::{connect, TvReceiver, TvSender};
pub use connection::{accept, LinkReceiver, LinkSender};
pub use error::LinkError;
pub use key::{InvalidKey, KeyId, PairingKey};
pub use message::{PcMessage, TvMessage};
pub use ports::{tv_can_use_port, BROWSER_BLOCKED_PORTS};
