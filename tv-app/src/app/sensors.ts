// SPDX-License-Identifier: Apache-2.0

import type { Quaternion, Sample, Vector } from "./motion.ts";
import { call, type Reply, subscribe, type Subscription } from "./webos.ts";

const SERVICE = "luna://com.webos.service.mrcu/";
const RETRY_MS = 1000;
/** What the Luna bus answers if a method does not exist. */
const UNKNOWN_METHOD = -1;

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
  orientation: (reply) => reply["gameRotationVector"] as Quaternion | undefined,
};

/** Everything before. The interval 1 stands for 100 samples per second. */
const older: SensorApi = {
  start: (onReply) => subscribe(`${SERVICE}sensor/getSensorData`, { callbackInterval: 1, subscribe: true }, onReply),
  orientation(reply) {
    const q = reply["quaternion"] as { q0: number; q1: number; q2: number; q3: number } | undefined;
    return q && { x: q.q0, y: q.q1, z: q.q2, w: q.q3 };
  },
};

/** Delivers what the sensors of the remote measure, as long as it is started. */
export class Sensors {
  private readonly onSample: (sample: Sample) => void;
  private api = current;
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
      const gyroscope = reply["gyroscope"] as Vector | undefined;
      const orientation = api.orientation(reply);
      if (gyroscope && orientation) this.onSample({ gyroscope, orientation, time: performance.now() });
      else if (reply.returnValue === false) this.failed(Number(reply.errorCode));
    });
  }

  private stop(): void {
    clearTimeout(this.retry);
    this.subscription?.cancel();
    this.subscription = undefined;
  }

  private failed(error: number): void {
    this.stop();
    if (error === UNKNOWN_METHOD && this.api === current) {
      this.api = older;
      this.start();
    } else {
      // The remote is not ready right after it was picked up.
      this.retry = setTimeout(() => this.start(), RETRY_MS);
    }
  }
}
