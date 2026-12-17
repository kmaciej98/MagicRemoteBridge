// SPDX-License-Identifier: Apache-2.0

//! What the buttons of the remotes mean.

use std::collections::BTreeMap;

use mrb_link::TvMessage;

use crate::{
    agent::Command,
    config::{Action, Bindings, MouseButton, RemoteButton},
};

/// Names one connection to a TV.
pub type ConnectionId = u64;

/// What has to happen because of a message from a TV.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// For the agent.
    Input(Command),
    /// Ask the user on the TV whether to shut the PC down.
    AskToShutDown,
    ToggleKeyboard,
}

/// Remembers which buttons are held, because the settings can change before they are released.
#[derive(Default)]
pub struct Mapper {
    held: BTreeMap<(ConnectionId, RemoteButton), Held>,
}

#[derive(Debug, PartialEq)]
enum Held {
    Mouse(MouseButton),
    Keys(Vec<u16>),
    /// Something that happens once, when the button is pressed.
    Once,
}

impl Mapper {
    /// Translates a message. Those about the connection itself have no effect here.
    pub fn map(
        &mut self,
        connection: ConnectionId,
        message: TvMessage,
        bindings: &Bindings,
    ) -> Vec<Effect> {
        match message {
            TvMessage::Move { dx, dy } => vec![Effect::Input(Command::Move { dx, dy })],
            TvMessage::Wheel { delta } => vec![Effect::Input(Command::Wheel { delta })],
            TvMessage::Text { ch } => vec![Effect::Input(Command::Text { ch })],
            TvMessage::Button { pressed: true } => {
                self.press(connection, RemoteButton::Click, bindings)
            }
            TvMessage::Button { pressed: false } => self.release(connection, RemoteButton::Click),
            TvMessage::Key {
                code,
                pressed: true,
            } => self.press(connection, RemoteButton::Key(code), bindings),
            TvMessage::Key {
                code,
                pressed: false,
            } => self.release(connection, RemoteButton::Key(code)),
            TvMessage::LongPress => {
                // One message for the whole press, so there is nothing to hold.
                let mut effects = self.press(connection, RemoteButton::LongPress, bindings);
                effects.extend(self.release(connection, RemoteButton::LongPress));
                effects
            }
            TvMessage::PointerVisible(_) | TvMessage::ShutDownConfirmed => Vec::new(),
        }
    }

    fn press(
        &mut self,
        connection: ConnectionId,
        button: RemoteButton,
        bindings: &Bindings,
    ) -> Vec<Effect> {
        if let Some(held) = self.held.get(&(connection, button)) {
            // The TV repeats buttons that are held.
            return match held {
                Held::Keys(keys) => keys
                    .last()
                    .map(|&key| Effect::Input(Command::RepeatKey { key }))
                    .into_iter()
                    .collect(),
                _ => Vec::new(),
            };
        }
        let (held, effect) = match bindings.get(button) {
            Action::Nothing => return Vec::new(),
            Action::Mouse { button } => (
                Held::Mouse(button),
                Effect::Input(Command::Mouse {
                    button,
                    pressed: true,
                }),
            ),
            Action::Keys { keys } => (
                Held::Keys(keys.clone()),
                Effect::Input(Command::Keys {
                    keys,
                    pressed: true,
                }),
            ),
            Action::ShutDown => (Held::Once, Effect::AskToShutDown),
            Action::ToggleKeyboard => (Held::Once, Effect::ToggleKeyboard),
            Action::Command { command } => (Held::Once, Effect::Input(Command::Run { command })),
        };
        self.held.insert((connection, button), held);
        vec![effect]
    }

    fn release(&mut self, connection: ConnectionId, button: RemoteButton) -> Vec<Effect> {
        let held = self.held.remove(&(connection, button));
        held.and_then(release_command)
            .map(Effect::Input)
            .into_iter()
            .collect()
    }

    /// Releases everything a TV holds that is not connected any more.
    pub fn disconnect(&mut self, connection: ConnectionId) -> Vec<Command> {
        let gone = self.held.extract_if(.., |(c, _), _| *c == connection);
        gone.filter_map(|(_, held)| release_command(held)).collect()
    }

    /// What an agent that crashed has left pressed. Afterwards nothing counts as held.
    pub fn take_stuck(&mut self) -> Option<Command> {
        let (mut stuck_keys, mut buttons) = (Vec::new(), Vec::new());
        for held in std::mem::take(&mut self.held).into_values() {
            match held {
                Held::Mouse(button) => buttons.push(button),
                Held::Keys(keys) => stuck_keys.extend(keys.into_iter().rev()),
                Held::Once => {}
            }
        }
        let nothing = stuck_keys.is_empty() && buttons.is_empty();
        (!nothing).then_some(Command::ReleaseStuck {
            keys: stuck_keys,
            buttons,
        })
    }
}

fn release_command(held: Held) -> Option<Command> {
    match held {
        Held::Mouse(button) => Some(Command::Mouse {
            button,
            pressed: false,
        }),
        Held::Keys(keys) => Some(Command::Keys {
            keys,
            pressed: false,
        }),
        Held::Once => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u16, pressed: bool) -> TvMessage {
        TvMessage::Key { code, pressed }
    }

    fn keys(keys: &[u16], pressed: bool) -> Effect {
        Effect::Input(Command::Keys {
            keys: keys.into(),
            pressed,
        })
    }

    fn mouse(button: MouseButton, pressed: bool) -> Effect {
        Effect::Input(Command::Mouse { button, pressed })
    }

    #[test]
    fn defaults() {
        let (mut mapper, bindings) = (Mapper::default(), Bindings::default());
        let mut map = |message| mapper.map(1, message, &bindings);
        assert_eq!(
            map(TvMessage::Button { pressed: true }),
            [mouse(MouseButton::Left, true)]
        );
        assert_eq!(
            map(TvMessage::Button { pressed: false }),
            [mouse(MouseButton::Left, false)]
        );
        assert_eq!(
            map(TvMessage::LongPress),
            [
                mouse(MouseButton::Right, true),
                mouse(MouseButton::Right, false)
            ]
        );
        assert_eq!(map(key(461, true)), [keys(&[0x1B], true)]);
        assert_eq!(map(key(461, false)), [keys(&[0x1B], false)]);
        assert_eq!(map(key(403, true)), [Effect::AskToShutDown]);
        assert_eq!(map(key(403, false)), []);
        assert_eq!(map(key(406, true)), [Effect::ToggleKeyboard]);
        assert_eq!(map(key(9999, true)), []);
    }

    #[test]
    fn held_buttons_repeat_keys_only() {
        let (mut mapper, mut bindings) = (Mapper::default(), Bindings::default());
        bindings.set(
            RemoteButton::Key(404),
            Action::Command {
                command: "x".into(),
            },
        );
        assert_eq!(
            mapper.map(1, key(37, true), &bindings),
            [keys(&[0x25], true)]
        );
        assert_eq!(
            mapper.map(1, key(37, true), &bindings),
            [Effect::Input(Command::RepeatKey { key: 0x25 })]
        );
        for code in [403, 404, 405] {
            assert_eq!(mapper.map(1, key(code, true), &bindings).len(), 1);
            assert_eq!(mapper.map(1, key(code, true), &bindings), []);
        }
    }

    #[test]
    fn released_as_it_was_pressed() {
        let (mut mapper, mut bindings) = (Mapper::default(), Bindings::default());
        bindings.set(
            RemoteButton::Key(404),
            Action::Keys {
                keys: vec![0x11, 0x41],
            },
        );
        mapper.map(1, key(404, true), &bindings);
        bindings.reset_all();
        assert_eq!(
            mapper.map(1, key(404, false), &bindings),
            [keys(&[0x11, 0x41], false)]
        );
        // Released without having been pressed, for example because it was pressed before the TV connected.
        assert_eq!(mapper.map(1, key(404, false), &bindings), []);
    }

    #[test]
    fn a_tv_that_disconnects_lets_go_of_its_own_buttons() {
        let (mut mapper, bindings) = (Mapper::default(), Bindings::default());
        mapper.map(1, key(37, true), &bindings);
        mapper.map(1, TvMessage::Button { pressed: true }, &bindings);
        mapper.map(2, key(39, true), &bindings);
        assert_eq!(mapper.disconnect(1).len(), 2);
        assert_eq!(mapper.disconnect(1), []);
        assert_eq!(
            mapper.take_stuck(),
            Some(Command::ReleaseStuck {
                keys: vec![0x27],
                buttons: vec![]
            })
        );
        assert_eq!(mapper.take_stuck(), None);
    }
}
