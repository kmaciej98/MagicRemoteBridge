// SPDX-License-Identifier: Apache-2.0

// The background service of the TV app. It does what a web page cannot: send the packets that wake the PC, and work while the
// app is closed. webOS starts it for every call and ends it a few seconds after the last one.

import { register } from "./bus.ts";
import { extendDeveloperMode, keepDeveloperMode } from "./developer-mode.ts";
import { wake } from "./wake.ts";

register("wake", ({ targets }) => wake(targets));
register("keepDeveloperMode", ({ enabled }) => keepDeveloperMode(enabled === true));
register("extendDeveloperMode", () => extendDeveloperMode());
