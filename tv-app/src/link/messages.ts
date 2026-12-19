// SPDX-License-Identifier: Apache-2.0

// The messages and their binary form. docs/protocol.md has the table.

/** What the TV tells the PC. */
export type TvMessage =
  /**
   * Relative movement of the pointer in pixels, to the right and down. `time` is when the sensors measured it, from
   * `performance.now()`. Only its last 16 bits in ms are sent, so that the PC can play moves back in their rhythm.
   */
  | { type: "move"; dx: number; dy: number; time: number }
  /** The wheel button (OK). */
  | { type: "button"; pressed: boolean }
  /** The wheel button was held without moving. There is no "button" for that press. */
  | { type: "longPress" }
  /** 120 is one notch, positive is away from the user. */
  | { type: "wheel"; delta: number }
  | { type: "key"; code: number; pressed: boolean }
  | { type: "text"; char: string }
  | { type: "pointerVisible"; visible: boolean }
  | { type: "shutDownConfirmed" };

/** What the PC tells the TV. The display of the PC is off, or its screensaver runs, after "displayOff". */
export type PcMessage = "confirmShutDown" | "toggleKeyboard" | "displayOn" | "displayOff";

export type Frame<M> = "ready" | "ping" | "pong" | { message: M };

/** Every message is padded to this length, so that its length does not tell what it is. */
const BLOCK = 8;

const READY = 0x00;
const PING = 0x01;
const PONG = 0x02;
const DISPLAY = 0x22;

/** Returns `undefined` for a message that cannot be sent: a character that is half of a surrogate pair. */
export function encode(frame: Frame<TvMessage>): Uint8Array | undefined {
  if (typeof frame === "object" && frame.message.type === "text" && !isCharacter(frame.message.char)) return undefined;
  const block = new Uint8Array(BLOCK);
  const view = new DataView(block.buffer);
  if (frame === "ready") block[0] = READY;
  else if (frame === "ping") block[0] = PING;
  else if (frame === "pong") block[0] = PONG;
  else encodeMessage(frame.message, view);
  return block;
}

function encodeMessage(message: TvMessage, view: DataView): void {
  switch (message.type) {
    case "move":
      view.setUint8(0, 0x10);
      view.setInt16(1, int16(message.dx));
      view.setInt16(3, int16(message.dy));
      view.setUint16(5, Math.floor(message.time) & 0xffff);
      break;
    case "button":
      view.setUint8(0, 0x11);
      view.setUint8(1, Number(message.pressed));
      break;
    case "longPress":
      view.setUint8(0, 0x12);
      break;
    case "wheel":
      view.setUint8(0, 0x13);
      view.setInt16(1, int16(message.delta));
      break;
    case "key":
      view.setUint8(0, 0x14);
      view.setUint16(1, clamp(message.code, 0, 0xffff));
      view.setUint8(3, Number(message.pressed));
      break;
    case "text":
      view.setUint8(0, 0x15);
      view.setUint32(1, message.char.codePointAt(0)!);
      break;
    case "pointerVisible":
      view.setUint8(0, 0x16);
      view.setUint8(1, Number(message.visible));
      break;
    case "shutDownConfirmed":
      view.setUint8(0, 0x17);
      break;
  }
}

/** One Unicode scalar value: a whole character, never half of a surrogate pair. */
function isCharacter(text: string): boolean {
  const code = text.codePointAt(0);
  return code !== undefined && text.length === (code > 0xffff ? 2 : 1) && (code < 0xd800 || code > 0xdfff);
}

/** Too much movement becomes as much as fits, instead of wrapping around to the other direction. */
function int16(value: number): number {
  return clamp(value, -0x8000, 0x7fff);
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(Math.round(value) || 0, min), max);
}

/** Throws if the block is not exactly what the PC may send. */
export function decode(block: Uint8Array): Frame<PcMessage> {
  // Only the display message has a field, a truth value.
  const fields = block[0] === DISPLAY ? 2 : 1;
  if (block.length !== BLOCK || block.subarray(fields).some((byte) => byte !== 0) || (block[1] ?? 0) > 1) {
    throw new Error("a message has a wrong length");
  }
  switch (block[0]) {
    case READY:
      return "ready";
    case PING:
      return "ping";
    case PONG:
      return "pong";
    case 0x20:
      return { message: "confirmShutDown" };
    case 0x21:
      return { message: "toggleKeyboard" };
    case DISPLAY:
      return { message: block[1] === 1 ? "displayOn" : "displayOff" };
    default:
      throw new Error("unknown message type");
  }
}
