// SPDX-License-Identifier: Apache-2.0

//! The real PC.

use std::{
    fs,
    io::{self, Seek, SeekFrom},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use windows::{
    core::PCWSTR,
    Win32::{
        Security::SE_DEBUG_NAME,
        Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT},
    },
};

use super::{
    firewall,
    plan::{Machine, Part, Previous, Registration},
    registry, shortcut,
};
use crate::{
    error::Context,
    log, paths, quit, service,
    status::ServiceState,
    win::{self, process, scm, scm::Service, security},
    Error, Result,
};

/// The service needs a moment to take the input back and to restore the cursor: at most about 15 s.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const QUIT_TIMEOUT: Duration = Duration::from_secs(4);
/// A service that ends right after it started would look fine for a moment.
const STABLE_AFTER: Duration = Duration::from_millis(1500);

/// Files that are only there during an update. The name between the dots is different every time.
const NEW: &str = "new";
const OLD: &str = "old";

pub struct ThisPc {
    /// The program that gets installed: this one.
    source: PathBuf,
    folder: PathBuf,
    exe: PathBuf,
    staged: Option<PathBuf>,
    aside: Option<PathBuf>,
}

impl ThisPc {
    pub fn new() -> Result<Self> {
        Ok(Self {
            source: std::env::current_exe().context("finding this program")?,
            folder: paths::install_folder()?,
            exe: paths::installed_exe()?,
            staged: None,
            aside: None,
        })
    }

    fn temporary_name(&self, kind: &str) -> PathBuf {
        self.exe
            .with_extension(format!("{}.{kind}", win::random_hex(4)))
    }

    fn delete_leftovers(&self) {
        for path in leftovers(&self.folder) {
            // Still in use if the update replaced the program that is running the setup.
            if fs::remove_file(&path).is_err() {
                delete_at_restart(&path);
            }
        }
    }
}

impl Machine for ThisPc {
    fn previous(&self) -> Option<Previous> {
        let version = super::installed()?.version;
        let service = Service::for_query().ok().flatten()?;
        Some(Previous {
            registration: Registration {
                version,
                start_with_windows: service.is_automatic().unwrap_or(true),
            },
            was_running: service
                .status()
                .is_ok_and(|s| s.state != ServiceState::Stopped),
        })
    }

    fn prepare(&mut self) -> Result<()> {
        security::prepare_data_folder()?;
        log::to_file("setup")?;
        log::info!(
            "Installing version {} from {}",
            crate::VERSION,
            self.source.display()
        );
        security::prepare_install_folder()?;
        self.delete_leftovers();
        let staged = self.temporary_name(NEW);
        self.staged = Some(staged.clone());
        copy_program(&staged)
    }

    fn stop(&mut self) -> Result<()> {
        // Other users' processes and the service can be terminated only with this privilege.
        if let Err(e) = security::enable_privilege(SE_DEBUG_NAME) {
            log::warning!("Without the privilege to end every process: {e}");
        }
        if let Some(service) = Service::for_everything()? {
            // Windows must not start it again while it is replaced.
            service.disable_restarts()?;
            let process = service.status()?.process;
            service.stop()?;
            if !service.wait_for(ServiceState::Stopped, STOP_TIMEOUT)? {
                log::warning!("The service does not stop and is terminated");
                terminate(process);
            }
        }
        close_all(&self.exe)
    }

    fn swap(&mut self) -> Result<()> {
        let staged = self
            .staged
            .as_ref()
            .ok_or_else(|| Error::Other("nothing to install".into()))?;
        if self.exe.exists() {
            let aside = self.temporary_name(OLD);
            // Works even for a program that is running, unlike replacing it.
            fs::rename(&self.exe, &aside).context("moving the old version aside")?;
            self.aside = Some(aside);
        }
        fs::rename(staged, &self.exe).context("putting the new version in place")?;
        self.staged = None;
        Ok(())
    }

    fn swap_back(&mut self) -> Result<()> {
        // While there is a staged file, the new version did not get to its place.
        if self.staged.is_none() && self.exe.exists() {
            let staged = self.temporary_name(NEW);
            fs::rename(&self.exe, &staged).context("moving the new version away")?;
            self.staged = Some(staged);
        }
        if let Some(aside) = &self.aside {
            fs::rename(aside, &self.exe).context("putting the old version back")?;
            self.aside = None;
        }
        Ok(())
    }

    fn register(&mut self, part: Part, registration: &Registration) -> Result<()> {
        match part {
            Part::Service => {
                Service::register(&self.exe, registration.start_with_windows).map(drop)
            }
            Part::Firewall => firewall::allow(&self.exe),
            Part::EventLog => registry::add_event_source(),
            Part::TrayAutostart => {
                registry::set_tray_starts(registration.start_with_windows, &self.exe)
            }
            Part::StartMenu => shortcut::create(&paths::start_menu_shortcut()?, &self.exe),
            Part::AppsList => registry::add_to_apps_list(&registration.version, &self.exe),
        }
    }

    fn unregister(&mut self, part: Part) -> Result<()> {
        match part {
            Part::Service => Service::for_everything()?.map_or(Ok(()), Service::delete),
            Part::Firewall => firewall::remove(),
            Part::EventLog => registry::remove_event_source(),
            Part::TrayAutostart => {
                registry::forget_switched_off()?;
                registry::set_tray_starts(false, &self.exe)
            }
            Part::StartMenu => remove_if_there(&paths::start_menu_shortcut()?),
            Part::AppsList => registry::remove_from_apps_list(),
        }
    }

    fn start_service(&mut self) -> Result<()> {
        let service = scm::required(Service::for_everything()?)?;
        service.start()?;
        let deadline = Instant::now() + START_TIMEOUT;
        let process = loop {
            let status = service.status()?;
            match status.state {
                ServiceState::Running => break status.process,
                ServiceState::Starting if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(100))
                }
                _ => return Err(Error::Other("the service does not start".into())),
            }
        };
        thread::sleep(STABLE_AFTER);
        let status = service.status()?;
        if status.state != ServiceState::Running || status.process != process {
            return Err(Error::Other(
                "the service ended right after it was started".into(),
            ));
        }
        Ok(())
    }

    fn start_tray(&mut self) -> Result<()> {
        service::start_tray()
    }

    fn clean_up(&mut self) {
        (self.staged, self.aside) = (None, None);
        self.delete_leftovers();
        // Only if there is nothing in it, which is the case after the first installation failed.
        let _ = fs::remove_dir(&self.folder);
    }

    fn remove_settings(&mut self) -> Result<()> {
        match fs::remove_dir_all(paths::data_folder()?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(e).context("removing the settings")
            }
            _ => Ok(()),
        }
    }

    fn remove_files(&mut self) -> Result<()> {
        remove_if_there(&paths::status_file()?)?;
        if fs::remove_file(&self.exe).is_err() && self.exe.exists() {
            remove_running_program(&self.exe)?;
        }
        self.delete_leftovers();
        match fs::remove_dir(&self.folder) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                // Empty, but some program has it as its current folder. Windows removes it at the next start only if it is
                // still empty, so a new installation in the meantime is safe.
                log::warning!("The program folder is removed when Windows starts again: {e}");
                delete_at_restart(&self.folder);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Copies only the content of this program. A copy by Windows would also take over the note that the file was downloaded.
fn copy_program(to: &Path) -> Result<()> {
    let what = || format!("copying the program to {}", to.display());
    let mut source = super::own_file()?;
    source.seek(SeekFrom::Start(0)).context(what())?;
    let mut target = security::create_file(to, security::PROGRAM_FILE)?;
    io::copy(&mut source, &mut target)
        .and_then(|_| target.sync_all())
        .context(what())
}

/// Ends everything that runs from the program file, except this process.
fn close_all(exe: &Path) -> Result<()> {
    let running = process::others_running(exe)?;
    // Also to those that cannot be opened. Only a process of ours listens.
    for found in &running {
        quit::request(found.id);
    }
    let deadline = Instant::now() + QUIT_TIMEOUT;
    for process in running.iter().filter_map(|found| found.process.as_ref()) {
        let left = deadline.saturating_duration_since(Instant::now());
        if process.wait(left).is_none() {
            log::warning!("Process {} does not end and is terminated", process.id());
            process.terminate();
            process.wait(Duration::from_secs(5));
        }
    }
    Ok(())
}

fn terminate(id: u32) {
    match process::open(id) {
        Some(process) => {
            process.terminate();
            process.wait(Duration::from_secs(5));
        }
        None if id != 0 => log::warning!("Process {id} cannot be ended"),
        None => {}
    }
}

/// A running program cannot be deleted, but it can be moved. So it leaves its folder at once, and is deleted from the
/// folder for temporary files when this process has ended, or at the latest when Windows restarts.
fn remove_running_program(exe: &Path) -> Result<()> {
    let name = format!("{}-removed-{}.exe", crate::NAME, win::random_hex(8));
    let mut moved = paths::windows_temp_folder().join(&name);
    if fs::rename(exe, &moved).is_err() {
        // Another drive.
        moved = exe.with_file_name(name).with_extension(OLD);
        fs::rename(exe, &moved).context("moving the program away")?;
    }
    delete_at_restart(&moved);
    let system = paths::system_folder();
    let (cmd, ping) = (system.join("cmd.exe"), system.join("ping.exe"));
    process::start_like_this(&cmd, &delete_when_possible(&cmd, &ping, &moved)).map(drop)
}

/// A command line that tries to delete a file every second for ten minutes. The path is ours and contains no characters
/// that are special for cmd.
fn delete_when_possible(cmd: &Path, ping: &Path, file: &Path) -> String {
    let (cmd, ping, file) = (cmd.display(), ping.display(), file.display());
    format!(
        "\"{cmd}\" /d /s /c \"for /l %i in (1,1,600) do \
         @(del /f /q \"{file}\" & if not exist \"{file}\" (exit) else (\"{ping}\" -n 2 127.0.0.1))\""
    )
}

/// Only for names that are never used again, or for folders, which Windows removes only if they are empty: a program
/// installed in the meantime must not be deleted.
fn delete_at_restart(path: &Path) {
    // SAFETY: The path is valid for the call, no target means deletion.
    if let Err(e) = unsafe {
        MoveFileExW(
            &win::wide(path),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    } {
        log::warning!("{} is left over: {e}", path.display());
    }
}

fn leftovers(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    entries
        .filter(|path| path.extension().is_some_and(|e| e == NEW || e == OLD))
        .collect()
}

fn remove_if_there(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(e).context(format_args!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::testing::TempFolder;

    fn pc(folder: &TempFolder) -> ThisPc {
        ThisPc {
            source: folder.path().join("setup.exe"),
            folder: folder.path().into(),
            exe: folder.path().join("MagicRemoteBridge.exe"),
            staged: None,
            aside: None,
        }
    }

    fn stage(pc: &mut ThisPc) {
        let staged = pc.temporary_name(NEW);
        fs::write(&staged, "new").unwrap();
        pc.staged = Some(staged);
    }

    fn files(folder: &TempFolder) -> Vec<String> {
        let entries = fs::read_dir(folder.path()).unwrap();
        entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn files_are_swapped_and_swapped_back() {
        let folder = TempFolder::new();
        let mut pc = pc(&folder);
        fs::write(&pc.exe, "old").unwrap();
        stage(&mut pc);
        pc.swap().unwrap();
        assert_eq!(fs::read_to_string(&pc.exe).unwrap(), "new");
        assert_eq!(files(&folder).len(), 2);
        pc.swap_back().unwrap();
        assert_eq!(fs::read_to_string(&pc.exe).unwrap(), "old");
        pc.delete_leftovers();
        assert_eq!(files(&folder), ["MagicRemoteBridge.exe"]);
    }

    #[test]
    fn half_done_swaps_are_undone() {
        let folder = TempFolder::new();
        let mut pc = pc(&folder);
        fs::write(&pc.exe, "old").unwrap();
        // The staged file has disappeared, for example because a virus scanner took it.
        pc.staged = Some(pc.temporary_name(NEW));
        assert!(pc.swap().is_err());
        assert!(!pc.exe.exists());
        pc.swap_back().unwrap();
        assert_eq!(fs::read_to_string(&pc.exe).unwrap(), "old");
    }

    #[test]
    fn first_installation_is_undone() {
        let folder = TempFolder::new();
        let mut pc = pc(&folder);
        stage(&mut pc);
        pc.swap().unwrap();
        pc.swap_back().unwrap();
        pc.delete_leftovers();
        assert!(files(&folder).is_empty());
    }

    #[test]
    fn a_running_program_is_deleted_later() {
        let folder = TempFolder::new();
        let system = paths::system_folder();
        // Named like a program in Program Files, to check the quotes.
        let file = folder.path().join("a program.exe");
        fs::copy(system.join("ping.exe"), &file).unwrap();
        let running =
            process::start_like_this(&file, &format!("\"{}\" -n 3 127.0.0.1", file.display()))
                .unwrap();
        let cmd = system.join("cmd.exe");
        let line = delete_when_possible(&cmd, &system.join("ping.exe"), &file);
        let helper = process::start_like_this(&cmd, &line).unwrap();
        assert!(file.exists() && running.wait(Duration::from_secs(20)).is_some());
        assert!(helper.wait(Duration::from_secs(20)).is_some());
        assert!(!file.exists());
    }
}
