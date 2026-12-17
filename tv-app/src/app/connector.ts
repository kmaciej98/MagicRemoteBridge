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

/** Between two rounds through all addresses. The last one is repeated. */
const DELAYS_MS = [1000, 1000, 2000, 3000, 5000];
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

  constructor(addresses: string[], open: Open, events: ConnectorEvents) {
    this.addresses = addresses;
    this.open = open;
    this.events = events;
  }

  start(): void {
    if (this.running) return;
    this.running = true;
    void this.connect(++this.run);
  }

  stop(): void {
    this.running = false;
    this.run++;
    this.link?.close();
  }

  private async connect(run: number): Promise<void> {
    for (let round = 0; ; round++) {
      let problem: ConnectionProblem = "unreachable";
      for (const address of this.ordered()) {
        try {
          await this.connectTo(address, run);
          return;
        } catch (error) {
          if (run !== this.run) return;
          if (!(error instanceof LinkError)) throw error;
          if (error.reason !== "lost") problem = "pairing";
        }
      }
      this.events.failed(problem);
      await sleep(DELAYS_MS[Math.min(round, DELAYS_MS.length - 1)] ?? 0);
      if (run !== this.run) return;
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
    remember(address);
    this.events.connected(link);
  }

  private lost(run: number): void {
    this.link = undefined;
    this.events.disconnected();
    if (run === this.run) void this.connect(run);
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

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
