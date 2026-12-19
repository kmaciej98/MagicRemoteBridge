// SPDX-License-Identifier: Apache-2.0

//! The Windows side of MagicRemoteBridge.
//!
//! - [`service`] talks to the TVs. It runs as a Windows service.
//! - [`agent`] moves the pointer and presses keys. The service starts it in the session the user sees.
//! - [`user_task`] does what needs the profile of the logged-on user. The agent or the service starts it.
//! - [`config`], [`status`] and [`net`] are what the settings window works with.
//! - [`setup`] installs, updates and removes the program.
//! - [`dev`] runs the service and the agent in one ordinary process.

pub mod agent;
pub mod config;
pub mod dev;
mod error;
pub mod log;
pub mod net;
pub mod paths;
pub mod quit;
pub mod service;
pub mod setup;
pub mod status;
pub mod user_task;
mod win;

pub use error::Error;
pub use win::harden_process;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The name people see.
pub const NAME: &str = "MagicRemoteBridge";
pub const PUBLISHER: &str = "kmaciej98";
/// Set by the build (`build.ps1 -Version`). The version in Cargo.toml stays 0.0.0, which marks a development build.
pub const VERSION: &str = match option_env!("MRB_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
