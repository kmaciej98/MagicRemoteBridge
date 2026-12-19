// SPDX-License-Identifier: Apache-2.0

// What the interface needs from the program. `tauri.ts` implements it for real, `fake.ts` for the browser.
// The types mirror `app/src/view.rs`.

export type Language = "en" | "pl";

export interface Start {
  mode: "setup" | "settings";
  language: Language;
  /** Version of this program. */
  version: string;
  /** Version that is installed on this PC, if any. */
  installed: string | null;
  /** Setup was already started with administrator rights: begin without asking again. */
  installNow: boolean;
}

export type MouseButton = "left" | "right" | "middle" | "back" | "forward";

export type Action =
  | { type: "nothing" }
  | { type: "mouse"; button: MouseButton }
  /** Windows virtual key codes, modifiers first. */
  | { type: "keys"; keys: number[] }
  | { type: "shut_down" }
  | { type: "toggle_keyboard" }
  | { type: "command"; command: string };

export type ActionType = Action["type"];

/** Remote button: "click", "long_press" or its key code, for example "key_461" for Back. */
export type ButtonId = string;

export interface Settings {
  port: number;
  /** Network adapter id, null for all. */
  adapter: string | null;
  /** Percent of the normal size, `pointerSizes.min` to `pointerSizes.max`. */
  pointerSize: number;
  /** Milliseconds of motion held back to even it out, null for automatic. */
  motionBufferMs: number | null;
  keepCursor: boolean;
  autoShutdownMinutes: number | null;
  bindings: Record<ButtonId, Action>;
}

/** Settings that are stored inside the app on the TV. */
export interface TvOptions {
  /** 1 to 4. */
  hdmiInput: number;
  longPressMs: number;
  directHdmi: boolean;
  extendDevMode: boolean;
}

/** Why the app on the TV should be installed again. */
export type Outdated = "version" | "address" | "port" | keyof TvOptions;

export interface Tv {
  id: string;
  name: string;
  address: string;
  options: TvOptions;
  installed: boolean;
  outdated: Outdated[];
  /** Fingerprint of the key with which the TV identified itself when it was paired. */
  hostKey: string | null;
}

/** Ports below 1024 need special rights on some systems, and routers may treat them specially. */
export const isUsablePort = (port: number, blocked: number[]) =>
  Number.isInteger(port) && port >= 1024 && port <= 65535 && !blocked.includes(port);

/** Pairing found a TV whose key differs from the one known for it. Pairing again with `acceptKey: now` saves it. */
export interface KeyChanged {
  before: string;
  now: string;
}

export type Paired = { state: State } | { keyChanged: KeyChanged };

/** A key on the PC keyboard, as Windows names it. */
export interface KeyEvent {
  key: number;
  down: boolean;
}

export interface Adapter {
  id: string;
  name: string;
  address: string;
}

export interface State {
  settings: Settings;
  defaultBindings: Record<ButtonId, Action>;
  startWithWindows: boolean;
  tvs: Tv[];
  adapters: Adapter[];
  /** Ports that the browser of the TV refuses to connect to. */
  blockedPorts: number[];
  /** Limits of `Settings.pointerSize`. */
  pointerSizes: { min: number; max: number; default: number };
}

/** See `crates/host/src/status.rs`. */
export type Problem =
  | { type: "port_in_use"; port: number }
  | { type: "cannot_listen"; port: number; reason: string }
  | { type: "adapter_missing" }
  | { type: "bad_config"; reason: string }
  | { type: "no_input"; reason: string }
  | { type: "unknown_tv"; address: string }
  | { type: "tv_app_outdated"; address: string }
  | { type: "other_users_logged_on" };

export interface Status {
  service: "not_installed" | "stopped" | "starting" | "running" | "stopping";
  connected: { id: string; name: string }[];
  problem: Problem | null;
}

export type ErrorCode =
  | "unreachable"
  | "keyServerOff"
  | "wrongPassphrase"
  | "hostKeyChanged"
  | "devModeExpired"
  | "rejected"
  | "badAddress"
  | "noPcAddress"
  | "notAllowed"
  | "badSettings"
  | "newerSettings"
  /** The installation failed and could not be undone completely. */
  | "setupBroken"
  | "serviceBeingRemoved"
  | "setupFileChanged"
  | "other";

/** What a rejected promise carries. */
export interface Failure {
  code: ErrorCode;
  /** Technical detail, in English. */
  detail: string | null;
}

export type TvStep = "connecting" | "uploading" | "installing" | "finishing";
/** See `crates/host/src/setup/mod.rs`. */
export type SetupStep =
  | "preparing"
  | "closing_old_version"
  | "copying_files"
  | "registering"
  | "starting_service"
  | "starting_tray"
  | "rolling_back";

export interface Progress<Step> {
  step: Step;
  /** 0 to 1, null when it cannot be measured. */
  fraction: number | null;
}

export type Link = "developerAccount";

export interface Backend {
  start(): Promise<Start>;
  /** The page is on the screen. The window stays hidden until then. */
  ready(): Promise<void>;

  state(): Promise<State>;
  status(): Promise<Status>;
  saveSettings(settings: Settings): Promise<State>;
  /** Replaces settings that cannot be read with new ones. */
  resetSettings(): Promise<State>;
  setStartWithWindows(on: boolean): Promise<State>;

  /** Adds a TV, or connects again to a known one when `id` is given. */
  pairTv(tv: { id: string | null; address: string; passphrase: string; acceptKey: string | null }): Promise<Paired>;
  /** A pairing that is still running is not saved. */
  cancelPairing(): Promise<void>;
  saveTv(id: string, options: TvOptions): Promise<State>;
  installOnTv(id: string, progress: (progress: Progress<TvStep>) => void): Promise<State>;
  removeTv(id: string, removeApp: boolean): Promise<State>;

  startService(): Promise<void>;
  openLogs(): Promise<void>;
  /**
   * Passes every key of the PC keyboard to `listener` and nowhere else, also Windows key and Print Screen, until the
   * returned function is called.
   */
  recordKeys(listener: (event: KeyEvent) => void): Promise<() => Promise<void>>;
  openLicences(): Promise<void>;
  openLink(link: Link): Promise<void>;
  uninstall(): Promise<void>;

  /** Setup window. Resolves to false if the user refused administrator rights. */
  install(progress: (step: SetupStep) => void): Promise<boolean>;
}

export function toFailure(error: unknown): Failure {
  if (typeof error === "object" && error !== null && "code" in error) return error as Failure;
  return { code: "other", detail: String(error) };
}
