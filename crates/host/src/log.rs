// SPDX-License-Identifier: Apache-2.0

//! The log files of the service, the agent and the setup. Errors also go to the Windows event log.
//!
//! Never log keys, passwords, commands or anything that was typed.

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use windows::{
    core::PCWSTR,
    Win32::System::{
        EventLog::{
            DeregisterEventSource, RegisterEventSourceW, ReportEventW, EVENTLOG_ERROR_TYPE,
        },
        SystemInformation::GetLocalTime,
    },
};

use crate::{error::Context, paths, win, Result, NAME};

const MAX_SIZE: u64 = 1024 * 1024;
/// The message file of the event log source knows the numbers 1 to 1000.
const EVENT_ID: u32 = 1;

static LOG: Mutex<Option<Log>> = Mutex::new(None);

macro_rules! info { ($($text:tt)*) => { $crate::log::write($crate::log::Level::Info, format_args!($($text)*)) }; }
macro_rules! warning { ($($text:tt)*) => { $crate::log::write($crate::log::Level::Warning, format_args!($($text)*)) }; }
macro_rules! error { ($($text:tt)*) => { $crate::log::write($crate::log::Level::Error, format_args!($($text)*)) }; }
pub(crate) use {error, info, warning};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

enum Log {
    File(LogFile),
    Console,
}

/// Starts logging to `<name>.log` in the folder of the installed program. Needs administrator rights.
pub fn to_file(name: &str) -> Result<()> {
    let folder = paths::log_folder()?;
    fs::create_dir_all(&folder).context("creating the log folder")?;
    set(Log::File(LogFile::open(
        folder.join(format!("{name}.log")),
        Some(win::security::PRIVATE_FILE),
    )?));
    Ok(())
}

pub fn to_console() {
    set(Log::Console);
}

fn set(log: Log) {
    *LOG.lock().unwrap_or_else(PoisonError::into_inner) = Some(log);
}

/// Use the macros. Without a log, which is the case in tests and in the settings window, this does nothing.
pub fn write(level: Level, text: fmt::Arguments) {
    match &mut *LOG.lock().unwrap_or_else(PoisonError::into_inner) {
        Some(Log::File(file)) => {
            file.write(level, text);
            if level == Level::Error {
                report_event(&text.to_string());
            }
        }
        Some(Log::Console) => eprintln!("{}", line(level, text)),
        None => {}
    }
}

/// From now on a panic is logged before the process ends.
pub fn log_panics() {
    std::panic::set_hook(Box::new(|panic| {
        let place = panic
            .location()
            .map(ToString::to_string)
            .unwrap_or_default();
        error!(
            "Internal error in {place}: {}",
            panic.payload_as_str().unwrap_or("unknown")
        );
    }));
}

fn line(level: Level, text: fmt::Arguments) -> String {
    // SAFETY: Has no requirements.
    let t = unsafe { GetLocalTime() };
    let level = match level {
        Level::Info => "info ",
        Level::Warning => "warn ",
        Level::Error => "ERROR",
    };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {level} {text}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

fn report_event(text: &str) {
    let (source, text) = (win::wide(NAME), win::wide(text));
    // SAFETY: The name is valid for the call.
    let Ok(log) = (unsafe { RegisterEventSourceW(None, &source) }) else {
        return;
    };
    // SAFETY: The handle and the text are valid for the calls. An event that cannot be written is in the file anyway.
    unsafe {
        let _ = ReportEventW(
            log,
            EVENTLOG_ERROR_TYPE,
            0,
            EVENT_ID,
            None,
            0,
            Some(&[PCWSTR(text.as_ptr())]),
            None,
        );
        let _ = DeregisterEventSource(log);
    }
}

/// Starts again when it gets too long, and keeps the previous file.
struct LogFile {
    path: PathBuf,
    rights: Option<&'static str>,
    file: File,
    size: u64,
}

impl LogFile {
    fn open(path: PathBuf, rights: Option<&'static str>) -> Result<Self> {
        let file = open(&path, rights)?;
        let size = file.metadata().map_or(0, |m| m.len());
        Ok(Self {
            path,
            rights,
            file,
            size,
        })
    }

    /// A log that cannot be written is no reason to stop working, so errors are ignored here.
    fn write(&mut self, level: Level, text: fmt::Arguments) {
        if self.size > MAX_SIZE {
            let _ = fs::rename(&self.path, self.path.with_extension("old.log"));
            if let Ok(file) = open(&self.path, self.rights) {
                self.file = file;
            }
            self.size = 0;
        }
        // Line breaks could be used to fake entries.
        let line = line(level, text).replace(['\r', '\n'], " ") + "\r\n";
        let _ = self.file.write_all(line.as_bytes());
        self.size += line.len() as u64;
    }
}

fn open(path: &Path, rights: Option<&str>) -> Result<File> {
    if let (Some(rights), false) = (rights, path.exists()) {
        win::security::create_file(path, rights)?;
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .context(format_args!("opening {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::testing::TempFolder;

    #[test]
    fn starts_again_when_too_long() {
        let folder = TempFolder::new();
        let path = folder.path().join("test.log");
        let mut log = LogFile::open(path.clone(), None).unwrap();
        log.write(Level::Info, format_args!("first\r\nfake entry"));
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
        let long = "x".repeat(100_000);
        for _ in 0..25 {
            log.write(Level::Warning, format_args!("{long}"));
        }
        log.write(Level::Error, format_args!("last"));
        assert!(fs::read_to_string(&path)
            .unwrap()
            .ends_with("ERROR last\r\n"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
        for file in fs::read_dir(folder.path()).unwrap() {
            assert!(file.unwrap().metadata().unwrap().len() < MAX_SIZE + 200_000);
        }
    }
}
