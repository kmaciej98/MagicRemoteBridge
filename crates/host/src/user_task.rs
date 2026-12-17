// SPDX-License-Identifier: Apache-2.0

//! Things that only work as the logged-on user: because they need the settings in their profile, or because Windows wants to
//! know who asks.
//!
//! Nothing is remembered about the cursor or the mouse of the user. Both are read from their settings again, which is also
//! right after a crash, and if they changed something in the meantime.

use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPIF_SENDCHANGE, SPI_SETCURSORS, SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};
use windows_registry::CURRENT_USER;

use crate::{agent::cursor, error::Context, service::power::Request, Error, Result};

/// Cursor and pointer speed.
pub(crate) const RESTORE_POINTER: &str = "restore-pointer";
pub(crate) const RESTORE_SPEED: &str = "restore-speed";

/// Runs a task as the user of this process.
///
/// Tasks that shut the PC down or cancel that end the process, with the error code of Windows as the exit code. The service
/// needs it, and it does not fit into a [`std::process::ExitCode`].
pub fn run(task: &str) -> Result<()> {
    if let Some(request) = Request::from_task(task) {
        std::process::exit(request.make().cast_signed());
    }
    match task {
        RESTORE_POINTER => {
            // Both, also if one of them fails.
            let cursor = restore_cursor();
            restore_speed()?;
            cursor
        }
        RESTORE_SPEED => restore_speed(),
        _ => Err(Error::Other("unknown task".into())),
    }
}

/// Lets Windows load the cursors that the user has chosen, with their colour. Loading does not apply the size from the
/// accessibility settings (Windows 10 1903 and later), so that is set afterwards.
fn restore_cursor() -> Result<()> {
    // SAFETY: This action has no parameters.
    unsafe {
        SystemParametersInfoW(
            SPI_SETCURSORS,
            0,
            None,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .context("restoring the cursor")?;
    let size = CURRENT_USER
        .open(r"Control Panel\Cursors")
        .and_then(|key| key.get_u32("CursorBaseSize"))
        .ok();
    let Some(size) = accessibility_size(size) else {
        return Ok(());
    };
    // SAFETY: This action takes the size itself in place of a pointer.
    unsafe {
        SystemParametersInfoW(
            SPI_SETCURSORSIZE,
            0,
            Some(size as usize as *mut _),
            SPIF_SENDCHANGE,
        )
    }
    .context("restoring the size of the cursor")
}

/// Not documented, but what the settings of Windows use for the size of the pointer.
const SPI_SETCURSORSIZE: SYSTEM_PARAMETERS_INFO_ACTION = SYSTEM_PARAMETERS_INFO_ACTION(0x2029);

/// The size to set again, if it is not the normal one. Windows offers 32 to 256 pixels.
fn accessibility_size(size: Option<u32>) -> Option<u32> {
    size.filter(|&size| size != 32 && (32..=256).contains(&size))
}

fn restore_speed() -> Result<()> {
    let key = CURRENT_USER.open(r"Control Panel\Mouse");
    let mouse = MouseSettings::read(|name| key.as_ref().ok()?.get_string(name).ok());
    cursor::set_speed(mouse.speed, mouse.acceleration)
}

#[derive(Debug, PartialEq, Eq)]
struct MouseSettings {
    /// 1 to 20.
    speed: u32,
    acceleration: [i32; 3],
}

impl MouseSettings {
    /// Values that are missing or make no sense are replaced by the ones of a new user.
    fn read(value: impl Fn(&str) -> Option<String>) -> Self {
        let number = |name, default, range: std::ops::RangeInclusive<i32>| {
            let number = value(name).and_then(|text| text.trim().parse().ok());
            number.filter(|n| range.contains(n)).unwrap_or(default)
        };
        Self {
            speed: number("MouseSensitivity", 10, 1..=20).unsigned_abs(),
            acceleration: [
                number("MouseThreshold1", 6, 0..=i32::MAX),
                number("MouseThreshold2", 10, 0..=i32::MAX),
                number("MouseSpeed", 1, 0..=2),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_the_mouse() {
        let values = |name: &str| match name {
            "MouseSensitivity" => Some("14".to_owned()),
            "MouseSpeed" => Some("0".to_owned()),
            "MouseThreshold1" => Some("0".to_owned()),
            "MouseThreshold2" => Some("nonsense".to_owned()),
            _ => None,
        };
        assert_eq!(
            MouseSettings::read(values),
            MouseSettings {
                speed: 14,
                acceleration: [0, 10, 0]
            }
        );
        assert_eq!(
            MouseSettings::read(|_| None),
            MouseSettings {
                speed: 10,
                acceleration: [6, 10, 1]
            }
        );
        assert_eq!(MouseSettings::read(|_| Some("99".into())).speed, 10);
    }

    #[test]
    fn sizes_of_the_cursor() {
        assert_eq!(accessibility_size(Some(96)), Some(96));
        assert_eq!(accessibility_size(Some(32)), None);
        assert_eq!(accessibility_size(None), None);
        assert_eq!(accessibility_size(Some(5000)), None);
    }

    #[test]
    fn unknown_tasks_are_refused() {
        assert!(run("format-disk").is_err());
    }
}
