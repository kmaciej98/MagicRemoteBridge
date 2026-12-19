// SPDX-License-Identifier: Apache-2.0

// Stands in for the program while the interface runs in an ordinary browser (`npm run dev`).
//
//   ?scene=connected          a state from SCENES below
//   &lang=pl                  language, otherwise the browser's
//   &error=unreachable        every action on the TV fails with this code; setup fails too
//   &freeze                   installations stop half way, to look at the progress
//   &fail=start|state|status  that call fails

import type {
  Action,
  Backend,
  ButtonId,
  Failure,
  Language,
  Progress,
  SetupStep,
  Start,
  State,
  Status,
  Tv,
  TvStep,
} from "./backend";
import { keyCode } from "./keys";

const VERSION = "1.0.0";

const keys = (...codes: number[]): Action => ({ type: "keys", keys: codes });

const defaultBindings: Record<ButtonId, Action> = {
  click: { type: "mouse", button: "left" },
  long_press: { type: "mouse", button: "right" },
  key_13: keys(0x0d),
  key_461: keys(0x1b),
  key_403: { type: "mouse", button: "left" },
  key_404: { type: "mouse", button: "right" },
  key_405: keys(0x5b),
  key_406: { type: "toggle_keyboard" },
  key_33: keys(0x21),
  key_34: keys(0x22),
  key_415: keys(0xb3),
  key_19: keys(0xb3),
  key_417: keys(0xb0),
  key_412: keys(0xb1),
  key_413: keys(0xb2),
  key_8: keys(0x08),
  ...Object.fromEntries(
    [37, 38, 39, 40, ...Array.from({ length: 10 }, (_, i) => 48 + i)].map((c) => [`key_${c}`, keys(c)]),
  ),
};

const tv = (change: Partial<Tv> = {}): Tv => ({
  id: "tv-1",
  name: "LG OLED55C1",
  address: "192.168.1.20",
  options: { hdmiInput: 3, longPressMs: 800, directHdmi: true, extendDevMode: true },
  installed: true,
  outdated: [],
  hostKey: "SHA256:q8Vh0rP7m2yXc4LkT9wBn1sZaE5uJ3dGfH6iK0oQpR4",
  ...change,
});

interface Scene {
  /** Of this program, if not the usual one. */
  version?: string;
  tvs?: Tv[];
  status?: Partial<Status>;
  adapter?: string;
  bindings?: Record<ButtonId, Action>;
  /** Pairing a known TV again finds another key. */
  keyChanged?: boolean;
  /** The settings cannot be read. */
  broken?: Failure["code"];
  setup?: { installed: string | null; installNow?: boolean; refused?: boolean };
}

const longName = "LG OLED65G4PUA.AUSQLJM Living room next to the big window, second floor";

const SCENES: Record<string, Scene> = {
  "no-tv": { tvs: [] },
  "not-installed": { tvs: [tv({ installed: false })] },
  ready: {},
  connected: { status: { connected: [{ id: "tv-1", name: "LG OLED55C1" }] } },
  "address-changed": { tvs: [tv({ outdated: ["address"] })] },
  outdated: { tvs: [tv({ outdated: ["version", "port", "longPressMs"] })] },
  "port-in-use": { status: { problem: { type: "port_in_use", port: 41230 } } },
  "cannot-listen": { status: { problem: { type: "cannot_listen", port: 41230, reason: "access denied (os error 5)" } } },
  "adapter-missing": { status: { problem: { type: "adapter_missing" } }, adapter: "gone" },
  "no-input": { status: { problem: { type: "no_input", reason: "the agent ended with code 1" } } },
  "tv-app-outdated": { status: { problem: { type: "tv_app_outdated", address: "192.168.1.20" } } },
  "unknown-tv": { status: { problem: { type: "unknown_tv", address: "192.168.1.33" } } },
  "other-users": {
    status: { problem: { type: "other_users_logged_on" }, connected: [{ id: "tv-1", name: "LG OLED55C1" }] },
  },
  "bad-config": { status: { problem: { type: "bad_config", reason: "line 3, column 1" } } },
  "key-changed": { keyChanged: true },
  "bad-settings": { broken: "badSettings" },
  "newer-settings": { broken: "newerSettings" },
  stopped: { status: { service: "stopped" } },
  starting: { status: { service: "starting" } },
  "long-names": {
    tvs: [
      tv({ name: longName }),
      tv({ id: "tv-2", name: "LG 43UP75006LF", address: "192.168.100.200" }),
    ],
    status: { connected: [{ id: "tv-1", name: longName }, { id: "tv-2", name: "LG 43UP75006LF" }] },
    adapter: "gone",
    bindings: {
      ...defaultBindings,
      key_404: { type: "command", command: "\"C:\\Program Files\\Some player\\player.exe\" --fullscreen --quiet" },
      key_405: keys(0x5b, 0x11, 0x12, 0x10, 0xb3),
    },
  },
  setup: { setup: { installed: null } },
  "setup-refused": { setup: { installed: null, refused: true } },
  "setup-update": { setup: { installed: "0.9.4" } },
  "setup-newer": { setup: { installed: "1.2.0" } },
  "setup-development": { setup: { installed: "1.1.0" }, version: "0.0.0" },
  "setup-running": { setup: { installed: null, installNow: true } },
};

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

export function createFake(query: URLSearchParams): Backend {
  const name = query.get("scene") ?? "ready";
  const scene = SCENES[name];
  if (!scene) throw new Error(`Unknown scene "${name}". Known: ${Object.keys(SCENES).join(", ")}`);
  const preferred = query.get("lang") ?? navigator.language;
  const language: Language = preferred.startsWith("pl") ? "pl" : "en";
  const error = query.get("error") as Failure["code"] | null;

  const status: Status = { service: "running", connected: [], problem: null, ...scene.status };
  const state: State = {
    settings: {
      port: 41230,
      adapter: scene.adapter ?? null,
      pointerSize: 75,
      motionBufferMs: null,
      keepCursor: false,
      autoShutdownMinutes: null,
      bindings: scene.bindings ?? defaultBindings,
    },
    defaultBindings,
    startWithWindows: true,
    tvs: scene.tvs ?? [tv()],
    // The program sends the list from crates/link/src/ports.rs. These are the ones above 1023.
    pointerSizes: { min: 50, max: 200, default: 75 },
    blockedPorts: [
      1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
    ],
    adapters: [
      { id: "ethernet", name: "Ethernet", address: "192.168.1.10" },
      { id: "wifi", name: "Wi-Fi", address: "192.168.1.11" },
    ],
  };
  let broken = scene.broken;
  let cancelled = false;
  const fail = query.get("fail");
  const answer = () => {
    if (fail === "state") throw { code: "other", detail: "the settings cannot be opened (os error 5)" } satisfies Failure;
    if (broken) throw { code: broken, detail: "line 12, column 3" } satisfies Failure;
    return structuredClone(state);
  };
  const find = (id: string) => state.tvs.find((known) => known.id === id)!;

  const failIfAsked = () => {
    if (!error) return;
    const failure: Failure = { code: error, detail: "Technical detail: the connection was closed (os error 10060)" };
    throw failure;
  };

  async function steps<Step>(names: Step[], progress: (progress: Progress<Step>) => void, measured: Step) {
    for (const step of names) {
      for (let part = 0; part <= 10; part++) {
        progress({ step, fraction: step === measured ? part / 10 : null });
        if (query.has("freeze") && step === measured && part === 6) await new Promise(() => {});
        await wait(80);
      }
      failIfAsked();
    }
  }

  const start: Start = {
    mode: scene.setup ? "setup" : "settings",
    language,
    version: scene.version ?? VERSION,
    installed: scene.setup ? scene.setup.installed : VERSION,
    installNow: scene.setup?.installNow ?? false,
  };

  return {
    start: async () => {
      if (fail === "start") throw { code: "other", detail: "the program does not answer" } satisfies Failure;
      return start;
    },
    ready: async () => {},
    state: async () => answer(),
    status: async () => {
      if (fail === "status") throw { code: "other", detail: "the status cannot be read" } satisfies Failure;
      return structuredClone(status);
    },

    saveSettings: async (settings) => {
      if (settings.port !== state.settings.port) state.tvs.forEach((known) => markOutdated(known, "port"));
      state.settings = settings;
      await wait(150);
      return answer();
    },
    resetSettings: async () => {
      broken = undefined;
      state.tvs = [];
      return answer();
    },
    setStartWithWindows: async (on) => {
      state.startWithWindows = on;
      return answer();
    },

    pairTv: async ({ id, address, acceptKey }) => {
      cancelled = false;
      await wait(1200);
      failIfAsked();
      if (cancelled) throw { code: "other", detail: "cancelled" } satisfies Failure;
      const known = id ? find(id) : state.tvs.find((other) => other.address === address);
      const now = "SHA256:Zx41mN0pQ8rS2tU6vW9yA3bC5dE7fG1hJ4kL6mN8oP0";
      if (known && scene.keyChanged && acceptKey !== now) {
        return { keyChanged: { before: known.hostKey ?? "", now } };
      }
      if (known) Object.assign(known, { address, hostKey: acceptKey ?? known.hostKey });
      else state.tvs.push(tv({ id: `tv-${state.tvs.length + 1}`, address, installed: false }));
      return { state: answer() };
    },
    cancelPairing: async () => {
      cancelled = true;
    },
    saveTv: async (id, options) => {
      const known = find(id);
      for (const key of Object.keys(options) as (keyof typeof options)[]) {
        if (options[key] !== known.options[key]) markOutdated(known, key);
      }
      known.options = options;
      return answer();
    },
    installOnTv: async (id, progress) => {
      await steps<TvStep>(["connecting", "uploading", "installing", "finishing"], progress, "uploading");
      Object.assign(find(id), { installed: true, outdated: [] });
      return answer();
    },
    removeTv: async (id, removeApp) => {
      await wait(800);
      if (removeApp) failIfAsked();
      state.tvs = state.tvs.filter((known) => known.id !== id);
      return answer();
    },

    startService: async () => {
      status.service = "starting";
      await wait(1500);
      status.service = "running";
    },
    openLogs: async () => console.info("Open the log"),
    // The browser cannot see the Windows key or Print Screen. The program can.
    recordKeys: async (listener) => {
      const handle = (down: boolean) => (event: KeyboardEvent) => {
        event.preventDefault();
        event.stopPropagation();
        const key = keyCode(event);
        if (key !== null) listener({ key, down });
      };
      const [down, up] = [handle(true), handle(false)];
      window.addEventListener("keydown", down, true);
      window.addEventListener("keyup", up, true);
      return async () => {
        window.removeEventListener("keydown", down, true);
        window.removeEventListener("keyup", up, true);
      };
    },
    openLicences: async () => console.info("Open the licences"),
    openLink: async (link) => console.info("Open the link", link),
    uninstall: async () => console.info("Uninstall"),

    install: async (progress) => {
      if (scene.setup?.refused) return false;
      const names: SetupStep[] = ["preparing", "copying_files", "registering", "starting_service", "starting_tray"];
      for (const step of names) {
        progress(step);
        if (query.has("freeze") && step === "registering") await new Promise(() => {});
        await wait(500);
        failIfAsked();
      }
      return true;
    },
  };
}

function markOutdated(tv: Tv, reason: Tv["outdated"][number]) {
  if (tv.installed && !tv.outdated.includes(reason)) tv.outdated.push(reason);
}
