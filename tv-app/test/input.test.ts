// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { test } from "node:test";
import { Buttons, wheelDelta } from "../src/app/buttons.ts";
import { editBetween } from "../src/app/typing.ts";

function buttons(): { buttons: Buttons; sent: string[] } {
  const sent: string[] = [];
  const result = new Buttons((m) => sent.push(m.type === "key" ? `${m.code}${m.pressed ? "+" : "-"}` : m.type));
  return { buttons: result, sent };
}

test("only keys that repeat on a PC are repeated", () => {
  const { buttons: b, sent } = buttons();
  for (const code of [39, 39, 403, 403]) b.down(code, sent.length > 0 && code !== 403);
  b.down(403, true);
  b.up(39);
  b.up(403);
  assert.deepEqual(sent, ["39+", "39+", "403+", "403-", "403+", "39-", "403-"]);
});

test("a key that was not released is released before it is pressed again", () => {
  const { buttons: b, sent } = buttons();
  b.down(406, false);
  b.down(406, false);
  b.down(37, false);
  b.down(37, false);
  assert.deepEqual(sent, ["406+", "406-", "406+", "37+", "37-", "37+"]);
});

test("everything pressed is released, once", () => {
  const { buttons: b, sent } = buttons();
  b.down(38, false);
  b.down(461, false);
  b.releaseAll();
  b.up(38);
  b.releaseAll();
  assert.deepEqual(sent, ["38+", "461+", "38-", "461-"]);
});

test("codes that are no buttons are ignored", () => {
  const { buttons: b, sent } = buttons();
  for (const code of [0, -1, 229, 1536, 1537, 65536]) b.down(code, false);
  b.up(13);
  assert.deepEqual(sent, []);
});

test("the wheel counts like on Windows", () => {
  const wheel = (event: object): number => wheelDelta(event as WheelEvent);
  assert.equal(wheel({ deltaY: 100, wheelDeltaY: -120 }), -120);
  assert.equal(wheel({ deltaY: -100 }), 100);
  assert.equal(wheel({ deltaY: 0, wheelDeltaY: 1e9 }), 1200);
});

test("typing is found by comparing texts", () => {
  assert.deepEqual(editBetween("", "a"), { remove: 0, insert: ["a"] });
  assert.deepEqual(editBetween("zaz", "zażółć 😀"), { remove: 1, insert: ["ż", "ó", "ł", "ć", " ", "😀"] });
  assert.deepEqual(editBetween("hel", "hello "), { remove: 0, insert: ["l", "o", " "] });
  assert.deepEqual(editBetween("a😀", "a"), { remove: 1, insert: [] });
  assert.deepEqual(editBetween("same", "same"), { remove: 0, insert: [] });
});
