// SPDX-License-Identifier: Apache-2.0

//! Small things around the windows of the program: one instance of each, and opening pages and files.

use std::{
    hash::{BuildHasher, Hasher, RandomState},
    io,
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE},
        System::{SystemInformation::GetWindowsDirectoryW, Threading::CreateMutexW},
        UI::WindowsAndMessaging::{
            FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
        },
    },
};

/// Keeps a second instance in the same session from starting. Ends with the process.
pub struct Instance {
    _mutex: HANDLE,
}

impl Instance {
    /// Returns `None` if there already is one.
    pub fn claim(name: &str) -> Option<Self> {
        let name = HSTRING::from(format!("Local\\MagicRemoteBridge.{name}"));
        // SAFETY: The name is valid for the call.
        match unsafe { CreateMutexW(None, false, &name) } {
            // SAFETY: Has no requirements.
            Ok(_) if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS => None,
            // Made by an instance with administrator rights.
            Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => None,
            Ok(mutex) => Some(Self { _mutex: mutex }),
            // Without a mutex two instances are possible. That is better than none.
            Err(_) => Some(Self {
                _mutex: HANDLE::default(),
            }),
        }
    }
}

/// Brings the window with this class to the front, also if it belongs to another process. Returns whether that worked.
pub fn show_window(class: &str) -> bool {
    let class = HSTRING::from(class);
    // SAFETY: The class name is valid for the call, and the window functions accept windows that are gone meanwhile.
    unsafe {
        let Ok(window) = FindWindowW(&class, None) else {
            return false;
        };
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window).as_bool() && !IsIconic(window).as_bool()
    }
}

/// Opens a web page or a file in the user's program for it.
///
/// Through Explorer, which is already running without administrator rights, so that what it opens has none either.
pub fn open(target: &str) -> io::Result<()> {
    Command::new(windows_folder().join("explorer.exe"))
        .arg(target)
        .spawn()
        .map(drop)
}

/// Starts a program and does not wait for it.
pub fn start(program: &Path, arguments: &[&str]) -> io::Result<()> {
    Command::new(program).args(arguments).spawn().map(drop)
}

/// A number that nobody can guess, for names of temporary files. The standard library seeds its hash tables with it.
pub fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// From Windows, not from the environment, which the user controls even for a process with administrator rights.
pub fn windows_folder() -> PathBuf {
    let mut buffer = [0; 260];
    // SAFETY: The buffer is valid for the call, which is told its length.
    let length = unsafe { GetWindowsDirectoryW(Some(&mut buffer)) } as usize;
    String::from_utf16_lossy(&buffer[..length]).into()
}
