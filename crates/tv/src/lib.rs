// SPDX-License-Identifier: Apache-2.0

//! Everything the PC does with the TV itself: makes the package with the TV app, and installs it over SSH.
//!
//! All functions block. They can be called from any thread, also from one that belongs to an async runtime.

mod connection;
mod error;
mod key_server;
mod luna;
mod package;
mod ssh;

pub use connection::{InstallStep, TvAccess, TvAppInfo, TvConnection, TvInfo};
pub use error::TvError;
pub use key_server::fetch_private_key;
pub use package::{build_package, TvAppSettings, WakeTarget};

/// The same for every HDMI input, so that a new installation replaces the old one.
pub const APP_ID: &str = "io.github.kmaciej98.magicremotebridge";
