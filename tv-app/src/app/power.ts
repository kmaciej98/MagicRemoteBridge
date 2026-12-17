// SPDX-License-Identifier: Apache-2.0

import { call, LastingSubscription } from "./webos.ts";

const SERVICE = "luna://com.webos.service.tvpower/power/";

/** Answers the TV each time it wants to start the screensaver. It starts if nobody answers. */
export function controlScreensaver(clientName: string, isAllowed: () => boolean): LastingSubscription {
  return new LastingSubscription(`${SERVICE}registerScreenSaverRequest`, { subscribe: true, clientName }, ({ timestamp }) => {
    if (timestamp === undefined) return;
    void call(`${SERVICE}responseScreenSaverRequest`, { clientName, ack: isAllowed(), timestamp });
  });
}
