// SPDX-License-Identifier: Apache-2.0

//! Gives input to Windows.

use std::{
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::HANDLE,
    System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, SetThreadDesktop,
        DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, HDESK, UOI_NAME,
    },
    UI::{
        Input::KeyboardAndMouse::{
            MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
            KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
            MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
            MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
            MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS,
            VIRTUAL_KEY,
        },
        WindowsAndMessaging::{XBUTTON1, XBUTTON2},
    },
};

use super::injector::{InputEvent, InputSink};
use crate::{config::MouseButton, log};

/// How often to look whether another desktop gets the input, while there is movement. Asking costs a few microseconds.
const CHECK_INTERVAL: Duration = Duration::from_millis(100);
/// Every right that is special to desktops. Windows does not say which ones it needs for giving input.
const DESKTOP_RIGHTS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0x1FF);

/// The input of this session. The thread that uses it must not have windows.
pub struct WindowsInput {
    desktop: Option<Desktop>,
    checked: Option<Instant>,
    failing: bool,
}

impl WindowsInput {
    pub fn new() -> Self {
        Self {
            desktop: None,
            checked: None,
            failing: false,
        }
    }

    /// Only what is on the visible desktop gets input, and the logon screen and the questions for administrator rights have
    /// a desktop of their own.
    fn follow_desktop(&mut self) {
        self.checked = Some(Instant::now());
        // Fails for a moment while Windows switches. The next event tries again.
        let Some(current) = Desktop::with_input() else {
            return;
        };
        if self
            .desktop
            .as_ref()
            .is_some_and(|d| d.name == current.name && d.thread == current.thread)
        {
            return;
        }
        // SAFETY: The handle is valid and stays open for as long as the thread uses the desktop.
        if unsafe { SetThreadDesktop(current.handle) }.is_ok() {
            self.desktop = Some(current);
        }
    }

    fn send_now(inputs: &[INPUT]) -> bool {
        // SAFETY: The structures are initialized and their size is correct.
        let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
        sent as usize == inputs.len()
    }
}

impl InputSink for WindowsInput {
    fn send(&mut self, events: &[InputEvent]) {
        let inputs: Vec<INPUT> = events.iter().flat_map(|e| inputs(*e)).collect();
        let only_movement = events.iter().all(|e| matches!(e, InputEvent::Move { .. }));
        let recent = self.checked.is_some_and(|t| t.elapsed() < CHECK_INTERVAL);
        if !(only_movement && recent) {
            self.follow_desktop();
        }
        let mut sent = Self::send_now(&inputs);
        if !sent {
            self.follow_desktop();
            sent = Self::send_now(&inputs);
        }
        // Once, not a thousand times per second.
        if sent == self.failing {
            self.failing = !sent;
            match sent {
                true => log::info!("Windows takes input again"),
                false => log::warning!(
                    "Windows does not take input: {}",
                    std::io::Error::last_os_error()
                ),
            }
        }
    }
}

struct Desktop {
    handle: HDESK,
    name: Vec<u16>,
    /// Every thread has to choose its desktop for itself.
    thread: ThreadId,
}

// SAFETY: The handle belongs to the whole process.
unsafe impl Send for Desktop {}

impl Desktop {
    /// The one that gets the input now.
    fn with_input() -> Option<Self> {
        // SAFETY: Has no requirements.
        let handle =
            unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_RIGHTS) }.ok()?;
        let mut desktop = Self {
            handle,
            name: vec![0; 256],
            thread: thread::current().id(),
        };
        let size = (desktop.name.len() * 2) as u32;
        let name = desktop.name.as_mut_ptr().cast();
        // SAFETY: The handle is valid and the buffer has the given size in bytes.
        unsafe { GetUserObjectInformationW(HANDLE(handle.0), UOI_NAME, Some(name), size, None) }
            .ok()?;
        Some(desktop)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: The handle is valid. If the thread still used the desktop this would fail and change nothing.
        let _ = unsafe { CloseDesktop(self.handle) };
    }
}

fn inputs(event: InputEvent) -> Vec<INPUT> {
    match event {
        InputEvent::Move { dx, dy } => vec![mouse(dx, dy, 0, MOUSEEVENTF_MOVE)],
        InputEvent::Wheel { delta } => vec![mouse(0, 0, delta.cast_unsigned(), MOUSEEVENTF_WHEEL)],
        InputEvent::Button { button, pressed } => {
            let (down, up, data) = match button {
                MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
                MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
            };
            vec![mouse(0, 0, data.into(), if pressed { down } else { up })]
        }
        InputEvent::Key { code, pressed } => {
            // SAFETY: Has no requirements.
            let scan_code = unsafe { MapVirtualKeyW(code.into(), MAPVK_VK_TO_VSC) } as u16;
            let extended = if is_extended(code) {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            };
            vec![key(code, scan_code, extended | up_flag(pressed))]
        }
        InputEvent::Text { ch } => {
            let units = ch.encode_utf16(&mut [0; 2]).to_vec();
            let half = |pressed| {
                units
                    .iter()
                    .map(move |&unit| key(0, unit, KEYEVENTF_UNICODE | up_flag(pressed)))
            };
            half(true).chain(half(false)).collect()
        }
    }
}

fn up_flag(pressed: bool) -> KEYBD_EVENT_FLAGS {
    if pressed {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_KEYUP
    }
}

fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    let mi = MOUSEINPUT {
        dx,
        dy,
        mouseData: data,
        dwFlags: flags,
        ..Default::default()
    };
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi },
    }
}

fn key(code: u16, scan_code: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let ki = KEYBDINPUT {
        wVk: VIRTUAL_KEY(code),
        wScan: scan_code,
        dwFlags: flags,
        ..Default::default()
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    }
}

/// Keys that have the same scan code as another one and are told apart by this flag. Without it the arrows, for example, are
/// the ones of the number pad.
fn is_extended(code: u16) -> bool {
    matches!(code,
        0x21..=0x28          // Page Up, Page Down, End, Home, arrows
        | 0x2C..=0x2E        // Print Screen, Insert, Delete
        | 0x5B..=0x5D        // Windows keys, menu key
        | 0x6F | 0x90        // divide, Num Lock
        | 0xA3 | 0xA5        // right Ctrl, right Alt
        | 0xA6..=0xB7        // browser, volume, media and launch keys
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyboard(event: InputEvent) -> Vec<KEYBDINPUT> {
        // SAFETY: Only called for keyboard events.
        inputs(event)
            .iter()
            .map(|i| unsafe { i.Anonymous.ki })
            .collect()
    }

    #[test]
    fn keys() {
        let left = keyboard(InputEvent::Key {
            code: 0x25,
            pressed: false,
        });
        assert_eq!((left[0].wVk.0, left[0].wScan), (0x25, 0x4B));
        assert_eq!(left[0].dwFlags, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
        let a = keyboard(InputEvent::Key {
            code: 0x41,
            pressed: true,
        });
        assert_eq!(a[0].dwFlags, KEYBD_EVENT_FLAGS(0));
    }

    #[test]
    fn text_outside_the_basic_plane() {
        let events = keyboard(InputEvent::Text { ch: '😀' });
        assert_eq!(
            events.iter().map(|k| k.wScan).collect::<Vec<_>>(),
            [0xD83D, 0xDE00, 0xD83D, 0xDE00]
        );
        assert!(events[..2].iter().all(|k| k.dwFlags == KEYEVENTF_UNICODE));
        assert!(events[2..]
            .iter()
            .all(|k| k.dwFlags == KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }

    #[test]
    fn wheel_towards_the_user() {
        let input = inputs(InputEvent::Wheel { delta: -120 })[0];
        // SAFETY: It is a mouse event.
        assert_eq!(unsafe { input.Anonymous.mi }.mouseData.cast_signed(), -120);
    }
}
