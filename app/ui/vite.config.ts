// SPDX-License-Identifier: Apache-2.0

import { defineConfig } from "vite";

export default defineConfig({
  // The icon is shared with the program and lies outside this folder.
  server: { port: 5173, strictPort: true, fs: { allow: [".."] } },
  // The page only ever runs in WebView2, which updates itself.
  build: { target: "edge120", modulePreload: { polyfill: false } },
});
