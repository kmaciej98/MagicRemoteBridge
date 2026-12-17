// SPDX-License-Identifier: Apache-2.0

import type { State } from "./backend";

type Job = () => Promise<State>;

/**
 * Saves changes one after another while the user keeps changing things. Only the newest change of each kind waits, and
 * the program's answer is shown only when nothing newer is on its way: a slider must not jump back.
 */
export class SaveQueue {
  private readonly waiting = new Map<string, Job>();
  private running = false;

  constructor(
    private readonly saved: (state: State) => void,
    private readonly failed: (error: unknown) => void,
  ) {}

  add(kind: string, job: Job) {
    this.waiting.set(kind, job);
    if (!this.running) void this.run();
  }

  private async run() {
    this.running = true;
    let newest: State | null = null;
    for (;;) {
      const next = this.waiting.entries().next();
      if (next.done) break;
      const [kind, job] = next.value;
      this.waiting.delete(kind);
      try {
        newest = await job();
      } catch (error) {
        newest = null;
        this.failed(error);
      }
    }
    this.running = false;
    if (newest) this.saved(newest);
  }
}
