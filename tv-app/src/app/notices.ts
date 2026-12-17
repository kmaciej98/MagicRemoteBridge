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
  // Without a direct connection the TV only knows whether the receiver is on.
  if (signal === false && directHdmi) return "noSignal";
  return connected ? undefined : failure;
}

const MESSAGE_AFTER_MS = 2500;
const DIALOG_AFTER_MS = 12000;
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
  private dialog: Dialog | undefined;
  private timers: ReturnType<typeof setTimeout>[] = [];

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
    this.clear();
    if (!problem) return;
    this.after(MESSAGE_AFTER_MS, () => this.screen.showMessage(this.describe(problem).message));
    if (!onlyMessage) this.after(DIALOG_AFTER_MS, () => this.openDialog(problem));
  }

  private clear(): void {
    this.timers.forEach(clearTimeout);
    this.timers = [];
    this.screen.showMessage(undefined);
    const { dialog } = this;
    // First, because closing it makes the app look for problems again.
    this.dialog = undefined;
    if (dialog) this.screen.closeDialog(dialog);
  }

  private openDialog(problem: Problem): void {
    const { title, advice } = this.describe(problem);
    const close = { label: this.texts.close, action: () => this.clear() };
    const wake = { label: this.texts.wake, action: () => void this.wakePc(problem) };
    const canWake = problem !== "pairing" && this.settings.wake.length > 0;
    this.clear();
    this.dialog = {
      title,
      text: advice,
      buttons: canWake ? [close, wake] : [close],
      dismissed: () => this.clear(),
    };
    this.screen.openDialog(this.dialog);
  }

  private async wakePc(problem: Problem): Promise<void> {
    this.clear();
    this.screen.showMessage(this.texts.waking);
    this.after(WAKING_MS, () => this.openDialog(problem));
    const done = await this.wake();
    if (!done && this.problem === problem) this.screen.showMessage(this.texts.wakeFailed);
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
