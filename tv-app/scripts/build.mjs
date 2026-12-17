// SPDX-License-Identifier: Apache-2.0

// Builds the two parts of the TV package into dist/app and dist/service. crates/tv packs them and adds the settings.

import { cpSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

/** webOS TV 4 is the oldest supported one: Chromium 53 for the app, and an old Node.js for the service. */
export const APP_TARGET = "chrome53";
const SERVICE_TARGET = "es2015";

const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const dist = path("../dist");
  rmSync(dist, { recursive: true, force: true });
  const common = { bundle: true, charset: "utf8", legalComments: "none", logLevel: "info" };
  await build({
    ...common,
    entryPoints: [path("../src/app/main.ts")],
    outfile: `${dist}/app/main.js`,
    format: "iife",
    target: APP_TARGET,
  });
  await build({
    ...common,
    entryPoints: [path("../src/service/service.ts")],
    outfile: `${dist}/service/service.js`,
    format: "cjs",
    platform: "node",
    target: SERVICE_TARGET,
    external: ["webos-service"],
  });
  cpSync(path("../public/app"), `${dist}/app`, { recursive: true });
  cpSync(path("../public/service"), `${dist}/service`, { recursive: true });
}
