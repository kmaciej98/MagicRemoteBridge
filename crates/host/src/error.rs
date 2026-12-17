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
    /// Windows still removes an older service of this program. Something has it open: usually the Services console, else
    /// only a restart of Windows helps.
    #[error(
        "Windows is still removing the service: close the Services console or restart Windows"
    )]
    ServiceBeingRemoved,
    /// The service is stopping and does not take commands any more. Nothing needs to be done, it reads everything again
    /// when it starts.
    #[error("the service is stopping")]
    ServiceStopping,
    /// The setup refuses to install itself: its file was moved or replaced after it was started, or another program had it
    /// open so that it could not be protected.
    #[error("the setup file was moved or changed after it was started")]
    SetupFileChanged,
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

impl Error {
    /// The number of the Windows error, if it is one.
    pub(crate) fn windows_code(&self) -> Option<u32> {
        let Self::System { source, .. } = self else {
            return None;
        };
        let code = source.raw_os_error()?.cast_unsigned();
        // Wrapped into an HRESULT the number is in the lower half.
        Some(if code >> 16 == 0x8007 {
            code & 0xFFFF
        } else {
            code
        })
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::ERROR_SERVICE_MARKED_FOR_DELETE;

    use super::*;

    #[test]
    fn windows_codes() {
        let wrapped = windows::core::Error::from(ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult());
        assert_eq!(
            Err::<(), _>(wrapped)
                .context("x")
                .unwrap_err()
                .windows_code(),
            Some(1072)
        );
        let plain = io::Error::from_raw_os_error(5);
        assert_eq!(
            Err::<(), _>(plain).context("x").unwrap_err().windows_code(),
            Some(5)
        );
        assert_eq!(Error::NewerConfig.windows_code(), None);
    }
}
