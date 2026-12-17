// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { Connector, type Open } from "../src/app/connector.ts";
import { type CloseReason, type Link, LinkError, type LinkEvents } from "../src/link/link.ts";

/** Lets everything run that only waits for promises. */
const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

/** A network in which each address either gives a reason why it fails, or works. */
function setUp(network: Record<string, CloseReason | "works" | "throws">, clock = { now: 0 }) {
  mock.timers.enable({ apis: ["setTimeout"] });
  const log: string[] = [];
  let events: LinkEvents | undefined;
  const open: Open = async (address, given) => {
    log.push(address);
    const result = network[address] ?? "lost";
    if (result === "throws") throw new SyntaxError("The port is not allowed");
    if (result !== "works") throw new LinkError(result);
    events = given;
    let open = true;
    const link: Link = {
      congested: false,
      send() {},
      close() {
        if (open) given.closed("lost");
        open = false;
      },
    };
    return link;
  };
  const connector = new Connector(Object.keys(network), open, {
    connected: () => log.push("connected"),
    disconnected: () => log.push("disconnected"),
    failed: (problem) => log.push(`failed: ${problem}`),
    message: (message) => log.push(message),
  }, () => clock.now);
  return { connector, log, events: () => events!, take: () => log.splice(0) };
}

test("addresses are tried in order until one works", async () => {
  const clock = { now: 0 };
  const { connector, take, events } = setUp({ a: "lost", b: "works", c: "works" }, clock);
  connector.start();
  await settle();
  assert.deepEqual(take(), ["a", "b", "connected"]);

  events().message("toggleKeyboard");
  clock.now = 60000;
  events().closed("lost");
  await settle();
  assert.deepEqual(take(), ["toggleKeyboard", "disconnected", "a", "b", "connected"]);
  connector.stop();
  assert.deepEqual(take(), ["disconnected"]);
  mock.timers.reset();
});

test("it keeps trying, and more slowly after a while", async () => {
  const network: Record<string, CloseReason | "works"> = { a: "lost" };
  const { connector, take } = setUp(network);
  connector.start();
  await settle();
  for (const delay of [1000, 1000, 2000, 3000, 5000, 5000]) {
    assert.deepEqual(take(), ["a", "failed: unreachable"]);
    mock.timers.tick(delay - 1);
    await settle();
    assert.deepEqual(take(), []);
    mock.timers.tick(1);
    await settle();
  }
  take();
  network["a"] = "works";
  mock.timers.tick(5000);
  await settle();
  assert.deepEqual(take(), ["a", "connected"]);
  mock.timers.reset();
});

test("an attempt that throws is just a failed attempt", async () => {
  const network: Record<string, CloseReason | "works" | "throws"> = { a: "throws" };
  const { connector, take } = setUp(network);
  connector.start();
  await settle();
  assert.deepEqual(take(), ["a", "failed: unreachable"]);
  network["a"] = "works";
  mock.timers.tick(1000);
  await settle();
  assert.deepEqual(take(), ["a", "connected"]);
  connector.stop();
  mock.timers.reset();
});

test("a connection that does not last is not made again at once", async () => {
  const clock = { now: 0 };
  const { connector, take, events } = setUp({ a: "works" }, clock);
  connector.start();
  await settle();
  take();
  for (const delay of [1000, 1000, 2000, 3000, 5000, 5000]) {
    clock.now += 500;
    events().closed("lost");
    await settle();
    assert.deepEqual(take(), ["disconnected"]);
    mock.timers.tick(delay - 1);
    await settle();
    assert.deepEqual(take(), []);
    mock.timers.tick(1);
    clock.now += delay;
    await settle();
    assert.deepEqual(take(), ["a", "connected"]);
  }
  // One that lasted is replaced at once, and the waiting starts anew.
  clock.now += 10000;
  events().closed("lost");
  await settle();
  assert.deepEqual(take(), ["disconnected", "a", "connected"]);
  clock.now += 100;
  events().closed("lost");
  await settle();
  mock.timers.tick(1000);
  await settle();
  assert.deepEqual(take(), ["disconnected", "a", "connected"]);
  connector.stop();
  mock.timers.reset();
});

test("a PC that does not know the TV is another problem than no PC", async () => {
  for (const reason of ["unknownKey", "otherVersion", "notTrusted"] as const) {
    const { connector, take } = setUp({ a: reason, b: "lost" });
    connector.start();
    await settle();
    assert.deepEqual(take(), ["a", "b", "failed: pairing"]);
    connector.stop();
    mock.timers.reset();
  }
});

test("nothing happens after it was stopped", async () => {
  const { connector, take } = setUp({ a: "works" });
  connector.start();
  connector.stop();
  await settle();
  assert.deepEqual(take(), ["a"]);
  connector.start();
  await settle();
  assert.deepEqual(take(), ["a", "connected"]);
  mock.timers.reset();
});
