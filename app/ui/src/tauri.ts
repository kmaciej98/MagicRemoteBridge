// SPDX-License-Identifier: Apache-2.0

import { Channel, invoke } from "@tauri-apps/api/core";
import type { Backend } from "./backend";

function channel<Message>(listener: (message: Message) => void): Channel<Message> {
  const channel = new Channel<Message>();
  channel.onmessage = listener;
  return channel;
}

export const tauri: Backend = {
  start: () => invoke("start"),
  ready: () => invoke("ready"),
  state: () => invoke("state"),
  status: () => invoke("status"),
  saveSettings: (settings) => invoke("save_settings", { settings }),
  resetSettings: () => invoke("reset_settings"),
  setStartWithWindows: (on) => invoke("set_start_with_windows", { on }),
  pairTv: ({ id, address, passphrase, acceptKey }) => invoke("pair_tv", { id, address, passphrase, acceptKey }),
  cancelPairing: () => invoke("cancel_pairing"),
  saveTv: (id, options) => invoke("save_tv", { id, options }),
  installOnTv: (id, progress) => invoke("install_on_tv", { id, progress: channel(progress) }),
  removeTv: (id, removeApp) => invoke("remove_tv", { id, removeApp }),
  startService: () => invoke("start_service"),
  openLogs: () => invoke("open_logs"),
  recordKeys: async (listener) => {
    await invoke("record_keys", { events: channel(listener) });
    return () => invoke("stop_recording");
  },
  openLicences: () => invoke("open_licences"),
  openLink: (link) => invoke("open_link", { link }),
  uninstall: () => invoke("uninstall"),
  install: (progress) => invoke("install", { progress: channel(progress) }),
};
