// SPDX-License-Identifier: Apache-2.0

import type { TvMessage } from "../link/link.ts";
import { Key, REPEATING } from "./keys.ts";

/** The buttons of the remote, except for the wheel button. Makes sure that everything pressed is released again. */
export class Buttons {
  private readonly send: (message: TvMessage) => void;
  private readonly pressed = new Set<number>();

  constructor(send: (message: TvMessage) => void) {
    this.send = send;
  }

  down(code: number): void {
    if (code === 0 || code === Key.Unidentified || code === Key.PointerShown || code === Key.PointerHidden) return;
    if (this.pressed.has(code) && REPEATING.indexOf(code) < 0) return;
    this.pressed.add(code);
    this.send({ type: "key", code, pressed: true });
  }

  up(code: number): void {
    if (this.pressed.delete(code)) this.send({ type: "key", code, pressed: false });
  }

  releaseAll(): void {
    this.pressed.forEach((code) => this.up(code));
  }
}

/** Converts the rotation of the wheel to Windows units: 120 is one notch, positive is away from the user. */
export function wheelDelta(event: WheelEvent & { wheelDeltaY?: number }): number {
  const delta = event.wheelDeltaY ?? -event.deltaY;
  return Math.round(Math.min(Math.max(delta, -1200), 1200));
}
