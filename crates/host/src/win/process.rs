// SPDX-License-Identifier: Apache-2.0

//! Starting programs in the session of the user, as SYSTEM or as that user.

use std::{
    ffi::{c_void, OsString},
    os::windows::{ffi::OsStringExt, io::OwnedHandle},
    path::{Path, PathBuf},
    time::Duration,
};

use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, ERROR_NO_TOKEN, HANDLE},
        Security::{
            DuplicateTokenEx, GetTokenInformation, SecurityIdentification, SetTokenInformation,
            TokenElevation, TokenPrimary, TokenSessionId, TOKEN_ACCESS_MASK, TOKEN_ADJUST_DEFAULT,
            TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION,
            TOKEN_QUERY,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            RemoteDesktop::{
                ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSQueryUserToken,
            },
            Threading::{
                CreateProcessAsUserW, CreateProcessW, GetCurrentProcess, GetExitCodeProcess,
                OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, TerminateProcess,
                CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                PROCESS_TERMINATE, STARTUPINFOW,
            },
        },
        UI::Shell::GetUserProfileDirectoryW,
    },
};

use super::{own, raw, security::as_void, sync::wait_any, wide};
use crate::{error::Context, paths, Result};

/// A running or finished program.
pub struct Process {
    handle: OwnedHandle,
    id: u32,
}

impl Process {
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Signalled when the program has ended.
    pub fn handle(&self) -> &OwnedHandle {
        &self.handle
    }

    /// Returns the exit code, or `None` if the program still runs after that time.
    pub fn wait(&self, timeout: Duration) -> Option<u32> {
        wait_any(&[&self.handle], Some(timeout))?;
        let mut code = 0;
        // SAFETY: The handle is valid, `code` is for the result. Fails only for wrong handles.
        let _ = unsafe { GetExitCodeProcess(raw(&self.handle), &mut code) };
        Some(code)
    }

    pub fn terminate(&self) {
        // SAFETY: The handle is valid. Fails if the process has already ended, which is what is wanted.
        let _ = unsafe { TerminateProcess(raw(&self.handle), 1) };
    }
}

/// The session whose desktop is on the screens of this PC. There is none for a moment while it changes.
pub fn active_session() -> Option<u32> {
    // SAFETY: Has no requirements.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    (session != u32::MAX).then_some(session)
}

pub fn session_of(process: u32) -> Result<u32> {
    let mut session = 0;
    // SAFETY: The pointer is for the result.
    unsafe { ProcessIdToSessionId(process, &mut session) }
        .context("finding the session of a process")?;
    Ok(session)
}

/// Starts a program as SYSTEM on the desktop of a session. It inherits the environment of this process, which must be a
/// SYSTEM process too: the environment of the user could make it load something of theirs.
pub fn start_as_system(session: u32, exe: &Path, command: &str) -> Result<Process> {
    let rights = TOKEN_DUPLICATE
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_QUERY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    let own_token = process_token(TOKEN_DUPLICATE)?;
    let mut token = HANDLE::default();
    // SAFETY: The token is valid and opened for duplication, `token` is for the result.
    unsafe {
        DuplicateTokenEx(
            raw(&own_token),
            rights,
            None,
            SecurityIdentification,
            TokenPrimary,
            &mut token,
        )
    }
    .context("copying the token")?;
    // SAFETY: The handle is new and nobody else has it.
    let token = unsafe { own(token) };
    // SAFETY: This kind of information is a u32.
    unsafe {
        SetTokenInformation(
            raw(&token),
            TokenSessionId,
            as_void(&session),
            size_of::<u32>() as u32,
        )
    }
    .context("moving the token to the session")?;
    start(Some(&token), exe, command, None, &paths::system_folder())
}

/// Starts a program as the user who is logged on in a session, with their environment and their ordinary rights.
/// Returns `None` if nobody is logged on.
pub fn start_as_user(session: u32, exe: &Path, command: &str) -> Result<Option<Process>> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is for the result.
    match unsafe { WTSQueryUserToken(session, &mut token) } {
        Ok(()) => {}
        Err(e) if e.code() == ERROR_NO_TOKEN.to_hresult() => return Ok(None),
        Err(e) => return Err(e).context("getting the token of the user"),
    }
    // SAFETY: The handle is new and nobody else has it.
    let token = unsafe { own(token) };
    let environment = Environment::of(&token)?;
    let folder = profile_folder(&token).unwrap_or_else(|_| paths::system_folder());
    start(Some(&token), exe, command, Some(&environment), &folder).map(Some)
}

/// Starts a program exactly like this process, without a window.
pub fn start_like_this(exe: &Path, command: &str) -> Result<Process> {
    start(None, exe, command, None, &paths::system_folder())
}

fn start(
    token: Option<&OwnedHandle>,
    exe: &Path,
    command: &str,
    environment: Option<&Environment>,
    folder: &Path,
) -> Result<Process> {
    let (exe_name, folder) = (wide(exe), wide(folder));
    // Windows may write into the command line, so it needs its own memory.
    let mut command: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let command = Some(PWSTR(command.as_mut_ptr()));
    // A console program would show a window.
    let flags = CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
    let environment = environment.map(|e| e.0.cast_const());
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: All strings are null-terminated and live until after the call, and no handles are inherited.
    let result = unsafe {
        match token {
            Some(token) => CreateProcessAsUserW(
                Some(raw(token)),
                &exe_name,
                command,
                None,
                None,
                false,
                flags,
                environment,
                &folder,
                &startup,
                &mut process,
            ),
            None => CreateProcessW(
                &exe_name,
                command,
                None,
                None,
                false,
                flags,
                environment,
                &folder,
                &startup,
                &mut process,
            ),
        }
    };
    result.context(format_args!("starting {}", exe.display()))?;
    // SAFETY: Both handles are new and nobody else has them.
    let (handle, _thread) = unsafe { (own(process.hProcess), own(process.hThread)) };
    Ok(Process {
        handle,
        id: process.dwProcessId,
    })
}

/// The environment variables of a user.
struct Environment(*mut c_void);

impl Environment {
    fn of(token: &OwnedHandle) -> Result<Self> {
        let mut block = std::ptr::null_mut();
        // SAFETY: The token is valid, `block` is for the result.
        unsafe { CreateEnvironmentBlock(&mut block, Some(raw(token)), false) }
            .context("reading the environment")?;
        Ok(Self(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: Comes from CreateEnvironmentBlock and is not used any more.
        let _ = unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

fn profile_folder(token: &OwnedHandle) -> Result<PathBuf> {
    let mut buffer = [0_u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: The buffer has `length` characters.
    unsafe { GetUserProfileDirectoryW(raw(token), Some(PWSTR(buffer.as_mut_ptr())), &mut length) }
        .context("finding the folder of the user")?;
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Ok(OsString::from_wide(&buffer[..length]).into())
}

fn process_token(rights: TOKEN_ACCESS_MASK) -> Result<OwnedHandle> {
    let mut token = HANDLE::default();
    // SAFETY: The process handle is always valid, `token` is for the result.
    unsafe { OpenProcessToken(GetCurrentProcess(), rights, &mut token) }
        .context("opening the process token")?;
    // SAFETY: The handle is new and nobody else has it.
    Ok(unsafe { own(token) })
}

/// Whether this process has the full rights of an administrator.
pub fn is_elevated() -> bool {
    let Ok(token) = process_token(TOKEN_QUERY) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    let result = std::ptr::from_mut(&mut elevation).cast();
    // SAFETY: This kind of information is a TOKEN_ELEVATION, which is what `result` points to.
    unsafe { GetTokenInformation(raw(&token), TokenElevation, Some(result), size, &mut 0) }.is_ok()
        && elevation.TokenIsElevated != 0
}

/// Another running process of a program file.
pub struct Found {
    pub id: u32,
    /// `None` if it cannot be opened. Then it is not certain that it runs from the same file, only that it has its name.
    pub process: Option<Process>,
}

/// The other running processes of a program file, in all sessions.
pub fn others_running(exe: &Path) -> Result<Vec<Found>> {
    // SAFETY: Has no requirements.
    let snapshot =
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.context("listing processes")?;
    // SAFETY: The handle is new and nobody else has it.
    let snapshot = unsafe { own(snapshot) };
    let name = exe.file_name().unwrap_or_default().to_ascii_lowercase();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: The handle is valid and `entry` has its size set.
    let mut more = unsafe { Process32FirstW(raw(&snapshot), &mut entry) };
    while more.is_ok() {
        let length = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let candidate = OsString::from_wide(&entry.szExeFile[..length]).to_ascii_lowercase();
        if candidate == name && entry.th32ProcessID != std::process::id() {
            let id = entry.th32ProcessID;
            match open(id) {
                Some(process)
                    if !image(raw(&process.handle)).is_some_and(|i| same_path(&i, exe)) => {}
                process => found.push(Found { id, process }),
            }
        }
        // SAFETY: As above.
        more = unsafe { Process32NextW(raw(&snapshot), &mut entry) };
    }
    match more {
        Err(e) if e.code() != ERROR_NO_MORE_FILES.to_hresult() => {
            Err(e).context("listing processes")
        }
        _ => Ok(found),
    }
}

/// For waiting and terminating.
pub fn open(id: u32) -> Option<Process> {
    let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    // SAFETY: Has no requirements.
    let handle = unsafe { OpenProcess(rights, false, id) }.ok()?;
    // SAFETY: The handle is new and nobody else has it.
    Some(Process {
        handle: unsafe { own(handle) },
        id,
    })
}

/// The program file of a process. Any handle is safe here: Windows checks it.
fn image(process: HANDLE) -> Option<PathBuf> {
    let mut buffer = vec![0_u16; 32_768];
    let mut length = buffer.len() as u32;
    let text = PWSTR(buffer.as_mut_ptr());
    // SAFETY: The buffer has `length` characters.
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, text, &mut length) }.ok()?;
    Some(OsString::from_wide(&buffer[..length as usize]).into())
}

/// The program file of this process, as Windows knows it now.
pub fn own_image() -> Option<PathBuf> {
    // SAFETY: Has no requirements and always returns a valid handle.
    image(unsafe { GetCurrentProcess() })
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_and_waits() {
        let exe = paths::system_folder().join("cmd.exe");
        let process =
            start_like_this(&exe, &format!("\"{}\" /d /c exit 7", exe.display())).unwrap();
        assert_eq!(process.wait(Duration::from_secs(20)), Some(7));
        assert_ne!(process.id(), 0);
    }

    #[test]
    fn finds_processes_by_path() {
        let exe = std::env::current_exe().unwrap();
        let others = others_running(&exe).unwrap();
        assert!(others.iter().all(|p| p.id != std::process::id()));
        let this = open(std::process::id()).unwrap();
        assert!(same_path(&image(raw(this.handle())).unwrap(), &exe));
        assert!(same_path(&own_image().unwrap(), &exe));
    }

    #[test]
    fn missing_programs_are_errors() {
        assert!(start_like_this(Path::new(r"C:\does\not\exist.exe"), "x").is_err());
    }
}
