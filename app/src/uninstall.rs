// SPDX-License-Identifier: Apache-2.0

use mrb_host::setup::{self, SetupError};

use crate::{dialogs, texts::texts};

/// Asks, removes the program and says how it went. `quiet` does only the second, and keeps the settings.
pub fn run(quiet: bool) -> i32 {
    if quiet {
        return exit_code(&setup::uninstall(false, &mut |_| {}));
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
        setup::uninstall(remove_settings, &mut |_| {})
    });
    match &result {
        Ok(()) => dialogs::inform(t.uninstall_done),
        Err(error) => dialogs::fail(t.uninstall_failed, &error.to_string()),
    }
    exit_code(&result)
}

pub fn exit_code(result: &Result<(), SetupError>) -> i32 {
    i32::from(result.is_err())
}
