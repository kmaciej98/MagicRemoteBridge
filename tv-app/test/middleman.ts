// SPDX-License-Identifier: Apache-2.0

import { once } from "node:events";
import { type AddressInfo, connect, createServer, type Socket } from "node:net";

export type Direction = "toPc" | "toTv";

/** A WebSocket message, already unmasked. `number` counts from 0 in each direction. */
export interface Message {
  direction: Direction;
  number: number;
  opcode: number;
  payload: Buffer;
}

/** Returns what is sent on instead of a message. */
export type Change = (message: Message) => Pick<Message, "opcode" | "payload">[];

/** An attacker in the network: passes a connection on and can change every message. */
export async function startMiddleman(pcPort: number, change: Change): Promise<{ port: number; stop(): void }> {
  const sockets: Socket[] = [];
  const server = createServer((tv) => {
    const pc = connect(pcPort, "127.0.0.1");
    sockets.push(tv, pc);
    passOn(tv, pc, "toPc", change);
    passOn(pc, tv, "toTv", change);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    port: (server.address() as AddressInfo).port,
    stop() {
      server.close();
      sockets.forEach((socket) => socket.destroy());
    },
  };
}

function passOn(from: Socket, to: Socket, direction: Direction, change: Change): void {
  let buffer: Buffer = Buffer.alloc(0);
  let upgraded = false;
  let number = 0;
  from.on("data", (data: Buffer) => {
    buffer = Buffer.concat([buffer, data]);
    if (!upgraded) {
      const end = buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      to.write(buffer.subarray(0, end + 4));
      buffer = buffer.subarray(end + 4);
      upgraded = true;
    }
    for (;;) {
      const frame = takeFrame(buffer);
      if (!frame) return;
      buffer = frame.rest;
      // Control messages are no part of the protocol.
      const sent = frame.opcode >= 8 ? [frame] : change({ direction, number: number++, ...frame });
      for (const { opcode, payload } of sent) to.write(frameBytes(opcode, payload, direction === "toPc"));
    }
  });
  from.on("close", () => to.end());
  from.on("error", () => to.destroy());
}

/** Only for short messages that are not fragmented. This protocol has no others. */
function takeFrame(buffer: Buffer): { opcode: number; payload: Buffer; rest: Buffer } | undefined {
  if (buffer.length < 2) return undefined;
  const length = buffer[1]! & 0x7f;
  const masked = (buffer[1]! & 0x80) !== 0;
  const start = masked ? 6 : 2;
  if (buffer.length < start + length) return undefined;
  const payload = Buffer.from(buffer.subarray(start, start + length));
  if (masked) payload.forEach((byte, i) => (payload[i] = byte ^ buffer[2 + (i % 4)]!));
  return { opcode: buffer[0]! & 0x0f, payload, rest: buffer.subarray(start + length) };
}

function frameBytes(opcode: number, payload: Buffer, masked: boolean): Buffer {
  const length = payload.length < 126 ? [payload.length] : [126, payload.length >> 8, payload.length & 0xff];
  const header = [0x80 | opcode, length[0]! | (masked ? 0x80 : 0), ...length.slice(1)];
  return Buffer.concat([Buffer.from(header), Buffer.alloc(masked ? 4 : 0), payload]);
}
