// SPDX-License-Identifier: Apache-2.0

import { Key } from "./keys.ts";

export interface Dialog {
  title: string;
  text: string;
  /** The last one is selected at first. */
  buttons: { label: string; action(): void }[];
  /** The user left the dialog with the Back button. */
  dismissed(): void;
}

/** What the app shows on top of the picture: at most one message and one dialog. */
export class Screen {
  private readonly message = element("message");
  private readonly backdrop = element("backdrop");
  private readonly title = element("dialog-title");
  private readonly text = element("dialog-text");
  private readonly buttons = element("dialog-buttons");
  private readonly onChange: () => void;
  private dialog: Dialog | undefined;

  /** `onChange` is called when a dialog opens or closes. */
  constructor(onChange: () => void) {
    this.onChange = onChange;
  }

  get hasDialog(): boolean {
    return this.dialog !== undefined;
  }

  showMessage(text: string | undefined): void {
    this.message.textContent = text ?? "";
    this.message.hidden = text === undefined;
  }

  openDialog(dialog: Dialog): void {
    this.dialog = dialog;
    this.title.textContent = dialog.title;
    this.text.textContent = dialog.text;
    this.buttons.textContent = "";
    for (const { label, action } of dialog.buttons) {
      const button = document.createElement("button");
      button.textContent = label;
      button.onclick = () => {
        this.closeDialog(dialog);
        action();
      };
      button.onmouseenter = () => button.focus();
      this.buttons.appendChild(button);
    }
    this.backdrop.hidden = false;
    (this.buttons.lastElementChild as HTMLElement | null)?.focus();
    this.onChange();
  }

  /** Closes this dialog if it is still the open one. */
  closeDialog(dialog: Dialog): void {
    if (this.dialog !== dialog) return;
    this.dialog = undefined;
    this.backdrop.hidden = true;
    (document.activeElement as HTMLElement | null)?.blur();
    this.onChange();
  }

  /** Takes a key while a dialog is open. The OK button presses the selected button without help. */
  keyDown(event: KeyboardEvent): void {
    const { dialog } = this;
    if (!dialog) return;
    switch (event.keyCode) {
      case Key.Left:
      case Key.Up:
        this.select(-1);
        break;
      case Key.Right:
      case Key.Down:
        this.select(1);
        break;
      case Key.Back:
        this.closeDialog(dialog);
        dialog.dismissed();
        break;
      case Key.Ok:
        // Held since before the dialog opened.
        if (event.repeat) event.preventDefault();
        return;
    }
    event.preventDefault();
  }

  private select(step: number): void {
    const buttons = Array.from(this.buttons.children) as HTMLElement[];
    const selected = buttons.indexOf(document.activeElement as HTMLElement);
    buttons[selected < 0 ? buttons.length - 1 : Math.min(Math.max(selected + step, 0), buttons.length - 1)]?.focus();
  }
}

export function element(id: string): HTMLElement {
  const found = document.getElementById(id);
  if (!found) throw new Error(`#${id} is missing`);
  return found;
}
