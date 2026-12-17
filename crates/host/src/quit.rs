// SPDX-License-Identifier: Apache-2.0

//! How the setup asks the tray and the settings window to close before their program file is replaced.

use std::thread;

use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SetEvent, EVENT_MODIFY_STATE};

use crate::{
    error::Context,
    win::{own, raw, security::SecurityDescriptor, sync::wait_any, wide},
    Result, NAME,
};

/// The setup runs as administrator, maybe of another account.
const RIGHTS: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)";

/// Calls `quit` in another thread when this process should end. Whoever does not call this, or does not end within a few
/// seconds after it, gets terminated.
pub fn on_request(quit: impl FnOnce() + Send + 'static) -> Result<()> {
    let descriptor = SecurityDescriptor::parse(RIGHTS)?;
    let name = wide(event_name(std::process::id()));
    // SAFETY: The name and the attributes are valid for the call.
    let event = unsafe { CreateEventW(Some(&descriptor.attributes()), true, false, &name) }
        .context("preparing to be closed by the setup")?;
    // SAFETY: The handle is new and nobody else has it.
    let event = unsafe { own(event) };
    thread::Builder::new()
        .name("quit".into())
        .spawn(move || {
            wait_any(&[&event], None);
            quit();
        })
        .context("starting a thread")?;
    Ok(())
}

/// Asks another process to end. Returns false if it does not listen.
pub(crate) fn request(process: u32) -> bool {
    // SAFETY: The name is valid for the call.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &wide(event_name(process))) })
    else {
        return false;
    };
    // SAFETY: The handle is new and nobody else has it.
    let event = unsafe { own(event) };
    // SAFETY: The handle is valid and opened for this.
    unsafe { SetEvent(raw(&event)) }.is_ok()
}

/// In the global namespace, because the tray may run in the session of another user.
fn event_name(process: u32) -> String {
    format!(r"Global\{NAME}.quit.{process}")
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;

    #[test]
    fn request_arrives() {
        let (sender, receiver) = mpsc::channel();
        on_request(move || sender.send(()).unwrap()).unwrap();
        assert!(receiver.try_recv().is_err());
        assert!(request(std::process::id()));
        receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!request(0));
    }
}
