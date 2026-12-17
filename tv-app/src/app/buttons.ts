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

  /** `repeat` says that the key is held and the browser repeats it. */
  down(code: number, repeat: boolean): void {
    if (code <= 0 || code > 0xffff || code === Key.Unidentified || code === Key.PointerShown || code === Key.PointerHidden) {
      return;
    }
    if (this.pressed.has(code)) {
      if (repeat && REPEATING.indexOf(code) < 0) return;
      // A new press of a key that is still down: the TV did not report that it was released.
      if (!repeat) this.up(code);
    }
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
