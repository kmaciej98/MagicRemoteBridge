// SPDX-License-Identifier: Apache-2.0

// The bridge to the services of the TV, with a replacement for the one that the TV provides.

import assert from "node:assert/strict";
import { before, beforeEach, mock, test } from "node:test";

/** What each call answers: a list of replies, sent one after the other. Missing means no answer. */
const answers = new Map<string, string[]>();
const bridges: FakeBridge[] = [];
/** Answers that depend on the parameters, when `answers` has none for the call. */
let respond: ((bridge: FakeBridge) => string[]) | undefined;

class FakeBridge {
  onservicecallback: ((reply: string) => void) | null = null;
  uri = "";
  parameters: Record<string, unknown> = {};
  cancelled = false;

  constructor() {
    bridges.push(this);
  }

  call(uri: string, parameters: string): void {
    this.uri = uri;
    this.parameters = JSON.parse(parameters) as Record<string, unknown>;
    const replies = answers.get(uri) ?? respond?.(this) ?? [];
    for (const reply of replies) setTimeout(() => this.onservicecallback?.(reply), 0);
  }

  cancel(): void {
    this.cancelled = true;
  }
}

let webos: typeof import("../src/app/webos.ts");
let sensors: typeof import("../src/app/sensors.ts");
let power: typeof import("../src/app/power.ts");

before(async () => {
  Object.assign(globalThis, { window: globalThis, PalmServiceBridge: FakeBridge });
  webos = await import("../src/app/webos.ts");
  sensors = await import("../src/app/sensors.ts");
  power = await import("../src/app/power.ts");
});

beforeEach(() => {
  respond = undefined;
  answers.clear();
  bridges.length = 0;
  mock.timers.enable({ apis: ["setTimeout"] });
});

const tick = (ms: number): void => mock.timers.tick(ms);

test("a call that gets no answer ends with an error", async () => {
  const reply = webos.call("luna://a/b", {}, 500);
  tick(500);
  assert.equal((await reply).returnValue, false);
  assert.ok(bridges[0]!.cancelled);
  mock.timers.reset();
});

test("an answer that is not an object is an error", async () => {
  for (const json of ["null", "[1]", "3", "\"text\"", "{"]) {
    answers.set("luna://a/b", [json]);
    const reply = webos.call("luna://a/b");
    tick(0);
    assert.equal((await reply).returnValue, false, json);
  }
  mock.timers.reset();
});

test("a subscription is made again after an error", () => {
  const replies: unknown[] = [];
  answers.set("luna://a/b", ['{"returnValue":true,"subscribed":true}', '{"returnValue":false,"errorText":"Service died"}']);
  const subscription = new webos.LastingSubscription("luna://a/b", {}, (reply) => replies.push(reply["subscribed"]));
  subscription.renew();
  tick(0);
  assert.deepEqual(replies, [true]);
  assert.equal(bridges.length, 1);
  tick(3000);
  tick(0);
  assert.equal(bridges.length, 2);
  assert.ok(bridges[0]!.cancelled);
  assert.deepEqual(replies, [true, true]);
  subscription.cancel();
  tick(10000);
  assert.equal(bridges.length, 2);
  mock.timers.reset();
});

const SENSOR2 = "luna://com.webos.service.mrcu/sensor2/getSensorEventData";
const SENSOR = "luna://com.webos.service.mrcu/sensor/getSensorData";
const sample = JSON.stringify({ gyroscope: { x: 0, y: 0, z: 1 }, quaternion: { q0: 0, q1: 0, q2: 0, q3: 1 } });

test("the older sensor interface is used when the newer one does not exist", () => {
  const samples: unknown[] = [];
  answers.set(SENSOR2, ['{"returnValue":false,"errorCode":-1,"errorText":"Unknown method \\"getSensorEventData\\""}']);
  answers.set(SENSOR, [sample]);
  const remote = new sensors.Sensors((s) => samples.push(s));
  remote.active = true;
  tick(0);
  tick(0);
  assert.equal(samples.length, 1);
  remote.active = false;
  mock.timers.reset();
});

test("other errors are retried, and only after several the other interface is tried", () => {
  answers.set(SENSOR2, ['{"returnValue":false,"errorCode":-1,"errorText":"Denied method call"}']);
  const remote = new sensors.Sensors(() => {});
  remote.active = true;
  for (let i = 0; i < 6; i++) {
    tick(0);
    tick(1000);
  }
  const uris = bridges.map((b) => b.uri).filter((uri) => /getSensor/.test(uri));
  assert.deepEqual(uris.slice(0, 6), [SENSOR2, SENSOR2, SENSOR2, SENSOR2, SENSOR2, SENSOR]);
  remote.active = false;
  mock.timers.reset();
});

test("measurements that are not numbers are not used", () => {
  const samples: unknown[] = [];
  answers.set(SENSOR2, [
    JSON.stringify({ gyroscope: { x: "1", y: 0, z: 0 }, gameRotationVector: { x: 0, y: 0, z: 0, w: 1 } }),
    JSON.stringify({ gyroscope: { x: 1, y: 0, z: 0 }, gameRotationVector: { x: 0, y: 0, z: null, w: 1 } }),
    JSON.stringify({ gyroscope: { x: 1, y: 0, z: 0 }, gameRotationVector: { x: 0, y: 0, z: 0, w: 1 } }),
  ]);
  const remote = new sensors.Sensors((s) => samples.push(s));
  remote.active = true;
  tick(0);
  assert.equal(samples.length, 1);
  remote.active = false;
  mock.timers.reset();
});

const REGISTER = "luna://com.webos.service.tvpower/power/registerScreenSaverRequest";
const RESPOND = "luna://com.webos.service.tvpower/power/responseScreenSaverRequest";
const TAKEN = '{"returnValue":false,"errorCode":"-3","errorText":"The client is already registered","subscribed":false}';

/** The screensaver service of webOS 6.5: a name can be registered only once. */
function screensaverService(taken: string[]): void {
  respond = (bridge) => {
    if (bridge.uri !== REGISTER) return ['{"returnValue":true}'];
    const name = String(bridge.parameters["clientName"]);
    if (taken.includes(name)) return [TAKEN];
    taken.push(name);
    return ['{"returnValue":true,"subscribed":true}'];
  };
}

const registrations = (): FakeBridge[] => bridges.filter((b) => b.uri === REGISTER);

/** The TV wants to start the screensaver. Returns the answer. */
function ask(timestamp: string): Record<string, unknown> | undefined {
  const registration = registrations().filter((b) => !b.cancelled).at(-1)!;
  registration.onservicecallback?.(JSON.stringify({ returnValue: true, timestamp }));
  return bridges.filter((b) => b.uri === RESPOND).at(-1)?.parameters;
}

test("the screensaver is answered every time, as the app wants", () => {
  screensaverService([]);
  let allowed = false;
  new power.Screensaver("app.id", () => allowed).start();
  tick(0);
  assert.deepEqual(ask("1"), { clientName: "app.id", ack: false, timestamp: "1" });
  allowed = true;
  assert.deepEqual(ask("2"), { clientName: "app.id", ack: true, timestamp: "2" });
  assert.equal(registrations().length, 1);
  assert.equal(registrations()[0]!.cancelled, false);
  mock.timers.reset();
});

test("a name that is still registered is replaced by another one", () => {
  screensaverService(["app.id"]);
  new power.Screensaver("app.id", () => false).start();
  tick(0);
  tick(0);
  const names = registrations().map((b) => b.parameters["clientName"] as string);
  assert.equal(names.length, 2);
  assert.match(names[1]!, /^app\.id\.[a-z0-9]+$/);
  assert.deepEqual(ask("7"), { clientName: names[1], ack: false, timestamp: "7" });
  mock.timers.reset();
});

test("after a restart of the service the app registers again, but not in a hurry", () => {
  const taken: string[] = [];
  screensaverService(taken);
  new power.Screensaver("app.id", () => true).start();
  tick(0);
  // The service went away, and with it the registration.
  taken.length = 0;
  registrations()[0]!.onservicecallback?.('{"returnValue":false,"errorCode":-1,"errorText":"Service is down"}');
  tick(2999);
  assert.equal(registrations().length, 1);
  tick(1);
  tick(0);
  assert.equal(registrations().length, 2);
  assert.equal(registrations()[1]!.parameters["clientName"], "app.id");
  assert.equal(ask("3")?.["ack"], true);
  mock.timers.reset();
});

test("names that are taken again and again do not lead to a loop", () => {
  respond = (bridge) => (bridge.uri === REGISTER ? [TAKEN] : []);
  new power.Screensaver("app.id", () => true).start();
  tick(0);
  tick(0);
  assert.equal(registrations().length, 2);
  tick(0);
  assert.equal(registrations().length, 2);
  tick(3000);
  assert.equal(registrations().length, 3);
  mock.timers.reset();
});
