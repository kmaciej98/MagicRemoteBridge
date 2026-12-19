// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { mock, test } from "node:test";
import type { TvMessage } from "../src/link/link.ts";
import { Press } from "../src/app/press.ts";

const DOWN: TvMessage = { type: "button", pressed: true };
const UP: TvMessage = { type: "button", pressed: false };
const LONG: TvMessage = { type: "longPress" };
const TIME = 1234;
const move = (dx: number, dy: number): TvMessage => ({ type: "move", dx, dy, time: TIME });

/** Runs the steps and returns what was sent. A number lets time pass. */
function sent(...steps: (number | ((press: Press) => void))[]): TvMessage[] {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const messages: TvMessage[] = [];
    const press = new Press((message) => messages.push(message), 800);
    for (const step of steps) {
      if (typeof step === "number") mock.timers.tick(step);
      else step(press);
    }
    return messages;
  } finally {
    mock.timers.reset();
  }
}

const down = (p: Press): void => p.down();
const up = (p: Press): void => p.up();
const by =
  (dx: number, dy: number) =>
  (p: Press): void =>
    p.move(dx, dy, TIME);

test("a short press clicks where the cursor was", () => {
  assert.deepEqual(sent(by(5, 5), down, 100, by(3, 0), up, 2000, by(1, 1)), [move(5, 5), DOWN, UP, move(1, 1)]);
});

test("holding without moving is a long press and not a click", () => {
  assert.deepEqual(sent(down, by(3, 0), 799), []);
  assert.deepEqual(sent(down, by(3, 0), 800, by(20, 0), up), [LONG, move(20, 0)]);
});

test("moving while pressed drags, from where the press began", () => {
  assert.deepEqual(sent(down, by(8, 0), by(8, 0), 5000, by(1, 2), up), [DOWN, move(16, 0), move(1, 2), UP]);
});

test("a press that is interrupted leaves nothing pressed", () => {
  const cancel = (p: Press): void => p.cancel();
  assert.deepEqual(sent(down, cancel, 5000, up), []);
  assert.deepEqual(sent(down, by(50, 0), cancel, up), [DOWN, move(50, 0), UP]);
});

test("two presses without a release in between do not get stuck", () => {
  assert.deepEqual(sent(down, by(50, 0), down, up), [DOWN, move(50, 0), UP, DOWN, UP]);
});
