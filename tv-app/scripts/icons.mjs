// SPDX-License-Identifier: Apache-2.0

// Draws the icons of the TV app from the icon of the whole product. Run with `npm run icons` after changing that one;
// the results are kept in the repository, so building the app does not need this step.

import { readFileSync, writeFileSync } from "node:fs";
import { Resvg } from "@resvg/resvg-js";

const folder = new URL("../public/app/", import.meta.url);
const icon = readFileSync(new URL("../../app/icons/icon.svg", import.meta.url), "utf8");
const nothing = '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>';

for (const [name, svg, size] of [
  ["icon.png", icon, 80],
  ["largeIcon.png", icon, 130],
  ["no-cursor.png", nothing, 1],
]) {
  const png = new Resvg(svg, { fitTo: { mode: "width", value: size } }).render().asPng();
  writeFileSync(new URL(name, folder), png);
  console.log(`${name}: ${size}x${size}, ${png.length} bytes`);
}
