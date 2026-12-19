// SPDX-License-Identifier: Apache-2.0

import { expect, test } from "vitest";
import { isUsablePort, type State } from "./backend";
import { combinationName, keyCode, ordered } from "./keys";
import { isIpv4 } from "./pair";
import { SaveQueue } from "./saving";
import { texts } from "./texts";
import { compareVersions, isDevelopment } from "./version";

test("ports that the browser of the TV blocks are refused", () => {
  const blocked = [6000, 6667, 10080];
  for (const port of [41230, 1024, 65535, 8080]) expect(isUsablePort(port, blocked)).toBe(true);
  for (const port of [80, 1023, 6000, 6667, 10080, 65536, 41230.5]) expect(isUsablePort(port, blocked)).toBe(false);
});

test("a development build is no version to compare", () => {
  expect(isDevelopment("0.0.0")).toBe(true);
  expect(isDevelopment("1.0.0")).toBe(false);
});

test("versions are compared as numbers", () => {
  expect(compareVersions("1.9.0", "1.10.0")).toBeLessThan(0);
  expect(compareVersions("2.0", "1.99.99")).toBeGreaterThan(0);
  expect(compareVersions("1.0", "1.0.0")).toBe(0);
});

test("only complete IPv4 addresses are accepted", () => {
  expect(isIpv4("192.168.1.20")).toBe(true);
  for (const wrong of ["", "192.168.1", "192.168.1.256", "192.168.1.20.1", "1.2.3.x", "tv.local"]) {
    expect(isIpv4(wrong)).toBe(false);
  }
});

test("a key combination starts with its modifiers", () => {
  const codes = ["KeyM", "ShiftLeft", "ControlRight", "ShiftRight"].map((code) => keyCode({ code, keyCode: 77 })!);
  expect(ordered(codes)).toEqual([0x11, 0x10, 77]);
  expect(combinationName(ordered(codes), texts.en)).toBe("Ctrl + Shift + M");
});

test("keys that Windows cannot name are refused", () => {
  expect(keyCode({ code: "Unidentified", keyCode: 0 })).toBeNull();
  expect(keyCode({ code: "KeyA", keyCode: 229 })).toBeNull();
});

const stateWith = (pointerSize: number) => ({ settings: { pointerSize } }) as State;
const settled = () => new Promise((resolve) => setTimeout(resolve, 5));

test("only the newest change is saved and shown", async () => {
  const saved: number[] = [];
  const shown: number[] = [];
  const queue = new SaveQueue(
    (state) => shown.push(state.settings.pointerSize),
    () => expect.unreachable(),
  );
  for (const value of [1, 2, 3, 4]) {
    queue.add("settings", async () => {
      saved.push(value);
      return stateWith(value);
    });
  }
  await settled();
  expect(saved).toEqual([1, 4]);
  expect(shown).toEqual([4]);
});

test("after a failure the next change is still saved", async () => {
  const errors: unknown[] = [];
  const shown: number[] = [];
  const queue = new SaveQueue(
    (state) => shown.push(state.settings.pointerSize),
    (error) => errors.push(error),
  );
  queue.add("settings", () => Promise.reject("disk full"));
  queue.add("start", async () => stateWith(5));
  await settled();
  expect(errors).toEqual(["disk full"]);
  expect(shown).toEqual([5]);
});
