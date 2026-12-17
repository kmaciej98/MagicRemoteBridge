// SPDX-License-Identifier: Apache-2.0

import type { Quaternion, Sample, Vector } from "./motion.ts";
import { call, type Reply, subscribe, type Subscription } from "./webos.ts";

const SERVICE = "luna://com.webos.service.mrcu/";
const RETRY_MS = 1000;
/** Failures in a row after which the other interface is tried, in case this TV has both, but one of them does not work. */
const SWITCH_AFTER = 5;

interface SensorApi {
  start(onReply: (reply: Reply) => void): Subscription;
  orientation(reply: Reply): Quaternion | undefined;
}

/** webOS TV 24 and later. */
const current: SensorApi = {
  start(onReply) {
    void call(`${SERVICE}sensor2/setSensorInterval`, { interval: 10 });
    return subscribe(`${SERVICE}sensor2/getSensorEventData`, { sensorType: "all", subscribe: true }, onReply);
  },
  orientation: (reply) => quaternion(reply["gameRotationVector"], "x", "y", "z", "w"),
};

/** Everything before. The interval 1 stands for 100 samples per second. */
const older: SensorApi = {
  start: (onReply) => subscribe(`${SERVICE}sensor/getSensorData`, { callbackInterval: 1, subscribe: true }, onReply),
  orientation: (reply) => quaternion(reply["quaternion"], "q0", "q1", "q2", "q3"),
};

/** Reads numbers from fields with the given names. One that is not a number would spoil all movement that follows. */
function numbers(value: unknown, names: string[]): number[] | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const found = names.map((name) => (value as Record<string, unknown>)[name]);
  return found.every((n): n is number => typeof n === "number" && isFinite(n)) ? found : undefined;
}

function quaternion(value: unknown, ...names: string[]): Quaternion | undefined {
  const q = numbers(value, names);
  return q && { x: q[0]!, y: q[1]!, z: q[2]!, w: q[3]! };
}

function vector(value: unknown): Vector | undefined {
  const v = numbers(value, ["x", "y", "z"]);
  return v && { x: v[0]!, y: v[1]!, z: v[2]! };
}

/** What the Luna bus answers when a method does not exist. Other errors can have the same code. */
function isUnknownMethod(reply: Reply): boolean {
  return /unknown method/i.test(String(reply.errorText));
}

/** Delivers what the sensors of the remote measure, as long as it is started. */
export class Sensors {
  private readonly onSample: (sample: Sample) => void;
  private api = current;
  private failures = 0;
  private running = false;
  private subscription: Subscription | undefined;
  private retry: ReturnType<typeof setTimeout> | undefined;

  constructor(onSample: (sample: Sample) => void) {
    this.onSample = onSample;
  }

  set active(active: boolean) {
    if (active === this.running) return;
    this.running = active;
    if (active) this.start();
    else this.stop();
  }

  private start(): void {
    const { api } = this;
    this.subscription = api.start((reply) => {
      const gyroscope = vector(reply["gyroscope"]);
      const orientation = api.orientation(reply);
      if (gyroscope && orientation) {
        this.failures = 0;
        this.onSample({ gyroscope, orientation, time: performance.now() });
      } else if (reply.returnValue === false) {
        this.failed(reply);
      }
    });
  }

  private stop(): void {
    clearTimeout(this.retry);
    this.subscription?.cancel();
    this.subscription = undefined;
  }

  private failed(reply: Reply): void {
    this.stop();
    this.failures += 1;
    if (isUnknownMethod(reply) || this.failures >= SWITCH_AFTER) {
      this.api = this.api === current ? older : current;
      this.failures = 0;
      // A missing method will not appear later. Otherwise the remote is not ready right after it was picked up.
      if (isUnknownMethod(reply) && this.api === older) return this.start();
    }
    this.retry = setTimeout(() => this.start(), RETRY_MS);
  }
}
