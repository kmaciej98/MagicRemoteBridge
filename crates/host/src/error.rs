// SPDX-License-Identifier: Apache-2.0

use std::{fmt::Display, io};

/// Something went wrong on this PC. The text is for the log, in English.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An operation of the operating system failed.
    #[error("{what}: {source}")]
    System { what: String, source: io::Error },
    #[error("the settings cannot be read: {0}")]
    BadConfig(String),
    /// The settings come from a newer program and would lose something if this one saved them.
    #[error("the settings were written by a newer version of the program")]
    NewerConfig,
    #[error("{0}")]
    Other(String),
}

/// Adds what was being done to an error of the operating system.
pub(crate) trait Context<T> {
    fn context(self, what: impl Display) -> Result<T, Error>;
}

impl<T, E: Into<io::Error>> Context<T> for Result<T, E> {
    fn context(self, what: impl Display) -> Result<T, Error> {
        self.map_err(|e| Error::System {
            what: what.to_string(),
            source: e.into(),
        })
    }
}
