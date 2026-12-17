// SPDX-License-Identifier: Apache-2.0

// One encrypted connection to the PC. docs/protocol.md describes it.

import { type Bytes, type Cipher, startHandshake } from "./crypto.ts";
import { decode, encode, type Frame, type PcMessage, type TvMessage } from "./messages.ts";

export type { PcMessage, TvMessage } from "./messages.ts";

/**
 * - `unknownKey`, `otherVersion`: the PC says so. Nobody can check that, so it is only good for choosing a text.
 * - `notTrusted`: the other side does not have the pairing key, or somebody changed the messages.
 * - `lost`: everything else, from a cable that was pulled to a PC that was shut down.
 */
export type CloseReason = "unknownKey" | "otherVersion" | "notTrusted" | "lost";

export class LinkError extends Error {
  readonly reason: CloseReason;

  constructor(reason: CloseReason) {
    super(reason);
    this.reason = reason;
  }
}

export interface Link {
  send(message: TvMessage): void;
  /** Whether the network takes less than what is sent. Movements should wait then, instead of arriving late. */
  readonly congested: boolean;
  close(): void;
}

export interface LinkEvents {
  message(message: PcMessage): void;
  /** Called once after the connection was made, whoever ended it. */
  closed(reason: CloseReason): void;
}

/** No valid message is longer. */
const MAX_MESSAGE = 128;
/** A peer that sends faster than messages can be decrypted would fill the memory. */
const MAX_WAITING = 256;
/** About ten messages that have not left the TV. */
const CONGESTED_BYTES = 256;

const CHECK_INTERVAL_MS = 1000;
const PING_AFTER_MS = 4000;
const DEAD_AFTER_MS = 12000;

/** Connects and checks that the PC has the pairing key. Rejects with a `LinkError`. */
export function connect(url: string, pairingKey: Bytes, events: LinkEvents, timeoutMs: number): Promise<Link> {
  const session = new Session(new WebSocket(url), events);
  const timeout = setTimeout(() => session.end("lost"), timeoutMs);
  return session.start(pairingKey).then(
    () => {
      clearTimeout(timeout);
      return session;
    },
    () => {
      clearTimeout(timeout);
      throw new LinkError(session.end("lost"));
    },
  );
}

class Session implements Link {
  private readonly socket: WebSocket;
  private readonly events: LinkEvents;
  private readonly opened: Promise<void>;
  private readonly waiting: Bytes[] = [];
  private wake: (() => void) | undefined;
  private ended: CloseReason | undefined;
  private cipher: Cipher | undefined;
  private sending: Promise<void> = Promise.resolve();
  private lastHeard = 0;
  /** Measured with `performance.now()`, which does not jump when the clock of the TV is set. */
  private lastPing = 0;
  private timer: ReturnType<typeof setInterval> | undefined;

  constructor(socket: WebSocket, events: LinkEvents) {
    this.socket = socket;
    this.events = events;
    socket.binaryType = "arraybuffer";
    this.opened = new Promise((resolve) => {
      socket.onopen = () => resolve();
    });
    socket.onmessage = ({ data }) => this.arrived(data);
    socket.onclose = ({ code }) => this.end(code === 4001 ? "unknownKey" : code === 4002 ? "otherVersion" : "lost");
  }

  async start(pairingKey: Bytes): Promise<void> {
    const handshake = await startHandshake(pairingKey);
    await Promise.race([this.opened, this.untilEnd()]);
    if (this.ended) throw new LinkError(this.ended);
    this.socket.send(handshake.hello);

    const serverHello = await this.next();
    const proof = await this.next();
    try {
      const keys = await handshake.finish(serverHello);
      if (decode(await keys.server.open(proof)) !== "ready") throw new Error("not a proof");
      this.cipher = keys.client;
      this.sendFrame("ready");
      // If the time ran out meanwhile, the caller was already told that there is no connection.
      if (this.ended) throw new LinkError(this.ended);
      void this.receive(keys.server);
    } catch (error) {
      this.end("notTrusted");
      throw error;
    }
    this.lastHeard = performance.now();
    this.timer = setInterval(() => this.checkLife(), CHECK_INTERVAL_MS);
  }

  send(message: TvMessage): void {
    this.sendFrame({ message });
  }

  get congested(): boolean {
    return this.socket.bufferedAmount > CONGESTED_BYTES;
  }

  close(): void {
    this.end("lost");
  }

  /** Returns why the connection has really ended, which is the first reason that was given. */
  end(reason: CloseReason): CloseReason {
    if (this.ended) return this.ended;
    this.ended = reason;
    clearInterval(this.timer);
    this.waiting.length = 0;
    this.socket.close();
    this.wake?.();
    // Before that, `connect` tells the caller by rejecting.
    if (this.timer !== undefined) this.events.closed(reason);
    return reason;
  }

  private sendFrame(frame: Frame<TvMessage>): void {
    const block = encode(frame);
    if (this.ended || !this.cipher || !block) return;
    const sealed = this.cipher.seal(block);
    // Encryption runs in the background and could finish in another order.
    this.sending = this.sending
      .then(() => sealed)
      .then((bytes) => {
        if (!this.ended) this.socket.send(bytes);
      })
      .catch(() => void this.end("lost"));
  }

  private async receive(cipher: Cipher): Promise<void> {
    for (;;) {
      let frame: Frame<PcMessage>;
      try {
        frame = decode(await cipher.open(await this.next()));
        if (frame === "ready") throw new Error("the handshake was already finished");
      } catch {
        this.end("notTrusted");
        return;
      }
      if (this.ended) return;
      this.lastHeard = performance.now();
      if (frame === "ping") this.sendFrame("pong");
      else if (frame !== "pong") this.events.message(frame.message);
    }
  }

  private arrived(data: unknown): void {
    if (!(data instanceof ArrayBuffer) || data.byteLength > MAX_MESSAGE || this.waiting.length === MAX_WAITING) {
      this.end("notTrusted");
      return;
    }
    if (this.ended) return;
    this.waiting.push(new Uint8Array(data));
    this.wake?.();
  }

  /** Waits for the next message. Throws when the connection has ended. */
  private async next(): Promise<Bytes> {
    for (;;) {
      if (this.ended) throw new LinkError(this.ended);
      const message = this.waiting.shift();
      if (message) return message;
      await new Promise<void>((resolve) => {
        this.wake = resolve;
      });
    }
  }

  private untilEnd(): Promise<void> {
    return new Promise((resolve) => {
      this.wake = resolve;
    });
  }

  private checkLife(): void {
    const now = performance.now();
    const silence = now - this.lastHeard;
    if (silence >= DEAD_AFTER_MS) this.end("lost");
    else if (silence >= PING_AFTER_MS && now - this.lastPing >= PING_AFTER_MS) {
      this.lastPing = now;
      this.sendFrame("ping");
    }
  }
}
