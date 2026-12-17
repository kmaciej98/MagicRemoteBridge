// SPDX-License-Identifier: Apache-2.0

// The bridge to the services of the TV, with a replacement for the one that the TV provides.

import assert from "node:assert/strict";
import { before, beforeEach, mock, test } from "node:test";

/** What each call answers: a list of replies, sent one after the other. Missing means no answer. */
const answers = new Map<string, string[]>();
const bridges: FakeBridge[] = [];

class FakeBridge {
  onservicecallback: ((reply: string) => void) | null = null;
  uri = "";
  cancelled = false;

  constructor() {
    bridges.push(this);
  }

  call(uri: string): void {
    this.uri = uri;
    for (const reply of answers.get(uri) ?? []) setTimeout(() => this.onservicecallback?.(reply), 0);
  }

  cancel(): void {
    this.cancelled = true;
  }
}

let webos: typeof import("../src/app/webos.ts");
let sensors: typeof import("../src/app/sensors.ts");

before(async () => {
  Object.assign(globalThis, { window: globalThis, PalmServiceBridge: FakeBridge });
  webos = await import("../src/app/webos.ts");
  sensors = await import("../src/app/sensors.ts");
});

beforeEach(() => {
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
