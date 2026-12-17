// SPDX-License-Identifier: Apache-2.0

// Runs the background service with a replacement for the library that the TV provides.

import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, beforeEach, mock, test } from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

type Payload = Record<string, unknown>;
type Handler = (message: { payload: Payload; respond(reply: Payload): void }) => void;

const folder = mkdtempSync(join(tmpdir(), "mrb-service-"));
const methods = new Map<string, Handler>();
const calls: [string, Payload][] = [];
let powerState: string;
let frontApp: string | undefined;
let launchWorks: boolean;

/** What the TV answers. */
function answer(uri: string): Payload {
  if (uri.endsWith("/getPowerState")) return { returnValue: true, state: powerState };
  if (uri.endsWith("/getForegroundAppInfo")) {
    return frontApp ? { returnValue: true, appId: frontApp } : { returnValue: false, errorText: "Denied method call" };
  }
  if (uri.endsWith("/launch") && !launchWorks) return { returnValue: false, errorText: "Developer Mode is off" };
  if (uri.endsWith("/cancel")) return { returnValue: false, errorText: "No such activity" };
  return { returnValue: true };
}

class FakeService {
  register(method: string, handler: Handler): void {
    methods.set(method, handler);
  }

  call(uri: string, parameters: Payload, callback: (reply: { payload: Payload }) => void): void {
    calls.push([uri, parameters]);
    callback({ payload: answer(uri) });
  }
}

before(async () => {
  const library = join(folder, "node_modules", "webos-service", "index.js");
  await build({
    entryPoints: [fileURLToPath(new URL("../src/service/service.ts", import.meta.url))],
    outfile: join(folder, "service.js"),
    bundle: true,
    format: "cjs",
    platform: "node",
    external: ["webos-service"],
  });
  await build({ stdin: { contents: "module.exports = globalThis.FakeService;" }, outfile: library, format: "cjs" });
  Object.assign(globalThis, { FakeService });
  mkdirSync(join(folder, "state"));
  createRequire(import.meta.url)(join(folder, "service.js"));
});

after(() => rmSync(folder, { recursive: true }));

beforeEach(() => {
  calls.length = 0;
  powerState = "Active";
  frontApp = "com.example.film";
  launchWorks = true;
  rmSync(stateFile, { force: true });
});

function request(method: string, payload: Payload): Promise<Payload> {
  return new Promise((resolve) => methods.get(method)!({ payload, respond: resolve }));
}

const launched = (): unknown[] => calls.filter(([uri]) => uri.endsWith("/launch")).map(([, { id }]) => id);
const stateFile = join(folder, "state", "last-extension");
const lastExtension = (hoursAgo: number): void => writeFileSync(stateFile, String(Date.now() - hoursAgo * 3600 * 1000));

/** Lets an extension run that brings an app back after some seconds. */
async function extendWithTimers(): Promise<void> {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const done = request("extendDeveloperMode", {});
    for (let i = 0; i < 20; i++) {
      await new Promise((resolve) => setImmediate(resolve));
      mock.timers.tick(1000);
    }
    await done;
  } finally {
    mock.timers.reset();
  }
}

test("nonsense is refused instead of being sent", async () => {
  const good = { mac: "00:11:22:33:44:55", broadcast: "192.168.1.255" };
  for (const targets of [
    undefined,
    [],
    "all",
    [null],
    [{}],
    [{ ...good, mac: "00:11:22:33:44" }],
    [{ ...good, mac: "00:11:22:33:44:gg" }],
    [{ ...good, broadcast: "example.com" }],
    [{ ...good, broadcast: "1.2.3.256" }],
    Array(17).fill(good),
  ]) {
    assert.equal((await request("wake", { targets }))["returnValue"], false);
  }
});

test("regular extension is ordered, and can be cancelled", async () => {
  assert.equal((await request("keepDeveloperMode", { enabled: true }))["returnValue"], true);
  const [uri, { activity, replace, start }] = calls[0]!;
  assert.equal(uri, "luna://com.palm.activitymanager/create");
  assert.deepEqual([replace, start], [true, true]);
  assert.deepEqual((activity as Payload)["callback"], {
    method: "luna://io.github.kmaciej98.magicremotebridge.service/extendDeveloperMode",
    params: {},
  });
  // It may never have been ordered, which is fine too.
  assert.equal((await request("keepDeveloperMode", { enabled: false }))["returnValue"], true);
});

test("Developer Mode is extended early while nobody is watching", async () => {
  powerState = "Active Standby";
  await request("extendDeveloperMode", {});
  assert.deepEqual(launched(), ["com.palmdts.devmode"]);
  // Not again right after that.
  await request("extendDeveloperMode", {});
  assert.deepEqual(launched(), ["com.palmdts.devmode"]);
  const completed = calls.filter(([uri]) => uri.endsWith("/complete"));
  assert.equal(completed.length, 2);
  assert.equal(completed[0]![1]["restart"], true);
});

test("somebody who is watching is disturbed only if it has to be", async () => {
  lastExtension(20);
  await request("extendDeveloperMode", {});
  assert.deepEqual(launched(), []);

  lastExtension(31);
  await extendWithTimers();
  assert.deepEqual(launched(), ["com.palmdts.devmode", "com.example.film"]);
});

test("LG's app is not left in front of somebody who is watching", async () => {
  frontApp = undefined;
  lastExtension(31);
  await request("extendDeveloperMode", {});
  assert.deepEqual(launched(), []);
  // At the last moment this app comes to the front instead of the one that was there.
  lastExtension(43);
  await extendWithTimers();
  assert.deepEqual(launched(), ["com.palmdts.devmode", "io.github.kmaciej98.magicremotebridge"]);
});

test("an extension that failed is not remembered", async () => {
  powerState = "Screen Off";
  launchWorks = false;
  await request("extendDeveloperMode", {});
  assert.equal(launched().length, 1);
  assert.equal(existsSync(stateFile), false);
  launchWorks = true;
  await request("extendDeveloperMode", {});
  assert.ok(Number(readFileSync(stateFile, "utf8")) > Date.now() - 60000);
});

test("the service runs on the Node.js of old TVs", () => {
  const service = readFileSync(fileURLToPath(new URL("../dist/service/service.js", import.meta.url)), "utf8");
  // Node.js 8 knows the modules only by their plain names. The file is there after `npm run build`.
  assert.doesNotMatch(service, /require\(["']node:/);
  assert.match(service, /require\("dgram"\)/);
});
