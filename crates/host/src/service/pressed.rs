// SPDX-License-Identifier: Apache-2.0

//! What an agent holds pressed, as far as the service knows from what it told the agent. If the agent ends without letting
//! go, the next agent in its session has to.

use std::collections::BTreeMap;

use crate::{agent::Command, config::MouseButton};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pressed {
    keys: BTreeMap<u16, u32>,
    buttons: BTreeMap<MouseButton, u32>,
}

impl Pressed {
    /// Follows a command that the agent has received. Counts like the agent, which presses a key only once.
    pub fn apply(&mut self, command: &Command) {
        match command {
            Command::Mouse { button, pressed } => count(&mut self.buttons, *button, *pressed),
            Command::Keys { keys, pressed } => {
                for &key in keys {
                    count(&mut self.keys, key, *pressed);
                }
            }
            Command::ReleaseStuck { .. } | Command::Connected(false) | Command::Stop => {
                *self = Self::default();
            }
            _ => {}
        }
    }

    /// Adds what another agent left pressed.
    pub fn merge(&mut self, other: Self) {
        for (key, n) in other.keys {
            *self.keys.entry(key).or_default() += n;
        }
        for (button, n) in other.buttons {
            *self.buttons.entry(button).or_default() += n;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    /// What lets go of everything, once each.
    pub fn release(self) -> Option<Command> {
        (!self.is_empty()).then(|| Command::ReleaseStuck {
            // The last one first, like a person who lets go of a combination.
            keys: self.keys.into_keys().rev().collect(),
            buttons: self.buttons.into_keys().collect(),
        })
    }
}

fn count<K: Ord>(counts: &mut BTreeMap<K, u32>, key: K, pressed: bool) {
    let n = counts.entry(key).or_default();
    if pressed {
        *n += 1;
    } else {
        *n = n.saturating_sub(1);
    }
    counts.retain(|_, n| *n > 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(keys: &[u16], pressed: bool) -> Command {
        Command::Keys {
            keys: keys.into(),
            pressed,
        }
    }

    #[test]
    fn follows_the_agent() {
        let mut pressed = Pressed::default();
        pressed.apply(&keys(&[0x11, 0x41], true));
        pressed.apply(&keys(&[0x11, 0x42], true));
        pressed.apply(&keys(&[0x11, 0x41], false));
        pressed.apply(&Command::Mouse {
            button: MouseButton::Left,
            pressed: true,
        });
        pressed.apply(&Command::Move {
            dx: 1,
            dy: 1,
            measured: None,
        });
        let release = Command::ReleaseStuck {
            keys: vec![0x42, 0x11],
            buttons: vec![MouseButton::Left],
        };
        assert_eq!(pressed.release(), Some(release));
    }

    #[test]
    fn nothing_after_the_agent_let_go() {
        for command in [Command::Connected(false), Command::Stop] {
            let mut pressed = Pressed::default();
            pressed.apply(&keys(&[0x25], true));
            pressed.apply(&command);
            assert_eq!(pressed.release(), None);
        }
        let mut pressed = Pressed::default();
        pressed.apply(&keys(&[0x25], false));
        assert!(pressed.is_empty());
    }

    #[test]
    fn several_agents() {
        let (mut first, mut second) = (Pressed::default(), Pressed::default());
        first.apply(&keys(&[0x25], true));
        second.apply(&keys(&[0x25, 0x26], true));
        first.merge(second);
        let release = Command::ReleaseStuck {
            keys: vec![0x26, 0x25],
            buttons: vec![],
        };
        assert_eq!(first.release(), Some(release));
    }
}
