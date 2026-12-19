// SPDX-License-Identifier: Apache-2.0

// Lets the link module of the TV, compiled like for the TV, talk to the one of the PC (crates/link/examples/interop_server.rs).
// Needs cargo.

import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { EventEmitter, once } from "node:events";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { after, before, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";
// @ts-expect-error The build script is plain JavaScript.
import { APP_TARGET } from "../scripts/build.mjs";
import type * as LinkModule from "../src/link/link.ts";
import { type Change, startMiddleman } from "./middleman.ts";

const ASK_CONFIRM_SHUT_DOWN = 60001;
const ASK_TOGGLE_KEYBOARD = 60002;
const ASK_CLOSE = 60003;
const ASK_DISPLAY_OFF = 60004;
const ASK_DISPLAY_ON = 60005;
const TIMEOUT_MS = 5000;

let link: typeof LinkModule;
let server: ChildProcess;
let port: number;
let key: Uint8Array<ArrayBuffer>;
const compiled = mkdtempSync(join(tmpdir(), "mrb-interop-"));

/** What the server has printed and no test has asked for yet. */
const lines: string[] = [];
const printed = new EventEmitter().setMaxListeners(0);

before(async () => {
  const outfile = join(compiled, "link.mjs");
  await build({
    entryPoints: [fileURLToPath(new URL("../src/link/link.ts", import.meta.url))],
    outfile,
    bundle: true,
    format: "esm",
    target: APP_TARGET as string,
  });
  link = (await import(pathToFileURL(outfile).href)) as typeof LinkModule;

  const ownCargo = join(homedir(), ".cargo", "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
  server = spawn(existsSync(ownCargo) ? ownCargo : "cargo", ["run", "--quiet", "-p", "mrb-link", "--example", "interop_server"], {
    cwd: fileURLToPath(new URL("../..", import.meta.url)),
    stdio: ["pipe", "pipe", "inherit"],
  });
  createInterface({ input: server.stdout! }).on("line", (line) => {
    lines.push(line);
    printed.emit("line");
  });
  const [, listeningPort, hex] = (await line(/^listening /)).split(" ");
  port = Number(listeningPort);
  key = new Uint8Array(Buffer.from(hex!, "hex"));
});

after(() => {
  server.stdin!.end();
  rmSync(compiled, { recursive: true });
});

/** Waits for a line of the server and takes it out of the list. */
async function line(pattern: RegExp): Promise<string> {
  for (;;) {
    const index = lines.findIndex((l) => pattern.test(l));
    if (index >= 0) return lines.splice(index, 1)[0]!;
    await once(printed, "line");
  }
}

interface Connection {
  link: LinkModule.Link;
  /** The number the server gives to the connection. */
  id: string;
  messages: LinkModule.PcMessage[];
  closed: Promise<LinkModule.CloseReason>;
  /** Makes the server send something, and waits for it. */
  ask(code: number): Promise<LinkModule.PcMessage>;
}

async function connect(to = port): Promise<Connection> {
  const messages: LinkModule.PcMessage[] = [];
  let close = (_: LinkModule.CloseReason): void => {};
  let messageArrived = (): void => {};
  const closed = new Promise<LinkModule.CloseReason>((resolve) => (close = resolve));
  const events = {
    message(message: LinkModule.PcMessage) {
      messages.push(message);
      messageArrived();
    },
    closed: (reason: LinkModule.CloseReason) => close(reason),
  };
  const connection = await link.connect(`ws://127.0.0.1:${to}/`, key, events, TIMEOUT_MS);
  const id = (await line(/^\d+ connected$/)).split(" ")[0]!;
  return {
    link: connection,
    id,
    messages,
    closed,
    async ask(code) {
      const arrived = new Promise<void>((resolve) => (messageArrived = resolve));
      connection.send({ type: "key", code, pressed: true });
      await arrived;
      return messages.at(-1)!;
    },
  };
}

/** Closes the connection and waits until the server has noticed, so that its message does not confuse a later test. */
async function close({ link, id }: Connection): Promise<string> {
  link.close();
  return line(new RegExp(`^${id} ended`));
}

function rejectsWith(reason: LinkModule.CloseReason): (error: unknown) => boolean {
  return (error) => {
    assert.equal((error as LinkModule.LinkError).reason, reason);
    return true;
  };
}

const ignore: LinkModule.LinkEvents = { message() {}, closed() {} };

test("every message arrives as it was sent, in both directions", async () => {
  const connection = await connect();
  const messages: [LinkModule.TvMessage, string][] = [
    [{ type: "move", dx: -32768, dy: 32767, time: 65535 }, "Move { dx: -32768, dy: 32767, time: 65535 }"],
    [{ type: "move", dx: 3, dy: -4, time: 65536 + 77.5 }, "Move { dx: 3, dy: -4, time: 77 }"],
    [{ type: "button", pressed: true }, "Button { pressed: true }"],
    [{ type: "button", pressed: false }, "Button { pressed: false }"],
    [{ type: "longPress" }, "LongPress"],
    [{ type: "wheel", delta: -120 }, "Wheel { delta: -120 }"],
    [{ type: "key", code: 461, pressed: true }, "Key { code: 461, pressed: true }"],
    [{ type: "key", code: 65535, pressed: false }, "Key { code: 65535, pressed: false }"],
    [{ type: "text", char: "a" }, "Text { ch: 'a' }"],
    [{ type: "text", char: "ż" }, "Text { ch: 'ż' }"],
    [{ type: "text", char: "😀" }, "Text { ch: '😀' }"],
    [{ type: "pointerVisible", visible: true }, "PointerVisible(true)"],
    [{ type: "pointerVisible", visible: false }, "PointerVisible(false)"],
    [{ type: "shutDownConfirmed" }, "ShutDownConfirmed"],
  ];
  for (const [message] of messages) connection.link.send(message);
  for (const [, expected] of messages) {
    assert.equal(await line(new RegExp(`^${connection.id} `)), `${connection.id} ${expected}`);
  }
  assert.equal(await connection.ask(ASK_CONFIRM_SHUT_DOWN), "confirmShutDown");
  assert.equal(await connection.ask(ASK_TOGGLE_KEYBOARD), "toggleKeyboard");
  assert.equal(await connection.ask(ASK_DISPLAY_OFF), "displayOff");
  assert.equal(await connection.ask(ASK_DISPLAY_ON), "displayOn");
  assert.match(await close(connection), /Closed/);
  assert.equal(await connection.closed, "lost");
});

test("a thousand movements stay in order", async () => {
  const connection = await connect();
  for (let dx = 0; dx < 1000; dx++) connection.link.send({ type: "move", dx, dy: 0, time: dx * 10 });
  for (let dx = 0; dx < 1000; dx++) {
    const expected = `${connection.id} Move { dx: ${dx}, dy: 0, time: ${(dx * 10) % 65536} }`;
    assert.equal(await line(new RegExp(`^${connection.id} `)), expected);
  }
  await close(connection);
});

test("many connections, one after the other and at the same time", async () => {
  for (let i = 0; i < 100; i++) {
    const connection = await connect();
    assert.equal(await connection.ask(i % 2 ? ASK_CONFIRM_SHUT_DOWN : ASK_TOGGLE_KEYBOARD), i % 2 ? "confirmShutDown" : "toggleKeyboard");
    await close(connection);
  }
  const connections = await Promise.all(Array.from({ length: 30 }, () => connect()));
  await Promise.all(connections.map((c) => c.ask(ASK_TOGGLE_KEYBOARD)));
  await Promise.all(connections.map(close));
});

test("the TV notices when the PC closes the connection", async () => {
  const connection = await connect();
  connection.link.send({ type: "key", code: ASK_CLOSE, pressed: true });
  assert.equal(await connection.closed, "lost");
  await line(new RegExp(`^${connection.id} ended`));
});

test("a TV with another key is told so", async () => {
  const other = crypto.getRandomValues(new Uint8Array(32));
  await assert.rejects(link.connect(`ws://127.0.0.1:${port}/`, other, ignore, TIMEOUT_MS), rejectsWith("unknownKey"));
  await line(/refused UnknownKey/);
});

test("no PC, and one that does not answer", async () => {
  const silent = createServer(() => {}).listen(0, "127.0.0.1");
  await once(silent, "listening");
  const silentPort = (silent.address() as AddressInfo).port;
  await assert.rejects(link.connect(`ws://127.0.0.1:${silentPort}/`, key, ignore, 500), rejectsWith("lost"));
  silent.close();
  silent.unref();
  await assert.rejects(link.connect(`ws://127.0.0.1:${silentPort}/`, key, ignore, TIMEOUT_MS), rejectsWith("lost"));
});

/** Runs one attack, with messages in both directions if it gets that far. Returns how the TV saw it. */
async function attack(change: Change): Promise<LinkModule.CloseReason> {
  const middleman = await startMiddleman(port, change);
  try {
    const connection = await connect(middleman.port);
    connection.link.send({ type: "longPress" });
    connection.link.send({ type: "key", code: ASK_TOGGLE_KEYBOARD, pressed: true });
    connection.link.send({ type: "key", code: ASK_CONFIRM_SHUT_DOWN, pressed: true });
    const reason = await connection.closed;
    // An attack must never put through a message that was not sent.
    assert.ok(connection.messages.length <= 1);
    return reason;
  } catch (error) {
    if (error instanceof link.LinkError) return error.reason;
    throw error;
  } finally {
    middleman.stop();
  }
}

/** Changes the message with this number, counted from the hello, in one direction. */
const on =
  (direction: "toPc" | "toTv", number: number, change: (payload: Buffer) => Buffer[]): Change =>
  (message) =>
    message.direction === direction && message.number === number
      ? change(message.payload).map((payload) => ({ opcode: message.opcode, payload }))
      : [message];

function flip(position: number): (payload: Buffer) => Buffer[] {
  return (payload) => {
    payload[position]! ^= 1;
    return [payload];
  };
}

test("a changed handshake never leads to a connection", async () => {
  // Magic, version, key id, public key.
  for (const position of [0, 3, 4, 11, 12, 40, 76]) {
    const reason = await attack(on("toPc", 0, flip(position)));
    assert.notEqual(await line(/^\d+ refused/), "");
    assert.equal(reason, position === 3 ? "otherVersion" : position === 4 || position === 11 ? "unknownKey" : "lost");
  }
  for (const position of [0, 3, 4, 30, 68]) {
    assert.equal(await attack(on("toTv", 0, flip(position))), "notTrusted");
    await line(/^\d+ refused/);
  }
});

test("a man in the middle with keys of his own gets nowhere", async () => {
  const pair = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"]);
  const point = Buffer.from(await crypto.subtle.exportKey("raw", pair.publicKey));
  const own = (hello: Buffer): Buffer[] => [Buffer.concat([hello.subarray(0, hello.length - point.length), point])];
  assert.equal(await attack(on("toTv", 0, own)), "notTrusted");
  await line(/^\d+ refused/);
  assert.equal(await attack(on("toPc", 0, own)), "notTrusted");
  await line(/^\d+ refused/);
});

test("changed, missing, repeated and foreign messages end the connection", async () => {
  const changes: ((payload: Buffer) => Buffer[])[] = [
    flip(0),
    flip(23),
    (payload) => [payload.subarray(0, 23)],
    () => [],
    (payload) => [payload, payload],
    () => [Buffer.alloc(24)],
    () => [Buffer.alloc(0)],
  ];
  for (const change of changes) {
    // Number 0 is the hello, 1 the proof, and 2 the first real message.
    assert.equal(await attack(on("toPc", 2, change)), "lost");
    assert.match(await line(/^\d+ ended/), /Authentication/);
    assert.equal(await attack(on("toTv", 2, change)), "notTrusted");
    await line(/^\d+ ended/);
  }
  assert.equal(await attack((m) => [m.direction === "toTv" && m.number === 2 ? { opcode: 1, payload: Buffer.from("hello") } : m]), "notTrusted");
  await line(/^\d+ ended/);
  assert.equal(await attack(on("toTv", 2, () => [Buffer.alloc(1000)])), "notTrusted");
  await line(/^\d+ ended/);
});

test("the PC does not listen to a TV whose proof was changed", async () => {
  const middleman = await startMiddleman(port, on("toPc", 1, flip(5)));
  const closed = new Promise<LinkModule.CloseReason>((resolve) => {
    const events = { message() {}, closed: resolve };
    // The TV cannot know yet that its proof did not arrive.
    void link.connect(`ws://127.0.0.1:${middleman.port}/`, key, events, TIMEOUT_MS);
  });
  assert.equal(await closed, "lost");
  assert.match(await line(/^\d+ refused/), /Authentication/);
  middleman.stop();
});

test("the proof of the PC cannot be replaced", async () => {
  for (const change of [flip(5), () => [Buffer.alloc(24)]]) {
    assert.equal(await attack(on("toTv", 1, change)), "notTrusted");
    await line(/^\d+ refused/);
  }
});

test("a connection that nobody uses stays open", { timeout: 30000 }, async () => {
  const connection = await connect();
  let closed = false;
  void connection.closed.then(() => (closed = true));
  await new Promise((resolve) => setTimeout(resolve, 14000));
  assert.equal(closed, false);
  assert.equal(await connection.ask(ASK_TOGGLE_KEYBOARD), "toggleKeyboard");
  await close(connection);
});
