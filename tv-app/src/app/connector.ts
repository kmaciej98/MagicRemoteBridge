// SPDX-License-Identifier: Apache-2.0

import { type Link, LinkError, type LinkEvents, type PcMessage } from "../link/link.ts";

/** `pairing`: a PC answered, but does not have the same key or the same version. */
export type ConnectionProblem = "unreachable" | "pairing";

export interface ConnectorEvents {
  connected(link: Link): void;
  disconnected(): void;
  /** No address worked. Called after every attempt. */
  failed(problem: ConnectionProblem): void;
  message(message: PcMessage): void;
}

export type Open = (address: string, events: LinkEvents) => Promise<Link>;

/** Between two rounds through all addresses, and before connecting again after a connection that did not last. */
const DELAYS_MS = [1000, 1000, 2000, 3000, 5000];
/** A connection that lasted this long was fine, so the next one is tried at once when it ends. */
const LASTING_MS = 10000;
const LAST_ADDRESS = "lastAddress";

/** Keeps a connection to the PC for as long as it is started. */
export class Connector {
  private readonly addresses: string[];
  private readonly open: Open;
  private readonly events: ConnectorEvents;
  /** Changes with every start and stop, so that what belongs to an earlier one can be told apart. */
  private run = 0;
  private running = false;
  private link: Link | undefined;
  private readonly now: () => number;
  private connectedAt = 0;
  /** Connections in a row that ended soon after they were made. */
  private shortLinks = 0;

  /** `now` gives the time in ms. */
  constructor(addresses: string[], open: Open, events: ConnectorEvents, now = () => performance.now()) {
    this.addresses = addresses;
    this.open = open;
    this.events = events;
    this.now = now;
  }

  start(): void {
    if (this.running) return;
    this.running = true;
    void this.connect(++this.run, 0);
  }

  stop(): void {
    this.running = false;
    this.run++;
    this.link?.close();
  }

  private async connect(run: number, waitMs: number): Promise<void> {
    for (let round = 0; ; round++) {
      if (waitMs > 0) await sleep(waitMs);
      if (run !== this.run) return;
      let problem: ConnectionProblem = "unreachable";
      for (const address of this.ordered()) {
        try {
          await this.connectTo(address, run);
          return;
        } catch (error) {
          if (run !== this.run) return;
          // Anything else, such as a port that the browser refuses, is just as much a failed attempt.
          if (error instanceof LinkError && error.reason !== "lost") problem = "pairing";
        }
      }
      this.events.failed(problem);
      waitMs = delay(round);
    }
  }

  private async connectTo(address: string, run: number): Promise<void> {
    let state: "new" | "announced" | "closed" = "new";
    const link = await this.open(address, {
      message: (message) => this.events.message(message),
      closed: () => {
        const wasAnnounced = state === "announced";
        state = "closed";
        if (wasAnnounced) this.lost(run);
      },
    });
    // `state` changes in the callback above, which the compiler does not see.
    if ((state as string) === "closed") throw new LinkError("lost");
    if (run !== this.run) {
      link.close();
      return;
    }
    state = "announced";
    this.link = link;
    this.connectedAt = this.now();
    remember(address);
    this.events.connected(link);
  }

  private lost(run: number): void {
    this.link = undefined;
    this.events.disconnected();
    // A PC that accepts the connection and drops it again must not be asked as fast as the network allows.
    const lasted = this.now() - this.connectedAt >= LASTING_MS;
    this.shortLinks = lasted ? 0 : this.shortLinks + 1;
    if (run === this.run) void this.connect(run, lasted ? 0 : delay(this.shortLinks - 1));
  }

  private ordered(): string[] {
    const last = remembered();
    return this.addresses.filter((a) => a === last).concat(this.addresses.filter((a) => a !== last));
  }
}

// The storage may be full or switched off, and nothing depends on it but the order of the addresses.
function remember(address: string): void {
  try {
    localStorage.setItem(LAST_ADDRESS, address);
  } catch {
    // See above.
  }
}

function remembered(): string | null {
  try {
    return localStorage.getItem(LAST_ADDRESS);
  } catch {
    return null;
  }
}

function delay(attempt: number): number {
  return DELAYS_MS[Math.min(attempt, DELAYS_MS.length - 1)] ?? 0;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
