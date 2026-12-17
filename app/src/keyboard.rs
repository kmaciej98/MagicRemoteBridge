// SPDX-License-Identifier: Apache-2.0

//! Catches every key of the keyboard while the user chooses keys for a remote button. A web page does not see the
//! Windows key or Print Screen, and Windows would act on them.

use std::{
    sync::{Mutex, PoisonError},
    thread,
};

use serde::Serialize;
use tauri::{ipc::Channel, WebviewWindow};
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, PostThreadMessageW,
        SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT,
        LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER,
    },
};

/// Without an end from the page, the keyboard is given back after this time.
const LONGEST_MS: u32 = 30_000;

#[derive(Clone, Copy, Serialize)]
pub struct KeyEvent {
    /// Windows virtual key code. Left and right variants of a modifier are the same.
    key: u16,
    down: bool,
}

struct Recording {
    /// Of the thread with the hook, to end it.
    thread: u32,
    /// Keys are caught only while this window is in front.
    window: isize,
    events: Channel<KeyEvent>,
}

static RECORDING: Mutex<Option<Recording>> = Mutex::new(None);

fn recording() -> std::sync::MutexGuard<'static, Option<Recording>> {
    RECORDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends the keys to `events` until [`stop`] is called, the window loses the focus, or [`LONGEST_MS`] are over.
pub fn record(window: &WebviewWindow, events: Channel<KeyEvent>) -> tauri::Result<()> {
    stop();
    let window = window.hwnd()?.0 as isize;
    let (started, thread) = std::sync::mpsc::channel();
    thread::spawn(move || {
        // SAFETY: Has no requirements.
        let id = unsafe { GetCurrentThreadId() };
        *recording() = Some(Recording {
            thread: id,
            window,
            events,
        });
        // SAFETY: The procedure has the signature Windows expects, and a hook of this kind needs no module.
        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(catch_key), None, 0) };
        // The receiver waits for this.
        let _ = started.send(id);
        if let Ok(hook) = hook {
            // SAFETY: A timer of this thread, which ends the loop below.
            unsafe { SetTimer(None, 0, LONGEST_MS, None) };
            let mut message = MSG::default();
            // The hook is called from inside this loop. It ends with WM_QUIT from `stop`, or with the timer.
            // SAFETY: The message is valid for the calls.
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool()
                && message.message != WM_TIMER
            {
                // SAFETY: As above.
                unsafe { DispatchMessageW(&message) };
            }
            // SAFETY: The hook was set by this thread. If removing it fails, Windows removes it when the thread ends.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        let mut current = recording();
        if current.as_ref().is_some_and(|r| r.thread == id) {
            *current = None;
        }
    });
    // Only to know that the hook is set before the page waits for keys.
    let _ = thread.recv();
    Ok(())
}

pub fn stop() {
    if let Some(recording) = recording().take() {
        // SAFETY: Posting to a thread that has ended fails harmlessly.
        let _ = unsafe { PostThreadMessageW(recording.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Called by Windows for every key, before anybody else sees it. Must be quick.
unsafe extern "system" fn catch_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: For this kind of hook and HC_ACTION, `data` points to this structure.
        let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        let current = recording();
        // SAFETY: Has no requirements.
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        // Keys that programs send, such as those of the remote, pass.
        let typed = key.flags.0 & LLKHF_INJECTED.0 == 0;
        if let Some(recording) = current.as_ref().filter(|r| r.window == front && typed) {
            let down = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // A page that has gone away does not need the keys any more, they are still kept from Windows.
            let _ = recording.events.send(KeyEvent {
                key: generic(key.vkCode),
                down,
            });
            return LRESULT(1);
        }
    }
    // SAFETY: Passes the call on as Windows expects.
    unsafe { CallNextHookEx(None, code, message, data) }
}

/// The page knows one code for each modifier.
fn generic(key: u32) -> u16 {
    match key {
        0xA0 | 0xA1 => 0x10, // shift
        0xA2 | 0xA3 => 0x11, // control
        0xA4 | 0xA5 => 0x12, // alt
        0x5C => 0x5B,        // right Windows key
        other => other as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::generic;

    #[test]
    fn modifiers_lose_their_side() {
        assert_eq!(
            [0xA0, 0xA3, 0xA5, 0x5C, 0x5B, 0x2C].map(generic),
            [0x10, 0x11, 0x12, 0x5B, 0x5B, 0x2C]
        );
    }
}
