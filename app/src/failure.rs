// SPDX-License-Identifier: Apache-2.0

use std::fmt::Display;

use mrb_host::setup::SetupError;
use mrb_tv::TvError;
use serde::Serialize;

/// Errors that the page can explain. Its texts are in `ui/src/texts.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Code {
    Unreachable,
    KeyServerOff,
    WrongPassphrase,
    HostKeyChanged,
    DevModeExpired,
    Rejected,
    NoPcAddress,
    NotAllowed,
    BadSettings,
    NewerSettings,
    SetupBroken,
    /// An older service of this program is still being removed by Windows.
    ServiceBeingRemoved,
    /// The setup file was replaced or moved while it ran with administrator rights.
    SetupFileChanged,
    Other,
}

/// What a command answers to the page when it fails.
#[derive(Debug, Serialize)]
pub struct Failure {
    code: Code,
    /// For somebody who can read it, in English.
    detail: Option<String>,
}

impl Failure {
    pub fn new(code: Code, detail: impl Display) -> Self {
        Self {
            code,
            detail: Some(detail.to_string()),
        }
    }

    pub fn other(detail: impl Display) -> Self {
        Self::new(Code::Other, detail)
    }
}

impl From<Code> for Failure {
    fn from(code: Code) -> Self {
        Self { code, detail: None }
    }
}

impl From<mrb_host::Error> for Failure {
    fn from(error: mrb_host::Error) -> Self {
        let code = match &error {
            mrb_host::Error::BadConfig(_) => Code::BadSettings,
            mrb_host::Error::NewerConfig => Code::NewerSettings,
            mrb_host::Error::ServiceBeingRemoved => Code::ServiceBeingRemoved,
            mrb_host::Error::System { source, .. }
                if source.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                Code::NotAllowed
            }
            _ => Code::Other,
        };
        Self::new(code, error)
    }
}

impl From<TvError> for Failure {
    fn from(error: TvError) -> Self {
        let code = match &error {
            TvError::Unreachable => Code::Unreachable,
            TvError::KeyServerOff => Code::KeyServerOff,
            TvError::WrongPassphrase => Code::WrongPassphrase,
            TvError::HostKeyChanged => Code::HostKeyChanged,
            TvError::DevModeExpired => Code::DevModeExpired,
            TvError::Rejected(_) => Code::Rejected,
            TvError::Package(_) | TvError::Connection(_) => Code::Other,
        };
        Self::new(code, error)
    }
}

impl From<SetupError> for Failure {
    fn from(error: SetupError) -> Self {
        let code = match &error {
            SetupError::NotElevated => Code::NotAllowed,
            SetupError::Failed {
                cause: mrb_host::Error::ServiceBeingRemoved,
                ..
            } => Code::ServiceBeingRemoved,
            SetupError::Failed {
                cause: mrb_host::Error::SetupFileChanged,
                ..
            } => Code::SetupFileChanged,
            SetupError::Failed { undone: false, .. } => Code::SetupBroken,
            SetupError::Failed { .. } => Code::Other,
        };
        Self::new(code, error)
    }
}
