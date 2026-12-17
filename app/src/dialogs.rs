// SPDX-License-Identifier: Apache-2.0

//! Windows' own message boxes, for what has to work without the web page.

use std::{cell::Cell, sync::mpsc, thread};

use mrb_host::NAME;
use windows::{
    core::{BOOL, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM},
        UI::{
            Controls::{
                TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS,
                TDCBF_CLOSE_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER,
                TDF_SHOW_MARQUEE_PROGRESS_BAR, TDF_SIZE_TO_CONTENT, TDM_CLICK_BUTTON,
                TDM_ENABLE_BUTTON, TDM_SET_PROGRESS_BAR_MARQUEE, TDN_BUTTON_CLICKED,
                TDN_DIALOG_CONSTRUCTED, TDN_TIMER, TD_ERROR_ICON, TD_INFORMATION_ICON,
            },
            WindowsAndMessaging::{PostMessageW, SendMessageW, IDCANCEL, IDCLOSE, IDOK},
        },
    },
};

use crate::texts::texts;

/// Asks for a decision. Returns `None` if the user cancelled, otherwise whether the optional checkbox was ticked.
pub fn ask(title: &str, text: &str, confirm: &str, checkbox: Option<&str>) -> Option<bool> {
    let (title, text, confirm, cancel) =
        (wide(title), wide(text), wide(confirm), wide(texts().cancel));
    let checkbox = checkbox.map(wide);
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: IDOK.0,
            pszButtonText: pointer(&confirm),
        },
        TASKDIALOG_BUTTON {
            nButtonID: IDCANCEL.0,
            pszButtonText: pointer(&cancel),
        },
    ];
    let config = TASKDIALOGCONFIG {
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDCANCEL.0,
        pszVerificationText: checkbox.as_ref().map_or(PCWSTR::null(), pointer),
        ..config(&title, &text)
    };
    let (mut button, mut checked) = (0, BOOL::default());
    // SAFETY: Everything that `config` points to lives until the end of the function.
    let result =
        unsafe { TaskDialogIndirect(&config, Some(&mut button), None, Some(&mut checked)) };
    (result.is_ok() && button == IDOK.0).then(|| checked.as_bool())
}

pub fn inform(title: &str) {
    message(title, "", false);
}

pub fn fail(title: &str, text: &str) {
    message(title, text, true);
}

fn message(title: &str, text: &str, error: bool) {
    let (title, text) = (wide(title), wide(text));
    let mut config = TASKDIALOGCONFIG {
        dwFlags: TDF_SIZE_TO_CONTENT | TDF_ALLOW_DIALOG_CANCELLATION,
        dwCommonButtons: TDCBF_CLOSE_BUTTON,
        ..config(&title, &text)
    };
    config.Anonymous1.pszMainIcon = if error {
        TD_ERROR_ICON
    } else {
        TD_INFORMATION_ICON
    };
    // SAFETY: Everything that `config` points to lives until the end of the function. There is nobody to tell about a
    // message box that cannot be shown.
    let _ = unsafe { TaskDialogIndirect(&config, None, None, None) };
}

/// Shows that something is going on until `work` has finished. The user cannot interrupt it.
pub fn while_busy<T: Send>(title: &str, work: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        let (done, finished) = mpsc::channel();
        let worker = scope.spawn(move || {
            let result = work();
            // The receiver is gone if the window could not be shown.
            let _ = done.send(());
            result
        });

        let busy = Busy {
            finished,
            may_close: Cell::new(false),
        };
        let (title, text) = (wide(title), HSTRING::new());
        let config = TASKDIALOGCONFIG {
            dwFlags: TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER | TDF_SIZE_TO_CONTENT,
            // Without a button Windows adds its own. This one does nothing until the work is done.
            dwCommonButtons: TDCBF_CLOSE_BUTTON,
            pfCallback: Some(busy_callback),
            lpCallbackData: &raw const busy as isize,
            ..config(&title, &text)
        };
        // SAFETY: Everything that `config` points to lives until the end of the scope, and the callback gets the type it
        // expects. If the window cannot be shown, the work is still waited for below.
        let _ = unsafe { TaskDialogIndirect(&config, None, None, None) };
        match worker.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

struct Busy {
    finished: mpsc::Receiver<()>,
    may_close: Cell<bool>,
}

/// Called by Windows for what happens in the window of [`while_busy`].
///
/// # Safety
/// `data` is a pointer to a [`Busy`] that lives as long as the window.
unsafe extern "system" fn busy_callback(
    window: HWND,
    notification: u32,
    _: WPARAM,
    _: LPARAM,
    data: isize,
) -> HRESULT {
    // SAFETY: Promised by the caller.
    let busy = unsafe { &*(data as *const Busy) };
    match TASKDIALOG_NOTIFICATIONS(notification as i32) {
        TDN_DIALOG_CONSTRUCTED => {
            // SAFETY: `window` is the task dialog. The first message starts the animation.
            unsafe {
                SendMessageW(
                    window,
                    TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32,
                    Some(WPARAM(1)),
                    Some(LPARAM(0)),
                );
                SendMessageW(
                    window,
                    TDM_ENABLE_BUTTON.0 as u32,
                    Some(CLOSE),
                    Some(LPARAM(0)),
                );
            }
            S_OK
        }
        TDN_TIMER => {
            // An error means that the worker panicked, which also is an end.
            if !matches!(busy.finished.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                busy.may_close.set(true);
                // SAFETY: `window` is the task dialog. If posting fails, the user can press the button.
                unsafe {
                    SendMessageW(
                        window,
                        TDM_ENABLE_BUTTON.0 as u32,
                        Some(CLOSE),
                        Some(LPARAM(1)),
                    );
                    let _ = PostMessageW(Some(window), TDM_CLICK_BUTTON.0 as u32, CLOSE, LPARAM(0));
                }
            }
            S_OK
        }
        TDN_BUTTON_CLICKED if !busy.may_close.get() => S_FALSE,
        _ => S_OK,
    }
}

/// The button that `TDCBF_CLOSE_BUTTON` creates.
const CLOSE: WPARAM = WPARAM(IDCLOSE.0 as usize);

fn config(title: &HSTRING, text: &HSTRING) -> TASKDIALOGCONFIG {
    static WINDOW_TITLE: std::sync::LazyLock<HSTRING> = std::sync::LazyLock::new(|| NAME.into());
    TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_SIZE_TO_CONTENT,
        pszWindowTitle: pointer(&WINDOW_TITLE),
        pszMainInstruction: pointer(title),
        pszContent: pointer(text),
        ..Default::default()
    }
}

fn wide(text: &str) -> HSTRING {
    text.into()
}

/// Valid for as long as `text` lives.
fn pointer(text: &HSTRING) -> PCWSTR {
    PCWSTR(text.as_ptr())
}
