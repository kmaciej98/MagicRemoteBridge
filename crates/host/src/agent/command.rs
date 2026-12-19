// SPDX-License-Identifier: Apache-2.0

//! What the service and the agent tell each other, as JSON through a pipe.

use serde::{Deserialize, Serialize};

use crate::config::{MotionBuffer, MouseButton};

/// From the service to the agent. Never log one: it can be a typed character or a command of the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    Settings(Settings),
    /// Whether any TV is connected.
    Connected(bool),
    /// Whether the pointer of any TV is active.
    PointerVisible(bool),
    Move {
        dx: i16,
        dy: i16,
        /// When the TV measured it, in microseconds of a clock of its own that never goes back.
        measured: Option<i64>,
    },
    Mouse {
        button: MouseButton,
        pressed: bool,
    },
    Wheel {
        delta: i16,
    },
    Keys {
        keys: Vec<u16>,
        pressed: bool,
    },
    /// The button that holds this key is still held.
    RepeatKey {
        key: u16,
    },
    Text {
        ch: char,
    },
    /// What an agent that crashed may have left pressed.
    ReleaseStuck {
        keys: Vec<u16>,
        buttons: Vec<MouseButton>,
    },
    /// A command line for cmd.exe, run as the user.
    Run {
        command: String,
    },
    /// Somebody logged on or unlocked the PC. Windows may have loaded the cursor again.
    SessionChanged,
    /// Release everything, give the user their cursor back and end.
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub motion_buffer: MotionBuffer,
    pub keep_cursor: bool,
    /// [`crate::config::Config::pointer_size`].
    pub pointer_size: u8,
    /// Whether the service needs [`Report::Idle`].
    pub report_idle: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            motion_buffer: MotionBuffer::Auto,
            keep_cursor: false,
            pointer_size: crate::config::DEFAULT_POINTER_SIZE,
            report_idle: false,
        }
    }
}

/// From the agent to the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Report {
    /// Time since the last input of any kind in the session, from the remote or anything else.
    Idle { seconds: u32 },
    /// Whether the screen saver of Windows runs in the session. Sent when the agent starts and when it changes.
    ScreenSaver { running: bool },
}
