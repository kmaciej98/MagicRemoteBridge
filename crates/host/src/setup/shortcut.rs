// SPDX-License-Identifier: Apache-2.0

//! The entry in the start menu.

use std::{panic, path::Path, thread};

use windows::{
    core::Interface,
    Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
};

use crate::{error::Context, paths, win::wide, Result, NAME};

/// Creates or replaces a shortcut to `exe`.
pub fn create(shortcut: &Path, exe: &Path) -> Result<()> {
    with_com(|| {
        // SAFETY: COM is initialized in this thread and the strings are valid for the calls.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&wide(exe))?;
            link.SetIconLocation(&wide(exe), 0)?;
            link.SetDescription(&wide(NAME))?;
            // Not the folder of the program: a window started from here would keep it from being removed.
            link.SetWorkingDirectory(&wide(paths::system_folder()))?;
            link.cast::<IPersistFile>()?.Save(&wide(shortcut), true)
        }
    })
    .context("creating the entry in the start menu")
}

/// Runs something that needs COM in a thread of its own, because the caller may have set up COM in another way.
/// `work` must not return any COM object.
pub fn with_com(
    work: impl FnOnce() -> windows::core::Result<()> + Send,
) -> windows::core::Result<()> {
    let run = || {
        // SAFETY: This thread is new, and what `work` created is gone when it returns.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
        let result = work();
        // SAFETY: Belongs to the successful call above.
        unsafe { CoUninitialize() };
        result
    };
    thread::scope(|scope| scope.spawn(run).join()).unwrap_or_else(|e| panic::resume_unwind(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::testing::TempFolder;

    #[test]
    fn creates_and_replaces() {
        let folder = TempFolder::new();
        let shortcut = folder.path().join("test.lnk");
        let exe = std::env::current_exe().unwrap();
        create(&shortcut, &exe).unwrap();
        let size = shortcut.metadata().unwrap().len();
        create(&shortcut, &exe).unwrap();
        assert_eq!(shortcut.metadata().unwrap().len(), size);
    }
}
