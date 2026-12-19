// SPDX-License-Identifier: Apache-2.0

//! The only executable of MagicRemoteBridge. The first argument decides what it is, see [`Command`].

#![windows_subsystem = "windows"]

mod commands;
mod dialogs;
mod failure;
mod keyboard;
mod shell;
mod texts;
mod tray;
mod uninstall;
mod view;
mod window;

use std::{env, fmt::Display, process::ExitCode};

use mrb_host::{
    agent, service, setup,
    status::{self, ServiceState},
    user_task, VERSION,
};

use crate::{
    shell::Instance,
    texts::texts,
    view::{Mode, Start},
};

#[derive(Debug, PartialEq)]
enum Command {
    /// Opened by the user: sets the program up, or shows the settings.
    Open,
    Tray,
    Settings,
    Install {
        quiet: bool,
    },
    Uninstall {
        quiet: bool,
    },
    /// Started by the service manager.
    Service,
    /// Started by the service in the user's session.
    Agent {
        pipe: String,
    },
    /// Started by the agent as the logged-on user.
    UserTask {
        task: String,
    },
}

impl Command {
    fn parse(arguments: &[String]) -> Option<Self> {
        let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
        Some(match arguments[..] {
            [] => Self::Open,
            ["--tray"] => Self::Tray,
            ["--settings"] => Self::Settings,
            ["--install"] => Self::Install { quiet: false },
            ["--install", "--quiet"] => Self::Install { quiet: true },
            ["--uninstall"] => Self::Uninstall { quiet: false },
            ["--uninstall", "--quiet"] => Self::Uninstall { quiet: true },
            ["--service"] => Self::Service,
            ["--agent", pipe] => Self::Agent { pipe: pipe.into() },
            ["--user-task", task] => Self::UserTask { task: task.into() },
            _ => return None,
        })
    }
}

fn main() -> ExitCode {
    mrb_host::harden_process();
    // The folder the program was started in may be a removable drive, or one that the uninstallation deletes.
    shell::leave_start_folder();
    let mut arguments: Vec<_> = env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let relaunched = arguments.last().is_some_and(|last| last == shell::ELEVATED);
    if relaunched {
        arguments.pop();
    }
    if relaunched && !setup::is_elevated() {
        // Windows started it without the rights, for example for a standard user with UAC turned off. Asking again
        // would only repeat that.
        let t = texts();
        dialogs::fail(t.not_elevated_title, t.not_elevated_text);
        return ExitCode::FAILURE;
    }
    let code = match Command::parse(&arguments) {
        // These three run without a user interface. What goes wrong is in their log.
        Some(Command::Service) => quietly(service::run()),
        Some(Command::Agent { pipe }) => quietly(agent::run(&pipe)),
        Some(Command::UserTask { task }) => quietly(user_task::run(&task)),

        Some(Command::Install { quiet: true }) => {
            uninstall::exit_code(&setup::install(&mut |_| {}))
        }
        Some(Command::Install { quiet: false }) => setup_window(setup::is_elevated()),
        Some(Command::Uninstall { quiet }) => {
            let arguments: &[&str] = if quiet {
                &["--uninstall", "--quiet"]
            } else {
                &["--uninstall"]
            };
            elevated(arguments, || uninstall::run(quiet))
        }
        Some(Command::Open) => open(),
        Some(Command::Tray) => loudly(tray::run()),
        Some(Command::Settings) => settings(),
        None => 2,
    };
    // Windows programs report success as 0 and everything else as they like.
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

fn quietly<E>(result: Result<(), E>) -> i32 {
    i32::from(result.is_err())
}

fn loudly(result: Result<(), impl Display>) -> i32 {
    if let Err(error) = &result {
        dialogs::fail(texts().error_title, &error.to_string());
    }
    quietly(result)
}

/// Runs `action` if there are administrator rights, otherwise starts the program again with them.
fn elevated(arguments: &[&str], action: impl FnOnce() -> i32) -> i32 {
    if setup::is_elevated() {
        return action();
    }
    // If the user refuses, there is nothing more to say.
    loudly(shell::relaunch_elevated(arguments).map(drop))
}

/// What a build without a version calls itself, see `build.ps1`.
const DEVELOPMENT_VERSION: &str = "0.0.0";

/// Whether the installed program is this one. All development builds have the same version, so a setup file of one
/// always offers to install itself.
fn is_current(installed: &setup::Installed) -> bool {
    installed.version == VERSION && (VERSION != DEVELOPMENT_VERSION || installed.is_this_program())
}

fn open() -> i32 {
    // Without the service the installation is broken, and the setup window repairs it.
    let service = status::read().service != ServiceState::NotInstalled;
    match setup::installed() {
        Some(installed) if is_current(&installed) && service => {
            // It does nothing if it already runs.
            let tray = shell::start(&installed.path, &["--tray"]);
            let settings = if installed.is_this_program() {
                return loudly(tray).max(settings());
            } else {
                // A setup file of the version that is already installed: the installed one takes over.
                shell::start(&installed.path, &["--settings"])
            };
            loudly(tray.and(settings))
        }
        _ => setup_window(false),
    }
}

/// An open settings window only comes to the front, without asking for rights again.
fn settings() -> i32 {
    if !setup::is_elevated() && shell::ask_to_show(window::SETTINGS_SHOW) {
        return 0;
    }
    elevated(&["--settings"], settings_window)
}

fn settings_window() -> i32 {
    single_window("settings", &window::SETTINGS, start(Mode::Settings, false))
}

/// `install_now` means that the user already agreed, in the window of the process that started this one.
fn setup_window(install_now: bool) -> i32 {
    // That process may still be closing, so it must not count as the same window.
    let name = if install_now { "install" } else { "setup" };
    single_window(name, &window::SETUP, start(Mode::Setup, install_now))
}

fn single_window(name: &str, window: &'static window::Window, start: Start) -> i32 {
    let install_now = start.install_now;
    match Instance::claim(name) {
        Some(_instance) => match window::run(window, start) {
            Ok(code) => code,
            // The user has agreed to install already, and that must not depend on WebView2.
            Err(_) if install_now => uninstall::install_without_window(),
            Err(unavailable) => {
                unavailable.tell();
                1
            }
        },
        None => {
            // If it cannot come to the front, its button in the taskbar flashes.
            shell::show_window(window.class);
            0
        }
    }
}

fn start(mode: Mode, install_now: bool) -> Start {
    Start {
        mode,
        language: texts().language,
        version: VERSION,
        installed: setup::installed().map(|i| i.version),
        install_now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<Command> {
        Command::parse(
            &line
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn command_lines() {
        assert_eq!(parse(""), Some(Command::Open));
        assert_eq!(parse("--tray"), Some(Command::Tray));
        assert_eq!(
            parse("--install --quiet"),
            Some(Command::Install { quiet: true })
        );
        assert_eq!(
            parse("--uninstall"),
            Some(Command::Uninstall { quiet: false })
        );
        assert_eq!(
            parse("--agent name"),
            Some(Command::Agent {
                pipe: "name".into()
            })
        );
        for wrong in ["--agent", "--service now", "--quiet", "--Tray", "file.txt"] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }
}
