// SPDX-License-Identifier: Apache-2.0

import { LastingSubscription } from "./webos.ts";

/** Shows the picture of an HDMI input behind everything else. */
export class Picture {
  private readonly parent: HTMLElement;
  private readonly input: number;

  constructor(parent: HTMLElement, input: number) {
    this.parent = parent;
    this.input = input;
  }

  show(): void {
    const video = document.createElement("video");
    video.autoplay = true;
    const source = document.createElement("source");
    source.src = `ext://hdmi:${this.input}`;
    source.type = "service/webos-external";
    video.appendChild(source);
    this.hide();
    this.parent.appendChild(video);
  }

  /** The TV has only one decoder for the picture, and another app may need it now. */
  hide(): void {
    this.parent.textContent = "";
  }
}

interface InputStatus {
  id?: string;
  activate?: boolean;
}

/** Calls `onChange` with whether there is a signal, at the start and whenever something changes. */
export function watchSignal(input: number, onChange: (signal: boolean) => void): LastingSubscription {
  return new LastingSubscription("luna://com.webos.service.eim/getAllInputStatus", { subscribe: true }, (reply) => {
    const devices: unknown = reply["devices"];
    if (!Array.isArray(devices)) return;
    const device = (devices as (InputStatus | null)[]).find((d) => d?.id === `HDMI_${input}`);
    if (typeof device?.activate === "boolean") onChange(device.activate);
  });
}
