// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { test } from "node:test";
import { magicPacket } from "../src/service/wake.ts";

test("the wake-up packet has the address sixteen times", () => {
  const packet = magicPacket("00:1A:2b:3c:4d:5e");
  assert.equal(packet.length, 102);
  assert.equal(packet.subarray(0, 6).toString("hex"), "ffffffffffff");
  assert.equal(packet.subarray(6).toString("hex"), "001a2b3c4d5e".repeat(16));
});
