// SPDX-License-Identifier: Apache-2.0

/** What the PC writes into `settings.js` when it makes the package. `crates/tv/src/package.rs` has the same fields. */
export interface Settings {
  /** Where the PC can be reached, best first. */
  addresses: string[];
  port: number;
  /** 64 hexadecimal digits. */
  pairingKey: string;
  hdmiInput: number;
  wake: WakeTarget[];
  longPressMs: number;
  /**
   * The PC is connected directly to the TV, with no receiver or soundbar in between. Then no signal means that the PC is off or
   * asleep. Otherwise the signal says nothing about the PC. The picture is the same either way.
   */
  directHdmi: boolean;
  extendDeveloperMode: boolean;
}

export interface WakeTarget {
  mac: string;
  broadcast: string;
}

declare global {
  interface Window {
    mrbSettings?: Settings;
  }
}

export function loadSettings(): Settings {
  if (!window.mrbSettings) throw new Error("settings.js is missing");
  return window.mrbSettings;
}

export function hexToBytes(hex: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.from(hex.match(/../g) ?? [], (pair) => parseInt(pair, 16));
}
