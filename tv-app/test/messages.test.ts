// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { test } from "node:test";
import { decode, encode, type TvMessage } from "../src/link/messages.ts";

const block = (message: TvMessage): number[] | undefined => {
  const encoded = encode({ message });
  return encoded && Array.from(encoded);
};

test("too large numbers become the largest that fits, never the other direction", () => {
  assert.deepEqual(block({ type: "move", dx: 40000, dy: -40000, time: 0 }), [0x10, 0x7f, 0xff, 0x80, 0x00, 0, 0, 0]);
  assert.deepEqual(block({ type: "move", dx: NaN, dy: 1.6, time: 0 }), [0x10, 0, 0, 0, 2, 0, 0, 0]);
});

test("the time of a move is sent in ms, and wraps around", () => {
  assert.deepEqual(block({ type: "move", dx: 1, dy: 0, time: 0x1234 + 0.9 }), [0x10, 0, 1, 0, 0, 0x12, 0x34, 0]);
  assert.deepEqual(block({ type: "move", dx: 1, dy: 0, time: 3 * 65536 + 5 }), [0x10, 0, 1, 0, 0, 0, 5, 0]);
});

test("only what the PC may send is accepted", () => {
  const frame = (bytes: number[]): unknown => decode(new Uint8Array([...bytes, ...Array(8 - bytes.length).fill(0)]));
  assert.deepEqual(frame([0x22, 1]), { message: "displayOn" });
  assert.deepEqual(frame([0x22, 0]), { message: "displayOff" });
  assert.deepEqual(frame([0x21]), { message: "toggleKeyboard" });
  for (const bytes of [[0x22, 2], [0x22, 1, 1], [0x21, 1], [0x23], [0x10, 0, 1]]) {
    assert.throws(() => frame(bytes), String(bytes));
  }
  assert.deepEqual(block({ type: "wheel", delta: -99999 }), [0x13, 0x80, 0x00, 0, 0, 0, 0, 0]);
  assert.deepEqual(block({ type: "key", code: 70000, pressed: true }), [0x14, 0xff, 0xff, 1, 0, 0, 0, 0]);
});

test("only whole characters are sent", () => {
  assert.deepEqual(block({ type: "text", char: "ż" }), [0x15, 0, 0, 0x01, 0x7c, 0, 0, 0]);
  assert.deepEqual(block({ type: "text", char: "😀" }), [0x15, 0, 1, 0xf6, 0, 0, 0, 0]);
  for (const char of ["\ud83d", "\ude00", "", "ab", "😀a"]) assert.equal(block({ type: "text", char }), undefined, char);
});
