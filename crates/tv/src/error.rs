// SPDX-License-Identifier: Apache-2.0

/// What can go wrong with the TV. The first ones are for the user, who can do something about them.
#[derive(Debug, thiserror::Error)]
pub enum TvError {
    /// Nothing answers at the address.
    #[error("the TV does not answer")]
    Unreachable,
    /// The TV is there, but its Developer Mode app does not give out the key.
    #[error("the Key Server of the TV is off")]
    KeyServerOff,
    #[error("the passphrase does not fit the key of the TV")]
    WrongPassphrase,
    /// Another device at this address, or the TV was reset. Pairing it again accepts the new key.
    #[error("the TV has another host key than before")]
    HostKeyChanged,
    /// The TV is there, but refuses the connection or the key.
    #[error("the TV does not give access any more, Developer Mode is off or was started anew")]
    DevModeExpired,
    /// The TV did not do what it was asked for, and this is what it says about that.
    #[error("the TV refused: {0}")]
    Rejected(String),
    #[error("the TV app cannot be built: {0}")]
    Package(String),
    /// The TV is there, but something on the way did not work, for example a call that nobody answered.
    #[error("the connection to the TV failed: {0}")]
    Connection(String),
}

impl From<russh::Error> for TvError {
    fn from(e: russh::Error) -> Self {
        Self::Connection(e.to_string())
    }
}
