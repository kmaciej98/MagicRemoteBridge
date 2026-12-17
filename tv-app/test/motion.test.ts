// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { test } from "node:test";
import { Motion, type Movement, type Quaternion, type Vector } from "../src/app/motion.ts";

const DEGREE = Math.PI / 180;
const LEVEL: Quaternion = { x: 0, y: 0, z: 0, w: 1 };

function multiply(a: Quaternion, b: Quaternion): Quaternion {
  return {
    x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
    y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
    z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
    w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
  };
}

function around(axis: "x" | "y" | "z", degrees: number): Quaternion {
  const half = (degrees * DEGREE) / 2;
  return { x: 0, y: 0, z: 0, w: Math.cos(half), [axis]: Math.sin(half) };
}

/** A vector of the room, seen from a remote with this orientation. */
function seenFrom(q: Quaternion, v: Vector): Vector {
  const r = multiply(multiply({ x: -q.x, y: -q.y, z: -q.z, w: q.w }, { ...v, w: 0 }), q);
  return { x: r.x, y: r.y, z: r.z };
}

interface Options {
  motion?: Motion;
  orientation?: Quaternion;
  start?: number;
  arrival?: (n: number) => number;
}

/** Feeds `seconds` of samples and returns the sum of the movements. */
function run(gyroscope: (seconds: number) => Vector, seconds: number, options: Options = {}): Movement {
  const { motion = new Motion(), orientation = LEVEL, start = 0, arrival = (n: number) => n * 10 } = options;
  const sum = { dx: 0, dy: 0 };
  for (let n = 0; n < seconds * 100; n++) {
    const { dx, dy } = motion.update({ gyroscope: gyroscope(n / 100), orientation, time: start + arrival(n) });
    assert.ok(Number.isInteger(dx) && Number.isInteger(dy));
    sum.dx += dx;
    sum.dy += dy;
  }
  return sum;
}

const turn = (x: number, z: number) => () => ({ x: x * DEGREE, y: 0, z: z * DEGREE });

test("the cursor follows the remote", () => {
  const right = run(turn(0, -30), 0.5);
  assert.ok(right.dx > 500 && Math.abs(right.dy) < 5);
  const left = run(turn(0, 30), 0.5);
  assert.ok(left.dx < -500 && Math.abs(left.dy) < 5);
  const up = run(turn(30, 0), 0.5);
  assert.ok(up.dy < -500 && Math.abs(up.dx) < 5);
  const down = run(turn(-30, 0), 0.5);
  assert.ok(down.dy > 500 && Math.abs(down.dx) < 5);
});

test("a comfortable turn of 25 degrees crosses the desktop", () => {
  // Speeds up and slows down like a hand, for 0.7 s.
  const duration = 0.7;
  const peak = (25 * 2) / duration;
  const { dx } = run((t) => turn(0, -peak * Math.sin((Math.PI * t) / duration) ** 2)(), duration);
  assert.ok(dx > 1650 && dx < 2400, `${dx} pixels`);
});

test("the direction does not depend on how the remote is held", () => {
  for (const pitch of [-30, 0, 40]) {
    const pointing = multiply(around("z", 70), around("x", pitch));
    const expected = run(() => seenFrom(pointing, { x: 0, y: 0, z: -0.8 }), 0.3, { orientation: pointing });
    assert.ok(expected.dx > 200 && Math.abs(expected.dy) < expected.dx / 50);
    for (const roll of [-120, -45, 20, 90, 180]) {
      const orientation = multiply(pointing, around("y", roll));
      const actual = run(() => seenFrom(orientation, { x: 0, y: 0, z: -0.8 }), 0.3, { orientation });
      assert.ok(Math.abs(actual.dx - expected.dx) <= 2, `pitch ${pitch}, roll ${roll}`);
      assert.ok(Math.abs(actual.dy - expected.dy) <= 2, `pitch ${pitch}, roll ${roll}`);
    }
  }
});

test("rolling the remote does not move the cursor", () => {
  assert.deepEqual(run(() => ({ x: 0, y: 3, z: 0 }), 0.5), { dx: 0, dy: 0 });
});

test("a resting hand does not move the cursor", () => {
  // Tremor of 9 Hz and an error of the sensor.
  const { dx, dy } = run(
    (t) => ({ x: (0.8 * Math.sin(57 * t) + 0.1) * DEGREE, y: 0, z: (0.8 * Math.cos(55 * t) - 0.1) * DEGREE }),
    30,
  );
  assert.ok(Math.abs(dx) <= 1 && Math.abs(dy) <= 1, `${dx}, ${dy}`);
});

test("slow movement is precise but not lost", () => {
  const distance = (speed: number) => run(turn(0, -speed), 1).dx;
  assert.ok(distance(1) > 2 && distance(1) < 20, `${distance(1)}`);
  // Without a step anywhere: a little more speed never changes much.
  for (let speed = 0.2; speed < 6; speed += 0.1) {
    const [slower, faster] = [distance(speed), distance(speed + 0.1)];
    assert.ok(faster >= slower && faster - slower < 25, `${speed}: ${slower} ${faster}`);
  }
});

test("a quick flick goes further than the same angle turned slowly", () => {
  const quick = run(turn(0, -200), 0.1).dx;
  const slow = run(turn(0, -10), 2).dx;
  assert.ok(quick > slow * 1.5, `${quick} ${slow}`);
});

test("the cursor stops soon after the hand", () => {
  const motion = new Motion();
  run(turn(0, -60), 0.5, { motion });
  const after = run(turn(0, 0), 1, { motion, start: 500 });
  assert.ok(after.dx < 120, `${after.dx}`);
  assert.equal(run(turn(0, 0), 1, { motion, start: 1500 }).dx, 0);
});

test("pressing a button does not move the cursor", () => {
  const motion = new Motion();
  run(turn(0, 0), 0.5, { motion });
  motion.shake(500);
  const jolt = (t: number) => turn(8 * Math.sin(30 * t), 8 * Math.cos(30 * t))();
  assert.deepEqual(run(jolt, 0.2, { motion, start: 500 }), { dx: 0, dy: 0 });
});

test("deliberate movement goes on while a button is pressed", () => {
  const still = run(turn(0, -60), 0.3).dx;
  const motion = new Motion();
  motion.shake(0);
  const moved = run(turn(0, -60), 0.3, { motion }).dx;
  assert.ok(moved > still * 0.7, `${moved} of ${still}`);
});

test("buttons pressed again and again do not stop deliberate movement", () => {
  const motion = new Motion();
  const sum = { dx: 0 };
  // A key that repeats every 50 ms, while the hand turns at a speed that moves the cursor.
  for (let n = 0; n < 100; n++) {
    if (n % 5 === 0) motion.shake(n * 10);
    sum.dx += motion.update({ gyroscope: { x: 0, y: 0, z: -20 * DEGREE }, orientation: LEVEL, time: n * 10 }).dx;
  }
  assert.ok(sum.dx > 300, `${sum.dx}`);
});

test("uneven arrival of the samples does not change the distance", () => {
  const even = run(turn(0, -30), 2).dx;
  const uneven = run(turn(0, -30), 2, { arrival: (n) => Math.floor(n / 4) * 40 }).dx;
  assert.ok(Math.abs(uneven - even) < even * 0.1, `${uneven} instead of ${even}`);
  // Half as many samples, each of which stands for twice the time.
  const sparse = run(turn(0, -30), 2, { arrival: (n) => n * 20 }).dx;
  assert.ok(sparse > even * 1.7, `${sparse} for ${even}`);
});
