// SPDX-License-Identifier: Apache-2.0

//! What the service is doing, for the tray and the settings window. Every user can read it.

use std::{fs, net::IpAddr};

use serde::{Deserialize, Serialize};

use crate::{
    config::write_atomically,
    paths,
    win::{scm::Service, security},
    Error, Result,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    NotInstalled,
    Stopped,
    Starting,
    Running,
    Stopping,
}

/// Why the service cannot do what it should. It keeps trying, so the problem disappears by itself when it is solved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Problem {
    /// Another program uses the port.
    PortInUse { port: u16 },
    /// The port cannot be opened for another reason.
    CannotListen { port: u16, reason: String },
    /// The network adapter from the settings is not connected.
    AdapterMissing,
    /// The settings cannot be read. The last good ones are used, or the defaults.
    BadConfig { reason: String },
    /// Input does not work because the agent does not start or keeps crashing.
    NoInput { reason: String },
    /// A TV with a pairing key this PC does not know tried to connect. The app must be installed on it again.
    UnknownTv { address: IpAddr },
    /// A TV with an app from an older version of this program tried to connect. The app must be installed on it again.
    TvAppOutdated { address: IpAddr },
    /// The PC should have shut down but stays on, because other users are logged on and could lose their work.
    OtherUsersLoggedOn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub service: ServiceState,
    /// The TVs that are connected now.
    pub connected: Vec<ConnectedTv>,
    pub problem: Option<Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectedTv {
    /// [`crate::config::TvConfig::id`].
    pub id: String,
    pub name: String,
}

/// What the service writes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Published {
    /// Tells a file of the running service from one that was left behind by a crash.
    pub process: u32,
    pub connected: Vec<ConnectedTv>,
    pub problem: Option<Problem>,
}

/// The state of the service now. Cheap enough to be called every second.
pub fn read() -> Status {
    let (state, process) = match Service::for_query() {
        Ok(None) => (ServiceState::NotInstalled, 0),
        Ok(Some(service)) => service
            .status()
            .map_or((ServiceState::Stopped, 0), |s| (s.state, s.process)),
        Err(_) => (ServiceState::Stopped, 0),
    };
    combine(state, process, read_published())
}

fn read_published() -> Option<Published> {
    let text = fs::read(paths::status_file().ok()?).ok()?;
    serde_json::from_slice(&text).ok()
}

fn combine(service: ServiceState, process: u32, published: Option<Published>) -> Status {
    let current = published
        .filter(|p| service == ServiceState::Running && p.process == process)
        .unwrap_or_default();
    Status {
        service,
        connected: current.connected,
        problem: current.problem,
    }
}

impl Published {
    pub fn write(&self) -> Result<()> {
        let text = serde_json::to_vec(self).map_err(|e| Error::Other(e.to_string()))?;
        write_atomically(
            &paths::status_file()?,
            &text,
            Some(security::USERS_MAY_READ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_a_dead_service_are_ignored() {
        let tv = ConnectedTv {
            id: "1".into(),
            name: "TV".into(),
        };
        let published = Published {
            process: 7,
            connected: vec![tv.clone()],
            problem: Some(Problem::PortInUse { port: 5 }),
        };
        let status = combine(ServiceState::Running, 7, Some(published.clone()));
        assert_eq!(
            (status.connected, status.problem),
            (vec![tv], Some(Problem::PortInUse { port: 5 }))
        );
        for (state, process) in [(ServiceState::Running, 8), (ServiceState::Stopped, 7)] {
            let status = combine(state, process, Some(published.clone()));
            assert!(status.connected.is_empty() && status.problem.is_none());
        }
        assert!(combine(ServiceState::Running, 7, None).connected.is_empty());
    }

    #[test]
    fn reading_never_fails() {
        read();
    }
}
