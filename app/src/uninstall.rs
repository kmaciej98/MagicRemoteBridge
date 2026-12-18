// SPDX-License-Identifier: Apache-2.0

use mrb_host::setup::{self, SetupError};

use std::{fs, thread, time::Duration};

use crate::{dialogs, shell, texts::texts};

/// Asks, removes the program and says how it went. `quiet` does only the second, and keeps the settings.
pub fn run(quiet: bool) -> i32 {
    if quiet {
        let result = setup::uninstall(false, &mut |_| {});
        remove_own_data();
        return exit_code(&result);
    }
    let t = texts();
    let Some(remove_settings) = dialogs::ask(
        t.uninstall_title,
        t.uninstall_text,
        t.uninstall_confirm,
        Some(t.uninstall_remove_settings),
    ) else {
        return 0;
    };
    let result = dialogs::while_busy(t.uninstall_running, || {
        let result = setup::uninstall(remove_settings, &mut |_| {});
        remove_own_data();
        result
    });
    match &result {
        Ok(()) => dialogs::inform(t.uninstall_done),
        Err(error) => dialogs::fail(t.uninstall_failed, &error.to_string()),
    }
    exit_code(&result)
}

/// Installs with Windows' own progress window, when the setup window cannot be shown. Then the settings open.
pub fn install_without_window() -> i32 {
    let t = texts();
    let result = dialogs::while_busy(t.install_running, || setup::install(&mut |_| {}));
    match (&result, setup::installed()) {
        (Ok(()), Some(installed)) => {
            if let Err(error) = shell::start(&installed.path, &["--settings"]) {
                dialogs::fail(t.error_title, &error.to_string());
            }
        }
        (Ok(()), None) => {}
        (Err(error), _) => dialogs::fail(t.install_failed, &error.to_string()),
    }
    exit_code(&result)
}

/// The files of the windows, see `window::profile`. Only those of this account: others cannot be reached from here.
fn remove_own_data() {
    let Ok(folder) = shell::data_folder() else {
        return;
    };
    // The settings window that started the uninstallation may still be closing.
    for _ in 0..30 {
        if fs::remove_dir_all(&folder).is_ok() || !folder.exists() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

pub fn exit_code(result: &Result<(), SetupError>) -> i32 {
    i32::from(result.is_err())
}
