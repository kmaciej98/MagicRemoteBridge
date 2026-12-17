// SPDX-License-Identifier: Apache-2.0

//! Installing, updating and removing the program on this PC.
//!
//! What happens in which order is in `plan`, and tested there with a PC that exists only in memory. How each thing is done
//! is in `machine`.

mod firewall;
mod machine;
mod plan;
mod registry;
mod shortcut;

use std::{io, path::PathBuf};

use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::ERROR_CANCELLED,
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

use crate::{
    error::Context,
    paths,
    win::{self, process, scm::Service},
    Error, Result, VERSION,
};

/// What the installation is doing, for the progress display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Preparing,
    /// Stops the service and closes the tray and the settings.
    ClosingOldVersion,
    CopyingFiles,
    /// Service, firewall, start menu, list of installed apps.
    Registering,
    StartingService,
    StartingTray,
    /// Something failed. What was there before is being restored.
    RollingBack,
    /// Only when uninstalling.
    Removing,
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("administrator rights are needed")]
    NotElevated,
    #[error("failed while {step:?}: {cause}")]
    Failed {
        step: Step,
        #[source]
        cause: Error,
        /// After an installation: whether everything is as it was before. Always false after uninstalling.
        undone: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    /// The program file.
    pub path: PathBuf,
}

impl Installed {
    /// Whether this process is the installed program, and not a setup that was downloaded.
    pub fn is_this_program(&self) -> bool {
        std::env::current_exe().is_ok_and(|exe| process::same_path(&exe, &self.path))
    }
}

/// What is installed now. Needs no rights.
pub fn installed() -> Option<Installed> {
    let path = paths::installed_exe().ok()?;
    let version = registry::installed_version()?;
    path.is_file().then_some(Installed { version, path })
}

/// Installs this program, or replaces the installed version with it. The settings are kept. If something fails, everything
/// is put back as it was.
pub fn install(progress: &mut dyn FnMut(Step)) -> Result<(), SetupError> {
    if !is_elevated() {
        return Err(SetupError::NotElevated);
    }
    let mut machine = machine::ThisPc::new().map_err(|cause| SetupError::Failed {
        step: Step::Preparing,
        cause,
        undone: true,
    })?;
    plan::install(&mut machine, VERSION, progress)
}

/// Removes the program, and with `remove_settings` also the settings and the logs. Does as much as it can and returns the
/// first error.
///
/// The process that calls this may be the installed program. Its file disappears from the folder at once, and for good as
/// soon as the process has ended, so end it soon.
pub fn uninstall(remove_settings: bool, progress: &mut dyn FnMut(Step)) -> Result<(), SetupError> {
    if !is_elevated() {
        return Err(SetupError::NotElevated);
    }
    let mut machine = machine::ThisPc::new().map_err(|cause| SetupError::Failed {
        step: Step::Preparing,
        cause,
        undone: false,
    })?;
    plan::uninstall(&mut machine, remove_settings, progress)
}

/// Whether the service and the tray start together with Windows.
pub fn start_with_windows() -> bool {
    let service = Service::for_query().ok().flatten();
    service.is_some_and(|s| s.is_automatic().unwrap_or(false)) && registry::tray_starts()
}

/// Needs administrator rights.
pub fn set_start_with_windows(on: bool) -> Result<()> {
    win::scm::required(Service::for_everything()?)?.set_automatic(on)?;
    registry::forget_switched_off()?;
    registry::set_tray_starts(on, &paths::installed_exe()?)
}

pub fn is_elevated() -> bool {
    process::is_elevated()
}

/// Starts this program again with administrator rights and other arguments. Windows asks the user. Returns false if the
/// user said no. Does not wait for the new process to end.
pub fn relaunch_elevated(args: &[&str]) -> Result<bool> {
    let exe = std::env::current_exe().context("finding this program")?;
    let (file, parameters) = (win::wide(&exe), win::wide(win::arguments(args)));
    let folder = win::wide(paths::system_folder());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The thread may end before an asynchronous start is done.
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        lpDirectory: PCWSTR(folder.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: The structure has its size set and its strings live until after the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
        Err(e) => Err(io::Error::from(e)).context("starting with administrator rights"),
    }
}
