// SPDX-License-Identifier: Apache-2.0

// Turns the sensors of the remote into movement of the cursor. Only arithmetic, so that it can be tested without a TV.
//
// The remote is seen as a laser pointer: what counts is how the direction it points in moves to the right and up, as
// the user sees it. Rotation around its long axis does not move that direction. How far the remote is rolled in the hand
// only decides which of its axes are "right" and "up" at the moment.

export interface Vector {
  x: number;
  y: number;
  z: number;
}

export interface Quaternion extends Vector {
  w: number;
}

export interface Sample {
  /** Angular velocity in rad/s around the axes of the remote: x to the right, y forward, z up. */
  gyroscope: Vector;
  /** Rotation from the axes of the remote to a frame whose z axis points up. */
  orientation: Quaternion;
  /** When the sample arrived, in ms. */
  time: number;
}

export interface Movement {
  /** Whole pixels to the right and down. */
  dx: number;
  dy: number;
}

const DEGREE = Math.PI / 180;

/** Everything that decides how the pointer feels. Angles in rad, speeds in rad/s. */
export const TUNING = {
  /** Pixels per rad at `normalSpeed`: a turn of 25 degrees crosses a desktop that is 1920 pixels wide. */
  gain: 1920 / (25 * DEGREE),
  normalSpeed: 40 * DEGREE,
  /** How much faster the cursor gets with the speed of the hand: 0 would be the same gain at any speed. */
  acceleration: 0.35,
  /** Limits of the gain, relative to `gain`: precise when slow, not wild when fast. */
  minGain: 0.35,
  maxGain: 1.8,

  /** Below the first speed the hand rests, above the second it moves. Between them the movement fades. */
  restSpeed: 0.4 * DEGREE,
  movingSpeed: 3 * DEGREE,

  /** Low-pass filter in Hz. It takes the tremor out of slow movement and opens with speed, so fast movement has no lag. */
  minCutoff: 2.5,
  cutoffPerSpeed: 12,

  /** How long a pressed button or a turned wheel shakes the remote, in ms. */
  shakeTime: 200,
  /** Movement during that time that is too far for a shake. */
  shakeAngle: 1.2 * DEGREE,

  /** Time between two samples in ms, as ordered from the TV, and what is still believed. */
  interval: 10,
  minInterval: 4,
  maxInterval: 40,
  /** Share of a new measurement in the estimated interval. Samples arrive unevenly, but are taken evenly. */
  intervalShare: 0.05,
  /** After a longer pause the movement starts anew. */
  pause: 250,
};

export class Motion {
  private readonly tuning: typeof TUNING;
  private interval: number;
  private lastTime: number | undefined;
  private shakeUntil = -Infinity;
  /** Where the "up" of the user is across the remote: its x and z part, with length 1. */
  private up = { x: 0, z: 1 };
  private velocity = { right: 0, up: 0 };
  /** Movement that was held back because it looked like a shake, in rad. */
  private held = { right: 0, up: 0 };
  /** Parts of pixels that have not been moved yet. */
  private rest = { x: 0, y: 0 };

  constructor(tuning = TUNING) {
    this.tuning = tuning;
    this.interval = tuning.interval;
  }

  /** A button was pressed or released, or the wheel was turned. */
  shake(time: number): void {
    // A shake that follows another one adds to it. Otherwise every press would allow another bit of movement to be held back.
    if (time >= this.shakeUntil) this.held = { right: 0, up: 0 };
    this.shakeUntil = time + this.tuning.shakeTime;
  }

  update(sample: Sample): Movement {
    const { tuning } = this;
    this.measureInterval(sample.time);
    const seconds = this.interval / 1000;

    this.filter(this.pointingVelocity(sample), seconds);
    const speed = Math.hypot(this.velocity.right, this.velocity.up);
    const moving = smoothStep(tuning.restSpeed, tuning.movingSpeed, speed);
    const right = this.velocity.right * moving * seconds;
    const up = this.velocity.up * moving * seconds;
    if (this.isShake(right, up, sample.time)) return { dx: 0, dy: 0 };

    const factor = Math.pow(speed / tuning.normalSpeed, tuning.acceleration);
    const gain = tuning.gain * clamp(factor, tuning.minGain, tuning.maxGain);
    const x = this.rest.x + right * gain;
    const y = this.rest.y - up * gain;
    // "+ 0" because a negative zero is of no use to anybody.
    const dx = Math.trunc(x) + 0;
    const dy = Math.trunc(y) + 0;
    this.rest = { x: x - dx, y: y - dy };
    return { dx, dy };
  }

  private measureInterval(time: number): void {
    const { tuning } = this;
    const elapsed = this.lastTime === undefined ? Infinity : time - this.lastTime;
    this.lastTime = time;
    if (elapsed > tuning.pause) {
      this.velocity = { right: 0, up: 0 };
      return;
    }
    this.interval += (elapsed - this.interval) * tuning.intervalShare;
    this.interval = clamp(this.interval, tuning.minInterval, tuning.maxInterval);
  }

  /** How fast the direction the remote points in moves to the right and up. */
  private pointingVelocity({ gyroscope, orientation: q }: Sample): { right: number; up: number } {
    // The vertical of the room, seen from the remote.
    const x = 2 * (q.x * q.z - q.w * q.y);
    const z = 1 - 2 * (q.x * q.x + q.y * q.y);
    const across = Math.hypot(x, z);
    // A remote that points straight up or down has no "right". The last known one is the best guess then.
    if (across > 0.2) this.up = { x: x / across, z: z / across };
    return {
      right: -(gyroscope.x * this.up.x + gyroscope.z * this.up.z),
      up: gyroscope.x * this.up.z - gyroscope.z * this.up.x,
    };
  }

  private filter(target: { right: number; up: number }, seconds: number): void {
    const { tuning, velocity } = this;
    const speed = Math.max(Math.hypot(target.right, target.up), Math.hypot(velocity.right, velocity.up));
    const cutoff = tuning.minCutoff + tuning.cutoffPerSpeed * speed;
    const share = 1 - Math.exp(-2 * Math.PI * cutoff * seconds);
    velocity.right += (target.right - velocity.right) * share;
    velocity.up += (target.up - velocity.up) * share;
  }

  private isShake(right: number, up: number, time: number): boolean {
    if (time >= this.shakeUntil) return false;
    this.held.right += right;
    this.held.up += up;
    if (Math.hypot(this.held.right, this.held.up) < this.tuning.shakeAngle) return true;
    // Too far for a shake: the user is moving the cursor on purpose.
    this.shakeUntil = -Infinity;
    return false;
  }
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/** 0 up to `from`, 1 from `to` on, and a smooth transition between them. */
function smoothStep(from: number, to: number, value: number): number {
  const t = clamp((value - from) / (to - from), 0, 1);
  return t * t * (3 - 2 * t);
}
