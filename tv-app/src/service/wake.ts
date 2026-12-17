// SPDX-License-Identifier: Apache-2.0

import { createSocket } from "node:dgram";

/** The usual port for Wake-on-LAN. Network adapters do not look at it. */
const PORT = 9;
/** A single packet can get lost, and nobody confirms that it has arrived. */
const REPEATS = 3;
const PAUSE_MS = 150;
const MAX_TARGETS = 16;

/** Sends the wake-up packet to every target. Other apps can call this too, so `targets` can be anything. */
export async function wake(targets: unknown): Promise<void> {
  if (!Array.isArray(targets) || targets.length === 0 || targets.length > MAX_TARGETS) {
    throw new Error("targets has to be a list");
  }
  const packets = targets.map(({ mac, broadcast }: Record<string, unknown>) => ({
    packet: magicPacket(String(mac)),
    broadcast: ipv4(String(broadcast)),
  }));

  const socket = createSocket("udp4");
  try {
    await new Promise<void>((resolve, reject) => {
      socket.once("error", reject);
      socket.bind(0, resolve);
    });
    socket.setBroadcast(true);
    const send = (packet: Buffer, address: string) =>
      new Promise<boolean>((resolve) => {
        socket.send(packet, 0, packet.length, PORT, address, (error) => resolve(!error));
      });
    let sent = false;
    for (let i = 0; i < REPEATS; i++) {
      if (i > 0) await new Promise((resolve) => setTimeout(resolve, PAUSE_MS));
      for (const { packet, broadcast } of packets) {
        // The first address also works through routers that know the network, the second without knowing the network.
        for (const address of [broadcast, "255.255.255.255"]) sent = (await send(packet, address)) || sent;
      }
    }
    if (!sent) throw new Error("the network refused every packet");
  } finally {
    socket.close();
  }
}

/** Six bytes 255, then the hardware address sixteen times. */
export function magicPacket(mac: string): Buffer {
  if (!/^([0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(mac)) throw new Error("not a hardware address");
  const address = Buffer.from(mac.replace(/:/g, ""), "hex");
  return Buffer.concat([Buffer.alloc(6, 0xff), ...Array.from({ length: 16 }, () => address)]);
}

function ipv4(address: string): string {
  const numbers = address.split(".");
  if (numbers.length !== 4 || !numbers.every((n) => /^\d{1,3}$/.test(n) && Number(n) < 256)) {
    throw new Error("not an IPv4 address");
  }
  return address;
}
