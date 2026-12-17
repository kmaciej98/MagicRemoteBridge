// SPDX-License-Identifier: Apache-2.0

/** Key codes of the remote that mean something to this app. All others just go to the PC. */
export const Key = {
  Backspace: 8,
  Ok: 13,
  PageUp: 33,
  PageDown: 34,
  Left: 37,
  Up: 38,
  Right: 39,
  Down: 40,
  Digit0: 48,
  Digit9: 57,
  /** The browser has no code for what the keyboard on the screen types. */
  Unidentified: 229,
  Back: 461,
  /** Not buttons: webOS reports with them that the pointer appeared or disappeared. */
  PointerShown: 1536,
  PointerHidden: 1537,
};

/** Keys that repeat on a PC while they are held. Repeating any other would do something a second time. */
export const REPEATING: readonly number[] = [
  Key.Backspace,
  Key.Ok,
  Key.PageUp,
  Key.PageDown,
  Key.Left,
  Key.Up,
  Key.Right,
  Key.Down,
];
