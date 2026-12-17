// SPDX-License-Identifier: Apache-2.0

//! Small safe wrappers around the parts of the Windows API that several modules need.

pub mod pipe;
pub mod process;
pub mod scm;
pub mod security;
pub mod sync;

use std::{
    ffi::OsStr,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
};

use windows::{
    core::HSTRING,
    Win32::{
        Foundation::HANDLE,
        Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
        System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

/// Call this first in `main`. Libraries that are loaded from now on come from the Windows folder only, not from the folder
/// of the program, which for a downloaded setup is full of other downloads. A setup with administrator rights also keeps its
/// own file open, so that nobody can replace it before it is installed.
pub fn harden_process() {
    // SAFETY: Has no requirements. Fails only for invalid flags.
    let result = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    debug_assert!(result.is_ok());
    crate::setup::hold_own_file();
}

/// Null-terminated UTF-16 for the Windows API.
pub fn wide(text: impl AsRef<OsStr>) -> HSTRING {
    HSTRING::from(text.as_ref())
}

/// Takes over a handle, so that it gets closed.
///
/// # Safety
/// `handle` is valid, is closed with `CloseHandle`, and nobody else closes it.
pub unsafe fn own(handle: HANDLE) -> OwnedHandle {
    // SAFETY: Promised by the caller.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// The handle for a call into the Windows API. Valid for as long as its owner lives.
pub fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// Random bytes as hexadecimal digits, for names that nobody can guess or use twice.
///
/// # Panics
/// If Windows has no random numbers. It does not happen on supported versions.
pub fn random_hex(bytes: usize) -> String {
    let mut random = vec![0; bytes];
    // SAFETY: The buffer is valid for the call.
    let status = unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(status.is_ok(), "Windows must provide random numbers");
    random.iter().map(|b| format!("{b:02x}")).collect()
}

/// A command line for `CreateProcess` whose first part is the program. Windows itself splits only at the quotes.
///
/// The arguments are ours and contain neither quotes nor backslashes.
pub fn command_line(exe: &Path, arguments: &[&str]) -> String {
    format!("\"{}\" {}", exe.display(), self::arguments(arguments))
}

pub fn arguments(arguments: &[&str]) -> String {
    debug_assert!(arguments.iter().all(|a| !a.contains(['"', '\\'])));
    let quoted = arguments
        .iter()
        .map(|a| match a.is_empty() || a.contains([' ', '\t']) {
            true => format!("\"{a}\""),
            false => (*a).to_owned(),
        });
    quoted.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub mod testing {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    /// A new folder that is deleted at the end of the test.
    pub struct TempFolder(PathBuf);

    impl TempFolder {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!("mrb-host-test-{}", super::random_hex(8)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            // Only a leftover in the folder for temporary files if it fails.
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_are_quoted() {
        let exe = Path::new(r"C:\Program Files\MagicRemoteBridge\MagicRemoteBridge.exe");
        assert_eq!(
            command_line(exe, &["--agent", "a b"]),
            r#""C:\Program Files\MagicRemoteBridge\MagicRemoteBridge.exe" --agent "a b""#
        );
    }

    #[test]
    fn random_names_differ() {
        let name = random_hex(16);
        assert_eq!(name.len(), 32);
        assert_ne!(name, random_hex(16));
    }
}
