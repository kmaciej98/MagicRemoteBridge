// SPDX-License-Identifier: Apache-2.0

//! Events and precise timers.

use std::{os::windows::io::OwnedHandle, time::Duration};

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, CreateWaitableTimerExW, ResetEvent, SetEvent, SetWaitableTimer,
            WaitForMultipleObjects, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
            TIMER_ALL_ACCESS,
        },
    },
};

use super::{own, raw};
use crate::{error::Context, Result};

/// Stays signalled until it is reset.
pub struct Event(OwnedHandle);

impl Event {
    pub fn new() -> Result<Self> {
        // SAFETY: No pointers are passed.
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .context("creating an event")?;
        // SAFETY: The handle is new and nobody else has it.
        Ok(Self(unsafe { own(handle) }))
    }

    pub fn set(&self) {
        // SAFETY: The handle is valid. Cannot fail for an event of our own.
        let _ = unsafe { SetEvent(raw(&self.0)) };
    }

    pub fn reset(&self) {
        // SAFETY: As in `set`.
        let _ = unsafe { ResetEvent(raw(&self.0)) };
    }

    pub fn handle(&self) -> &OwnedHandle {
        &self.0
    }
}

/// Wakes up at the right time with a precision well below a millisecond. Ordinary waits are only checked every 15 ms.
pub struct PreciseTimer(OwnedHandle);

impl PreciseTimer {
    pub fn new() -> Result<Self> {
        // Windows 10 before version 1803 does not know the flag, and nothing as old as that is supported.
        let flags = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
        // SAFETY: No pointers are passed.
        let handle =
            unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), flags, TIMER_ALL_ACCESS.0) }
                .context("creating a timer")?;
        // SAFETY: The handle is new and nobody else has it.
        Ok(Self(unsafe { own(handle) }))
    }

    pub fn start(&self, after: Duration) -> Result<()> {
        // Negative means relative, in units of 100 ns.
        let due = -i64::try_from(after.as_nanos() / 100)
            .unwrap_or(i64::MAX)
            .max(1);
        // SAFETY: `due` is valid for the call and there is no callback.
        unsafe { SetWaitableTimer(raw(&self.0), &due, 0, None, None, false) }
            .context("starting a timer")
    }

    pub fn handle(&self) -> &OwnedHandle {
        &self.0
    }
}

/// Waits for the first of some handles. Returns its position, or `None` when the time is over.
pub fn wait_any(handles: &[&OwnedHandle], timeout: Option<Duration>) -> Option<usize> {
    let handles: Vec<HANDLE> = handles.iter().map(|h| raw(h)).collect();
    let milliseconds = timeout.map_or(INFINITE, |t| {
        u32::try_from(t.as_millis()).unwrap_or(INFINITE - 1)
    });
    // SAFETY: The handles are valid, because their owners are borrowed.
    let result = unsafe { WaitForMultipleObjects(&handles, false, milliseconds) };
    let position = result.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    (position < handles.len()).then_some(position)
}
