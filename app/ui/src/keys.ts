// SPDX-License-Identifier: Apache-2.0

// Windows virtual key codes: from a key press in the browser, and to a name people know.

import type { Texts } from "./texts";

const CONTROL = 0x11;
const SHIFT = 0x10;
const ALT = 0x12;
const WINDOWS = 0x5b;

/** Modifiers in the order Windows writes them. */
const MODIFIERS = [WINDOWS, CONTROL, ALT, SHIFT];

/** Physical keys. Letters, digits and F-keys are computed in `keyCode`. */
const CODES: Record<string, number> = {
  Backspace: 0x08,
  Tab: 0x09,
  Enter: 0x0d,
  NumpadEnter: 0x0d,
  Pause: 0x13,
  CapsLock: 0x14,
  Escape: 0x1b,
  Space: 0x20,
  PageUp: 0x21,
  PageDown: 0x22,
  End: 0x23,
  Home: 0x24,
  ArrowLeft: 0x25,
  ArrowUp: 0x26,
  ArrowRight: 0x27,
  ArrowDown: 0x28,
  PrintScreen: 0x2c,
  Insert: 0x2d,
  Delete: 0x2e,
  ContextMenu: 0x5d,
  AudioVolumeMute: 0xad,
  AudioVolumeDown: 0xae,
  AudioVolumeUp: 0xaf,
  MediaTrackNext: 0xb0,
  MediaTrackPrevious: 0xb1,
  MediaStop: 0xb2,
  MediaPlayPause: 0xb3,
  ControlLeft: CONTROL,
  ControlRight: CONTROL,
  ShiftLeft: SHIFT,
  ShiftRight: SHIFT,
  AltLeft: ALT,
  AltRight: ALT,
  MetaLeft: WINDOWS,
  MetaRight: WINDOWS,
};

type KeyPress = Pick<KeyboardEvent, "code" | "keyCode">;

/** The virtual key code, or null for a key Windows gives no usable code. */
export function keyCode(press: KeyPress): number | null {
  const known = CODES[press.code];
  if (known !== undefined) return known;
  // For everything else the browser reports the virtual key itself, which respects the keyboard layout.
  return press.keyCode > 0 && press.keyCode < 0xff && press.keyCode !== 0xe5 ? press.keyCode : null;
}

export const isModifier = (code: number) => MODIFIERS.includes(code);

/** Modifiers first, every key once. */
export function ordered(codes: Iterable<number>): number[] {
  const unique = [...new Set(codes)];
  return [...MODIFIERS.filter((code) => unique.includes(code)), ...unique.filter((code) => !isModifier(code))];
}

const NAMES: Record<number, string> = {
  0x08: "Backspace",
  0x09: "Tab",
  0x0d: "Enter",
  0x13: "Pause",
  0x14: "Caps Lock",
  0x1b: "Esc",
  0x21: "Page Up",
  0x22: "Page Down",
  0x23: "End",
  0x24: "Home",
  0x2c: "Print Screen",
  0x2d: "Insert",
  0x2e: "Delete",
  0x5d: "Menu",
  0xba: ";",
  0xbb: "=",
  0xbc: ",",
  0xbd: "-",
  0xbe: ".",
  0xbf: "/",
  0xc0: "`",
  0xdb: "[",
  0xdc: "\\",
  0xdd: "]",
  0xde: "'",
  [CONTROL]: "Ctrl",
  [SHIFT]: "Shift",
  [ALT]: "Alt",
  [WINDOWS]: "Windows",
};

function keyName(code: number, t: Texts): string {
  const name = NAMES[code];
  if (name !== undefined) return name;
  if ((code >= 0x30 && code <= 0x39) || (code >= 0x41 && code <= 0x5a)) return String.fromCharCode(code);
  if (code >= 0x60 && code <= 0x69) return `Num ${code - 0x60}`;
  if (code >= 0x70 && code <= 0x87) return `F${code - 0x6f}`;
  switch (code) {
    case 0x20:
      return t.keys.space;
    case 0x25:
      return t.keys.left;
    case 0x26:
      return t.keys.up;
    case 0x27:
      return t.keys.right;
    case 0x28:
      return t.keys.down;
    case 0xad:
      return t.keys.mute;
    case 0xae:
      return t.keys.volumeDown;
    case 0xaf:
      return t.keys.volumeUp;
    case 0xb0:
      return t.keys.nextTrack;
    case 0xb1:
      return t.keys.previousTrack;
    case 0xb2:
      return t.keys.stopMedia;
    case 0xb3:
      return t.keys.playPause;
    default:
      return t.keys.unknown(code);
  }
}

export const combinationName = (codes: number[], t: Texts) => codes.map((code) => keyName(code, t)).join(" + ");
