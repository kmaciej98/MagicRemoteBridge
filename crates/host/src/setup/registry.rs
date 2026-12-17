// SPDX-License-Identifier: Apache-2.0

//! What the installation writes into the registry.

use std::{fs, path::Path};

use windows::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
    System::SystemInformation::GetLocalTime,
};
use windows_registry::{Key, CURRENT_USER, LOCAL_MACHINE};

use crate::{error::Context, win::command_line, Result, NAME, PUBLISHER};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MagicRemoteBridge";
const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows notes programs that were switched off in its list of startup apps. The first byte is odd then.
const STARTUP_APPROVED: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const EVENT_SOURCE: &str =
    r"SYSTEM\CurrentControlSet\Services\EventLog\Application\MagicRemoteBridge";

pub fn installed_version() -> Option<String> {
    LOCAL_MACHINE
        .open(UNINSTALL)
        .ok()?
        .get_string("DisplayVersion")
        .ok()
}

/// The entry in the list of installed apps.
pub fn add_to_apps_list(version: &str, exe: &Path) -> Result<()> {
    let key = LOCAL_MACHINE
        .create(UNINSTALL)
        .context("adding the program to the list of apps")?;
    let folder = exe.parent().unwrap_or(exe).display().to_string();
    let size_kb = fs::metadata(exe).map_or(0, |m| m.len() / 1024);
    // SAFETY: Has no requirements.
    let today = unsafe { GetLocalTime() };
    let write = || {
        key.set_string("DisplayName", NAME)?;
        key.set_string("Publisher", PUBLISHER)?;
        key.set_string("DisplayIcon", exe.display().to_string())?;
        key.set_string("InstallLocation", folder)?;
        key.set_string(
            "InstallDate",
            format!("{}{:02}{:02}", today.wYear, today.wMonth, today.wDay),
        )?;
        key.set_u32("EstimatedSize", u32::try_from(size_kb).unwrap_or(0))?;
        key.set_string("UninstallString", command_line(exe, &["--uninstall"]))?;
        key.set_string(
            "QuietUninstallString",
            command_line(exe, &["--uninstall", "--quiet"]),
        )?;
        key.set_string("URLInfoAbout", env!("CARGO_PKG_REPOSITORY"))?;
        key.set_u32("NoModify", 1)?;
        key.set_u32("NoRepair", 1)?;
        // The last one, because `installed_version` reads it.
        key.set_string("DisplayVersion", version)
    };
    write().context("adding the program to the list of apps")
}

pub fn remove_from_apps_list() -> Result<()> {
    remove_key(UNINSTALL).context("removing the program from the list of apps")
}

/// Whether the tray starts when somebody logs on.
pub fn tray_starts() -> bool {
    let listed = LOCAL_MACHINE
        .open(RUN)
        .is_ok_and(|key| key.get_string(NAME).is_ok());
    let switched_off = [LOCAL_MACHINE, CURRENT_USER].into_iter().any(|root| {
        let state = root
            .open(STARTUP_APPROVED)
            .and_then(|key| key.get_value(NAME));
        state.is_ok_and(|bytes| is_switched_off(&bytes))
    });
    listed && !switched_off
}

fn is_switched_off(state: &[u8]) -> bool {
    state.first().is_some_and(|b| b & 1 == 1)
}

pub fn set_tray_starts(on: bool, exe: &Path) -> Result<()> {
    let run = LOCAL_MACHINE
        .create(RUN)
        .context("opening the list of startup programs")?;
    if !on {
        return remove_value(&run).context("removing the tray from the startup programs");
    }
    run.set_string(NAME, command_line(exe, &["--tray"]))
        .context("adding the tray to the startup programs")
}

/// The user decides again, so an older decision in the Windows list of startup apps does not count any more.
pub fn forget_switched_off() -> Result<()> {
    for root in [LOCAL_MACHINE, CURRENT_USER] {
        if let Ok(key) = root.options().read().write().open(STARTUP_APPROVED) {
            remove_value(&key).context("allowing the tray to start")?;
        }
    }
    Ok(())
}

/// Lets the event viewer show our entries as plain text.
pub fn add_event_source() -> Result<()> {
    let write = || {
        let key = LOCAL_MACHINE.create(EVENT_SOURCE)?;
        // Part of Windows. Its messages 1 to 1000 consist of nothing but the text of the entry.
        key.set_expand_string("EventMessageFile", r"%SystemRoot%\System32\EventCreate.exe")?;
        key.set_u32("TypesSupported", 7)
    };
    write().context("registering with the event log")
}

pub fn remove_event_source() -> Result<()> {
    remove_key(EVENT_SOURCE).context("unregistering from the event log")
}

fn remove_key(path: &str) -> windows_registry::Result<()> {
    ignore_missing(LOCAL_MACHINE.remove_tree(path))
}

fn remove_value(key: &Key) -> windows_registry::Result<()> {
    ignore_missing(key.remove_value(NAME))
}

fn ignore_missing(result: windows_registry::Result<()>) -> windows_registry::Result<()> {
    match result {
        Err(e)
            if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
                .iter()
                .any(|c| e.code() == c.to_hresult()) =>
        {
            Ok(())
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_states() {
        assert!(is_switched_off(&[3, 0, 0, 0]));
        assert!(!is_switched_off(&[2, 0, 0, 0]));
        assert!(!is_switched_off(&[]));
    }

    #[test]
    fn missing_things_are_already_removed() {
        use windows::core::Error;
        assert!(
            ignore_missing(Err(Error::from_hresult(ERROR_FILE_NOT_FOUND.to_hresult()))).is_ok()
        );
        assert!(ignore_missing(Err(Error::from_hresult(
            windows::Win32::Foundation::E_ACCESSDENIED
        )))
        .is_err());
    }
}
