// SPDX-License-Identifier: Apache-2.0

// An app that was installed in Developer Mode disappears when the Developer Mode session runs out. LG's Developer Mode app
// extends the session when it is started with a certain parameter, but it comes to the front then. So this happens preferably
// while nobody is watching, and only when that has not worked for a long time while somebody is.

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { call, SERVICE_ID } from "./bus.ts";

const DEVELOPER_MODE_APP = "com.palmdts.devmode";
const ACTIVITY_MANAGER = "luna://com.palm.activitymanager/";
const APPLICATION_MANAGER = "luna://com.webos.applicationManager/";
const ACTIVITY = "keep-developer-mode";

const CHECK_INTERVAL = "6h";
const HOUR_MS = 3600 * 1000;
/** A session lasts at least 50 hours. */
const EXTEND_UNSEEN_AFTER_MS = 10 * HOUR_MS;
const EXTEND_ANYWAY_AFTER_MS = 30 * HOUR_MS;
/** How long the Developer Mode app needs for its work. */
const EXTENDING_MS = 5000;

const STATE_FILE = join(__dirname, "last-extension");

/** Orders regular calls of `extendDeveloperMode`, which survive a restart of the TV, or cancels them. */
export async function keepDeveloperMode(enabled: boolean): Promise<void> {
  if (!enabled) {
    // Fails if there is nothing to cancel.
    await call(`${ACTIVITY_MANAGER}cancel`, { activityName: ACTIVITY }).catch(() => undefined);
    return;
  }
  await call(`${ACTIVITY_MANAGER}create`, {
    activity: {
      name: ACTIVITY,
      description: "Extends the Developer Mode session",
      type: { background: true, persist: true, explicit: true },
      schedule: { interval: CHECK_INTERVAL },
      callback: { method: `luna://${SERVICE_ID}/extendDeveloperMode`, params: {} },
    },
    start: true,
    replace: true,
  });
}

export async function extendDeveloperMode(): Promise<void> {
  try {
    const now = Date.now();
    const watching = await isSomebodyWatching();
    if (isDue(now - lastExtension(now), watching)) {
      const front = watching ? await appInFront() : undefined;
      await launch(DEVELOPER_MODE_APP, { extend: true });
      remember(now);
      if (front) {
        await new Promise((resolve) => setTimeout(resolve, EXTENDING_MS));
        await launch(front, {});
      }
    }
  } finally {
    await call(`${ACTIVITY_MANAGER}complete`, { activityName: ACTIVITY, restart: true });
  }
}

export function isDue(elapsedMs: number, watching: boolean): boolean {
  // The clock of a TV can jump.
  return elapsedMs < 0 || elapsedMs >= (watching ? EXTEND_ANYWAY_AFTER_MS : EXTEND_UNSEEN_AFTER_MS);
}

function lastExtension(now: number): number {
  try {
    return Number(readFileSync(STATE_FILE, "utf8")) || 0;
  } catch {
    // Never done. The session was started by hand not long ago, because without it there would be no app.
    const assumed = now - EXTEND_UNSEEN_AFTER_MS;
    remember(assumed);
    return assumed;
  }
}

function remember(time: number): void {
  try {
    writeFileSync(STATE_FILE, String(time));
  } catch {
    // Then nobody ever gets disturbed, and the session is only extended while nobody is watching.
  }
}

async function isSomebodyWatching(): Promise<boolean> {
  try {
    const { state } = await call("luna://com.webos.service.tvpower/power/getPowerState");
    return state === "Active";
  } catch {
    return true;
  }
}

async function appInFront(): Promise<string | undefined> {
  try {
    const { appId } = await call(`${APPLICATION_MANAGER}getForegroundAppInfo`);
    return typeof appId === "string" && appId !== "" ? appId : undefined;
  } catch {
    // Some versions of webOS do not tell apps.
    return undefined;
  }
}

function launch(id: string, params: object): Promise<unknown> {
  return call(`${APPLICATION_MANAGER}launch`, { id, params });
}
