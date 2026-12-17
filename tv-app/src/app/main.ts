// SPDX-License-Identifier: Apache-2.0

import { App } from "./app.ts";
import { loadSettings } from "./settings.ts";

new App(loadSettings()).start();
