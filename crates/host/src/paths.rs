// SPDX-License-Identifier: Apache-2.0

//! Where the program and its files are. The places come from Windows and never from environment variables, because part of
//! this runs as SYSTEM.

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    core::GUID,
    Win32::{
        System::{
            Com::CoTaskMemFree,
            SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW},
        },
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
            SHGetKnownFolderPath, KF_FLAG_DEFAULT,
        },
    },
};

use crate::{error::Context, Result, NAME};

pub fn install_folder() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join(NAME))
}

/// The installed program, whether it is there or not.
pub fn installed_exe() -> Result<PathBuf> {
    Ok(install_folder()?.join(format!("{NAME}.exe")))
}

/// The folder with the settings, the status and the logs.
pub fn data_folder() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramData)?.join(NAME))
}

pub fn config_file() -> Result<PathBuf> {
    Ok(data_folder()?.join("config.json"))
}

pub fn status_file() -> Result<PathBuf> {
    Ok(data_folder()?.join("status.json"))
}

pub fn log_folder() -> Result<PathBuf> {
    Ok(data_folder()?.join("logs"))
}

pub(crate) fn start_menu_shortcut() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_CommonPrograms)?.join(format!("{NAME}.lnk")))
}

pub(crate) fn system_folder() -> PathBuf {
    folder_from(|buffer| {
        // SAFETY: The buffer is valid for the call, which is told its length.
        unsafe { GetSystemDirectoryW(Some(buffer)) }
    })
}

pub(crate) fn windows_temp_folder() -> PathBuf {
    let windows = folder_from(|buffer| {
        // SAFETY: The buffer is valid for the call, which is told its length.
        unsafe { GetWindowsDirectoryW(Some(buffer)) }
    });
    windows.join("Temp")
}

fn folder_from(read: impl FnOnce(&mut [u16]) -> u32) -> PathBuf {
    // Windows limits both folders to MAX_PATH.
    let mut buffer = [0; 260];
    let length = read(&mut buffer) as usize;
    OsString::from_wide(&buffer[..length]).into()
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    // SAFETY: `id` is valid for the call.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
        .context("finding a system folder")?;
    // SAFETY: On success the function returns a null-terminated string.
    let folder = OsString::from_wide(unsafe { path.as_wide() });
    // SAFETY: The string was allocated for the caller and is not used any more.
    unsafe { CoTaskMemFree(Some(path.as_ptr().cast())) };
    Ok(folder.into())
}
