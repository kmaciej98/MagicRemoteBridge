// SPDX-License-Identifier: Apache-2.0

import type { TvMessage } from "../link/link.ts";
import { Key } from "./keys.ts";
import { editBetween } from "./typing.ts";

/** The keyboard disappears for a moment when the user starts to dictate. */
const VOICE_INPUT_MS = 1000;
/** The field only serves to see what was typed, so it does not have to remember everything. */
const MAX_LENGTH = 400;

/** The keyboard on the screen of the TV. The TV shows it for as long as a text field has the focus. */
export class Keyboard {
  private readonly field: HTMLInputElement;
  private readonly send: (message: TvMessage) => void;
  private readonly onChange: () => void;
  private typed = "";
  private shown = false;
  private hiding: ReturnType<typeof setTimeout> | undefined;

  /** `onChange` is called when the keyboard appears or disappears. */
  constructor(field: HTMLInputElement, send: (message: TvMessage) => void, onChange: () => void) {
    this.field = field;
    this.send = send;
    this.onChange = onChange;
    field.addEventListener("input", () => this.changed());
    field.addEventListener("blur", () => this.show(false));
    document.addEventListener("keyboardStateChange", (event) => {
      clearTimeout(this.hiding);
      const { visibility } = (event as CustomEvent<{ visibility: boolean }>).detail;
      if (!visibility) this.hiding = setTimeout(() => this.hide(), VOICE_INPUT_MS);
    });
  }

  get visible(): boolean {
    return this.shown;
  }

  toggle(): void {
    if (this.shown) {
      this.hide();
    } else {
      this.clear();
      this.field.focus();
      this.show(true);
    }
  }

  hide(): void {
    clearTimeout(this.hiding);
    this.field.blur();
    this.show(false);
  }

  /** Whether the keyboard deals with this key itself, so that it must not go to the PC. */
  handles(code: number): boolean {
    switch (code) {
      case Key.Backspace:
        // As long as there is text in the field, it changes, and that is what the PC is told.
        return this.field.value !== "";
      case Key.Left:
      case Key.Up:
      case Key.Right:
      case Key.Down:
        return true;
      default:
        return code >= Key.Digit0 && code <= Key.Digit9;
    }
  }

  /** The line is finished, what follows has nothing to do with it. */
  clear(): void {
    this.field.value = "";
    this.typed = "";
  }

  private changed(): void {
    const { remove, insert } = editBetween(this.typed, this.field.value);
    this.typed = this.field.value;
    for (let i = 0; i < remove; i++) {
      this.send({ type: "key", code: Key.Backspace, pressed: true });
      this.send({ type: "key", code: Key.Backspace, pressed: false });
    }
    for (const char of insert) this.send({ type: "text", char });
    if (this.typed.length > MAX_LENGTH) this.clear();
  }

  private show(shown: boolean): void {
    if (shown === this.shown) return;
    this.shown = shown;
    this.onChange();
  }
}
