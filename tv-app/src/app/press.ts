// SPDX-License-Identifier: Apache-2.0

import type { TvMessage } from "../link/link.ts";

/** Movement in pixels that turns a press into a drag. */
const DRAG_DISTANCE = 12;

/**
 * Finds out what a press of the wheel button means: a click, a drag or a long press. The PC hears of a press only when that
 * is clear, because a long press must not click as well. Movement is held back until then, so that a click lands where the
 * cursor was when the button went down, and a drag starts there.
 */
export class Press {
  private readonly send: (message: TvMessage) => void;
  private readonly longPressMs: number;
  private state: "up" | "undecided" | "drag" | "done" = "up";
  private held = { dx: 0, dy: 0 };
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(send: (message: TvMessage) => void, longPressMs: number) {
    this.send = send;
    this.longPressMs = longPressMs;
  }

  down(): void {
    this.cancel();
    this.state = "undecided";
    this.held = { dx: 0, dy: 0 };
    this.timer = setTimeout(() => {
      this.state = "done";
      this.send({ type: "longPress" });
    }, this.longPressMs);
  }

  up(): void {
    if (this.state === "undecided") this.send({ type: "button", pressed: true });
    if (this.state === "undecided" || this.state === "drag") this.send({ type: "button", pressed: false });
    this.reset();
  }

  /** `time` is when the movement was measured. */
  move(dx: number, dy: number, time: number): void {
    if (this.state === "undecided") {
      this.held.dx += dx;
      this.held.dy += dy;
      if (Math.hypot(this.held.dx, this.held.dy) < DRAG_DISTANCE) return;
      clearTimeout(this.timer);
      this.state = "drag";
      this.send({ type: "button", pressed: true });
      ({ dx, dy } = this.held);
    }
    this.send({ type: "move", dx, dy, time });
  }

  /** The button will not be released any more as far as this app can tell. */
  cancel(): void {
    if (this.state === "drag") this.send({ type: "button", pressed: false });
    this.reset();
  }

  private reset(): void {
    clearTimeout(this.timer);
    this.state = "up";
  }
}
