// SPDX-License-Identifier: Apache-2.0

import type { ConnectionProblem } from "./connector.ts";
import type { Dialog, Screen } from "./screen.ts";
import type { Settings } from "./settings.ts";
import type { Texts } from "./texts.ts";

export type Problem = ConnectionProblem | "noSignal";

/** What is wrong, if anything. `signal` is undefined as long as the TV has not said anything about it. */
export function findProblem(
  connected: boolean,
  failure: ConnectionProblem,
  signal: boolean | undefined,
  directHdmi: boolean,
): Problem | undefined {
  // With a receiver or a soundbar in between, the signal only tells whether that device is on.
  if (signal === false && directHdmi) return "noSignal";
  return connected ? undefined : failure;
}

const MESSAGE_AFTER_MS = 2500;
const DIALOG_AFTER_MS = 12000;
/** A message that stays where it is would burn into an OLED screen. It comes back when the user presses something. */
const MESSAGE_SHOWN_MS = 60000;
/** A dialog that the user has closed comes back after this time, or when the user presses something. */
const DIALOG_AGAIN_MS = 5 * 60000;
/** A PC that was woken up needs some time until it can be reached. */
const WAKING_MS = 45000;

/** Tells the user about a problem: first with a message, and with a dialog if it lasts. */
export class Notices {
  private readonly screen: Pick<Screen, "showMessage" | "openDialog" | "closeDialog">;
  private readonly texts: Texts;
  private readonly settings: Pick<Settings, "hdmiInput" | "wake">;
  private readonly wake: () => Promise<boolean>;
  private problem: Problem | undefined;
  private onlyMessage = false;
  /** Whether the user has been told about the problem yet. */
  private told = false;
  /** Whether the user has closed the dialog, so that it may come back. */
  private closed = false;
  private dialog: Dialog | undefined;
  private timers: ReturnType<typeof setTimeout>[] = [];
  private messageTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    screen: Pick<Screen, "showMessage" | "openDialog" | "closeDialog">,
    texts: Texts,
    settings: Pick<Settings, "hdmiInput" | "wake">,
    wake: () => Promise<boolean>,
  ) {
    this.screen = screen;
    this.texts = texts;
    this.settings = settings;
    this.wake = wake;
  }

  /** With `onlyMessage` the problem is not worth a dialog, which would take the pointer away from the PC. */
  update(problem: Problem | undefined, onlyMessage = false): void {
    if (problem === this.problem && onlyMessage === this.onlyMessage) return;
    this.problem = problem;
    this.onlyMessage = onlyMessage;
    this.told = false;
    this.closed = false;
    this.clear();
    if (!problem) return;
    this.after(MESSAGE_AFTER_MS, () => {
      this.told = true;
      this.showMessage();
    });
    if (!onlyMessage) this.after(DIALOG_AFTER_MS, () => this.openDialog(problem));
  }

  /** The user has pressed something, so the problem may be shown again. Not while the key is down: it would act on a dialog. */
  attention(): void {
    const { problem } = this;
    if (!problem || !this.told || this.dialog) return;
    if (this.closed && !this.onlyMessage) this.openDialog(problem);
    else this.showMessage();
  }

  private showMessage(text = this.problem && this.describe(this.problem).message): void {
    clearTimeout(this.messageTimer);
    this.screen.showMessage(text);
    this.messageTimer = setTimeout(() => this.screen.showMessage(undefined), MESSAGE_SHOWN_MS);
  }

  private clear(): void {
    this.timers.forEach(clearTimeout);
    this.timers = [];
    clearTimeout(this.messageTimer);
    this.screen.showMessage(undefined);
    const { dialog } = this;
    // First, because closing it makes the app look for problems again.
    this.dialog = undefined;
    if (dialog) this.screen.closeDialog(dialog);
  }

  private openDialog(problem: Problem): void {
    const { title, advice } = this.describe(problem);
    const close = { label: this.texts.close, action: () => this.userClosed(problem) };
    const wake = { label: this.texts.wake, action: () => void this.wakePc(problem) };
    const canWake = problem !== "pairing" && this.settings.wake.length > 0;
    this.clear();
    this.told = true;
    this.closed = false;
    this.dialog = {
      title,
      text: advice,
      buttons: canWake ? [close, wake] : [close],
      dismissed: () => this.userClosed(problem),
    };
    this.screen.openDialog(this.dialog);
  }

  private userClosed(problem: Problem): void {
    this.clear();
    this.closed = true;
    this.showMessage();
    this.after(DIALOG_AGAIN_MS, () => this.openDialog(problem));
  }

  private async wakePc(problem: Problem): Promise<void> {
    this.clear();
    this.showMessage(this.texts.waking);
    this.after(WAKING_MS, () => this.openDialog(problem));
    const done = await this.wake();
    if (!done && this.problem === problem) this.showMessage(this.texts.wakeFailed);
  }

  private describe(problem: Problem): { message: string; title: string; advice: string } {
    if (problem !== "noSignal") return this.texts[problem];
    const { message, title, advice } = this.texts.noSignal;
    return { message: message(this.settings.hdmiInput), title, advice: advice(this.settings.hdmiInput) };
  }

  private after(ms: number, action: () => void): void {
    this.timers.push(setTimeout(action, ms));
  }
}
