// SPDX-License-Identifier: Apache-2.0

//! Turns commands from the service into input, and remembers what is held down.

use std::{collections::BTreeMap, time::Duration};

use super::{command::Command, playout::Playout};
use crate::config::{MotionBuffer, MouseButton};

/// One thing a mouse or a keyboard does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Pixels.
    Move {
        dx: i32,
        dy: i32,
    },
    Button {
        button: MouseButton,
        pressed: bool,
    },
    /// 120 is one notch, positive is away from the user.
    Wheel {
        delta: i32,
    },
    /// A Windows virtual-key code.
    Key {
        code: u16,
        pressed: bool,
    },
    /// A character that is typed, whatever the keyboard layout is.
    Text {
        ch: char,
    },
}

/// Where the input goes: to Windows, or to a list in a test.
pub trait InputSink: Send {
    /// The events belong together and nothing may come between them.
    fn send(&mut self, events: &[InputEvent]);
}

pub struct Injector {
    sink: Box<dyn InputSink>,
    playout: Playout,
    /// How many buttons of the remote hold each key. Two of them can be bound to the same one.
    keys: BTreeMap<u16, u32>,
    buttons: BTreeMap<MouseButton, u32>,
}

impl Injector {
    pub fn new(sink: Box<dyn InputSink>) -> Self {
        Self {
            sink,
            playout: Playout::new(MotionBuffer::Auto),
            keys: BTreeMap::new(),
            buttons: BTreeMap::new(),
        }
    }

    /// Commands that are not about input are ignored.
    pub fn handle(&mut self, command: &Command, now: Duration) {
        match command {
            Command::Settings(settings) => self.playout.set_mode(settings.motion_buffer),
            Command::Move { dx, dy, measured } => {
                self.playout
                    .push(micros(now), *measured, (*dx).into(), (*dy).into());
                self.step(now);
            }
            Command::Mouse {
                button,
                pressed: true,
            } => self.act(|this, events| this.press_button(*button, events)),
            Command::Mouse {
                button,
                pressed: false,
            } => self.act(|this, events| this.release_button(*button, events)),
            Command::Keys {
                keys,
                pressed: true,
            } => {
                self.act(|this, events| keys.iter().for_each(|&key| this.press_key(key, events)));
            }
            Command::Keys {
                keys,
                pressed: false,
            } => {
                self.act(|this, events| {
                    keys.iter()
                        .rev()
                        .for_each(|&key| this.release_key(key, events))
                });
            }
            Command::RepeatKey { key } => {
                // Like a keyboard, which repeats only the last key that was pressed.
                if self.keys.contains_key(key) {
                    self.act(|_, events| {
                        events.push(InputEvent::Key {
                            code: *key,
                            pressed: true,
                        })
                    });
                }
            }
            Command::Wheel { delta } => {
                self.act(|_, events| {
                    events.push(InputEvent::Wheel {
                        delta: (*delta).into(),
                    })
                });
            }
            Command::Text { ch } => self.act(|_, events| events.extend(typed(*ch))),
            Command::ReleaseStuck { keys, buttons } => self.act(|_, events| {
                events.extend(keys.iter().map(|&code| InputEvent::Key {
                    code,
                    pressed: false,
                }));
                events.extend(buttons.iter().map(|&button| InputEvent::Button {
                    button,
                    pressed: false,
                }));
            }),
            Command::Connected(false) => self.release_all(),
            _ => {}
        }
    }

    /// Moves the cursor on. Call it about every millisecond while [`Self::is_moving`].
    pub fn step(&mut self, now: Duration) {
        let distance = self.playout.step(micros(now));
        self.sink_move(distance);
    }

    pub fn is_moving(&self) -> bool {
        self.playout.is_moving()
    }

    /// Lets go of everything that is still pressed.
    pub fn release_all(&mut self) {
        self.act(|this, events| {
            events.extend(std::mem::take(&mut this.buttons).into_keys().map(|b| {
                InputEvent::Button {
                    button: b,
                    pressed: false,
                }
            }));
            events.extend(
                std::mem::take(&mut this.keys)
                    .into_keys()
                    .map(|k| InputEvent::Key {
                        code: k,
                        pressed: false,
                    }),
            );
        });
    }

    /// Does something where the user aims, so the cursor has to be there first.
    fn act(&mut self, add: impl FnOnce(&mut Self, &mut Vec<InputEvent>)) {
        let distance = self.playout.flush();
        self.sink_move(distance);
        let mut events = Vec::new();
        add(self, &mut events);
        if !events.is_empty() {
            self.sink.send(&events);
        }
    }

    fn sink_move(&mut self, (dx, dy): (i32, i32)) {
        if (dx, dy) != (0, 0) {
            self.sink.send(&[InputEvent::Move { dx, dy }]);
        }
    }

    fn press_key(&mut self, code: u16, events: &mut Vec<InputEvent>) {
        if add_one(&mut self.keys, code) {
            events.push(InputEvent::Key {
                code,
                pressed: true,
            });
        }
    }

    fn release_key(&mut self, code: u16, events: &mut Vec<InputEvent>) {
        if remove_one(&mut self.keys, code) {
            events.push(InputEvent::Key {
                code,
                pressed: false,
            });
        }
    }

    fn press_button(&mut self, button: MouseButton, events: &mut Vec<InputEvent>) {
        if add_one(&mut self.buttons, button) {
            events.push(InputEvent::Button {
                button,
                pressed: true,
            });
        }
    }

    fn release_button(&mut self, button: MouseButton, events: &mut Vec<InputEvent>) {
        if remove_one(&mut self.buttons, button) {
            events.push(InputEvent::Button {
                button,
                pressed: false,
            });
        }
    }
}

fn micros(time: Duration) -> i64 {
    i64::try_from(time.as_micros()).unwrap_or(i64::MAX)
}

/// Returns whether it is the first one.
fn add_one<K: Ord>(counts: &mut BTreeMap<K, u32>, key: K) -> bool {
    let count = counts.entry(key).or_insert(0);
    *count = count.saturating_add(1);
    *count == 1
}

/// Returns whether it was the last one.
fn remove_one<K: Ord>(counts: &mut BTreeMap<K, u32>, key: K) -> bool {
    match counts.get_mut(&key) {
        Some(1) => counts.remove(&key).is_some(),
        Some(count) => {
            *count -= 1;
            false
        }
        None => false,
    }
}

/// Nothing stays pressed, also when the agent ends because of an error.
impl Drop for Injector {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Programs expect some characters as keys.
fn typed(ch: char) -> Vec<InputEvent> {
    let key = |code| {
        [true, false]
            .map(|pressed| InputEvent::Key { code, pressed })
            .to_vec()
    };
    match ch {
        '\n' | '\r' => key(0x0D),
        '\u{8}' => key(0x08),
        '\t' => key(0x09),
        _ if ch.is_control() => Vec::new(),
        _ => vec![InputEvent::Text { ch }],
    }
}

#[cfg(test)]
pub mod testing {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Keeps the events instead of doing anything.
    #[derive(Clone, Default)]
    pub struct Recorder(Arc<Mutex<Vec<InputEvent>>>);

    impl Recorder {
        pub fn take(&self) -> Vec<InputEvent> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl InputSink for Recorder {
        fn send(&mut self, events: &[InputEvent]) {
            self.0.lock().unwrap().extend_from_slice(events);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::command::Settings, testing::Recorder, *};

    const NOW: Duration = Duration::from_millis(5);

    fn injector(milliseconds: u8) -> (Injector, Recorder) {
        let recorder = Recorder::default();
        let mut injector = Injector::new(Box::new(recorder.clone()));
        injector.handle(
            &Command::Settings(Settings {
                motion_buffer: MotionBuffer::Fixed(milliseconds),
                ..Settings::default()
            }),
            NOW,
        );
        (injector, recorder)
    }

    fn key(code: u16, pressed: bool) -> InputEvent {
        InputEvent::Key { code, pressed }
    }

    #[test]
    fn clicks_land_where_the_user_aims() {
        let (mut injector, recorder) = injector(10);
        let measured = Some(5_000);
        injector.handle(
            &Command::Move {
                dx: 50,
                dy: 9,
                measured,
            },
            NOW,
        );
        assert!(recorder.take().is_empty() && injector.is_moving());
        injector.handle(
            &Command::Mouse {
                button: MouseButton::Left,
                pressed: true,
            },
            NOW,
        );
        let expected = [
            InputEvent::Move { dx: 50, dy: 9 },
            InputEvent::Button {
                button: MouseButton::Left,
                pressed: true,
            },
        ];
        assert_eq!(recorder.take(), expected);
        assert!(!injector.is_moving());
    }

    #[test]
    fn combinations_are_released_in_the_opposite_order() {
        let (mut injector, recorder) = injector(0);
        let keys = vec![0x11, 0x10, 0x41];
        injector.handle(
            &Command::Keys {
                keys: keys.clone(),
                pressed: true,
            },
            NOW,
        );
        injector.handle(
            &Command::Keys {
                keys,
                pressed: false,
            },
            NOW,
        );
        let expected = [
            key(0x11, true),
            key(0x10, true),
            key(0x41, true),
            key(0x41, false),
            key(0x10, false),
            key(0x11, false),
        ];
        assert_eq!(recorder.take(), expected);
    }

    #[test]
    fn shared_keys_stay_pressed_until_the_last_release() {
        let (mut injector, recorder) = injector(0);
        for keys in [vec![0x11, 0x41], vec![0x11, 0x42]] {
            injector.handle(
                &Command::Keys {
                    keys,
                    pressed: true,
                },
                NOW,
            );
        }
        injector.handle(
            &Command::Keys {
                keys: vec![0x11, 0x41],
                pressed: false,
            },
            NOW,
        );
        assert_eq!(
            recorder.take(),
            [
                key(0x11, true),
                key(0x41, true),
                key(0x42, true),
                key(0x41, false)
            ]
        );
        injector.handle(
            &Command::Keys {
                keys: vec![0x11, 0x42],
                pressed: false,
            },
            NOW,
        );
        assert_eq!(recorder.take(), [key(0x42, false), key(0x11, false)]);
        // Nothing is pressed any more, so there is nothing to release.
        injector.handle(
            &Command::Keys {
                keys: vec![0x11],
                pressed: false,
            },
            NOW,
        );
        assert!(recorder.take().is_empty());
    }

    #[test]
    fn disconnecting_releases_everything() {
        let (mut injector, recorder) = injector(0);
        injector.handle(
            &Command::Keys {
                keys: vec![0x25],
                pressed: true,
            },
            NOW,
        );
        injector.handle(
            &Command::Mouse {
                button: MouseButton::Left,
                pressed: true,
            },
            NOW,
        );
        recorder.take();
        injector.handle(&Command::Connected(false), NOW);
        let expected = [
            InputEvent::Button {
                button: MouseButton::Left,
                pressed: false,
            },
            key(0x25, false),
        ];
        assert_eq!(recorder.take(), expected);
        injector.release_all();
        assert!(recorder.take().is_empty());
    }

    #[test]
    fn released_when_it_goes() {
        let (mut injector, recorder) = injector(0);
        injector.handle(
            &Command::Keys {
                keys: vec![0x25],
                pressed: true,
            },
            NOW,
        );
        drop(injector);
        assert_eq!(recorder.take(), [key(0x25, true), key(0x25, false)]);
    }

    #[test]
    fn only_held_keys_repeat() {
        let (mut injector, recorder) = injector(0);
        injector.handle(&Command::RepeatKey { key: 0x25 }, NOW);
        assert!(recorder.take().is_empty());
        injector.handle(
            &Command::Keys {
                keys: vec![0x25],
                pressed: true,
            },
            NOW,
        );
        injector.handle(&Command::RepeatKey { key: 0x25 }, NOW);
        injector.handle(
            &Command::Keys {
                keys: vec![0x25],
                pressed: false,
            },
            NOW,
        );
        assert_eq!(
            recorder.take(),
            [key(0x25, true), key(0x25, true), key(0x25, false)]
        );
    }

    #[test]
    fn text() {
        assert_eq!(typed('ż'), [InputEvent::Text { ch: 'ż' }]);
        assert_eq!(typed('\n'), [key(0x0D, true), key(0x0D, false)]);
        assert!(typed('\u{1b}').is_empty());
    }

    #[test]
    fn stuck_input_is_released_without_having_been_pressed_here() {
        let (mut injector, recorder) = injector(0);
        injector.handle(
            &Command::ReleaseStuck {
                keys: vec![0x11],
                buttons: vec![MouseButton::Left],
            },
            NOW,
        );
        let expected = [
            key(0x11, false),
            InputEvent::Button {
                button: MouseButton::Left,
                pressed: false,
            },
        ];
        assert_eq!(recorder.take(), expected);
    }
}
