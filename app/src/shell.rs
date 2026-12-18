// SPDX-License-Identifier: Apache-2.0

//! Small things around the windows of the program: one instance of each, and opening pages and files.

use std::{
    hash::{BuildHasher, Hasher, RandomState},
    io,
    path::{Path, PathBuf},
    process::Command,
    thread,
};

use mrb_host::setup;
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
            HANDLE, HLOCAL, WAIT_OBJECT_0,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        System::{
            Com::CoTaskMemFree,
            SystemInformation::GetWindowsDirectoryW,
            Threading::{
                CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject,
                EVENT_MODIFY_STATE, INFINITE,
            },
        },
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, FindWindowW, IsIconic, SetForegroundWindow, ShowWindow,
            ASFW_ANY, SW_RESTORE,
        },
    },
};

/// Added to the arguments when the program starts itself again with administrator rights.
pub const ELEVATED: &str = "--elevated";

/// Starts this program again with administrator rights. Windows asks the user; false means that they said no.
pub fn relaunch_elevated(arguments: &[&str]) -> mrb_host::Result<bool> {
    let mut arguments = arguments.to_vec();
    arguments.push(ELEVATED);
    setup::relaunch_elevated(&arguments)
}

/// The folder of this program in the local application data of the account this process runs as.
pub fn data_folder() -> io::Result<PathBuf> {
    // SAFETY: The id is a constant of Windows.
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: On success the result is a null-terminated string that the caller frees.
    let folder = unsafe {
        let folder = PathBuf::from(String::from_utf16_lossy(path.as_wide()));
        CoTaskMemFree(Some(path.as_ptr().cast()));
        folder
    };
    Ok(folder.join("MagicRemoteBridge"))
}

pub fn leave_start_folder() {
    let system = windows_folder().join("System32");
    // Staying in the folder is no worse than before.
    let _ = std::env::set_current_dir(system);
}

/// Lets another process of this user, also one without administrator rights, bring a window of this one to the front.
/// `name` is per session. Returns false if somebody else made the event first: then it is not used.
pub fn listen_for_show(name: &str, show: impl Fn() + Send + 'static) -> bool {
    // SYSTEM and administrators everything, the interactive user may only signal.
    const RIGHTS: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x100002;;;IU)";
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let rights = HSTRING::from(RIGHTS);
    // SAFETY: The string and the pointer for the result are valid for the call.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &rights,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .is_err()
    {
        return false;
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let name = HSTRING::from(format!("Local\\MagicRemoteBridge.{name}"));
    // SAFETY: The name and the attributes are valid for the call.
    let event = unsafe { CreateEventW(Some(&attributes), false, false, &name) };
    // SAFETY: Has no requirements. Must come right after the call that set it.
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // SAFETY: Allocated by Windows for us, and the event has its copy.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    let Ok(event) = event else { return false };
    if existed {
        // SAFETY: Our handle, closed once.
        let _ = unsafe { CloseHandle(event) };
        return false;
    }
    let event = event.0 as isize;
    thread::spawn(move || loop {
        // SAFETY: The handle stays open for as long as the process lives.
        if unsafe { WaitForSingleObject(HANDLE(event as _), INFINITE) } != WAIT_OBJECT_0 {
            return;
        }
        show();
    });
    true
}

/// Asks the process that listens with [`listen_for_show`] to show its window. Returns false if there is none.
pub fn ask_to_show(name: &str) -> bool {
    let name = HSTRING::from(format!("Local\\MagicRemoteBridge.{name}"));
    // SAFETY: The name is valid for the call.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name) }) else {
        return false;
    };
    // SAFETY: The handle was opened for this. The window may come to the front, because the user clicked here.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let signalled = SetEvent(event).is_ok();
        let _ = CloseHandle(event);
        signalled
    }
}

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
