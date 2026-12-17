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
  /** 0 to 10. */
  smoothing: number;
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
}

/** See `crates/host/src/status.rs`. */
export type Problem =
  | { type: "port_in_use"; port: number }
  | { type: "cannot_listen"; port: number; reason: string }
  | { type: "adapter_missing" }
  | { type: "bad_config"; reason: string }
  | { type: "no_input"; reason: string }
  | { type: "unknown_tv"; address: string }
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
  pairTv(tv: { id: string | null; address: string; passphrase: string }): Promise<State>;
  saveTv(id: string, options: TvOptions): Promise<State>;
  installOnTv(id: string, progress: (progress: Progress<TvStep>) => void): Promise<State>;
  removeTv(id: string, removeApp: boolean): Promise<State>;

  startService(): Promise<void>;
  openLogs(): Promise<void>;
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
