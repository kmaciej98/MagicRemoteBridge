// SPDX-License-Identifier: Apache-2.0

use std::io;

use tungstenite::error::{Error as WsError, ProtocolError};

/// Why a connection could not be made or has ended. The connection is closed in every case.
#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("the other side did not finish the handshake in time")]
    Timeout,
    #[error("the other side does not answer any more")]
    PeerSilent,
    #[error("the connection was closed")]
    Closed,
    #[error("the TV uses a pairing key this PC does not know")]
    UnknownKey,
    #[error("the other side speaks version {0} of the protocol")]
    Version(u8),
    #[error("a message could not be authenticated")]
    Authentication,
    #[error("the other side broke the protocol: {0}")]
    Protocol(&'static str),
    #[error("not a valid WebSocket connection: {0}")]
    WebSocket(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl From<WsError> for LinkError {
    fn from(e: WsError) -> Self {
        match e {
            WsError::ConnectionClosed
            | WsError::AlreadyClosed
            | WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => Self::Closed,
            WsError::Io(e) => Self::Io(e),
            other => Self::WebSocket(other.to_string()),
        }
    }
}
