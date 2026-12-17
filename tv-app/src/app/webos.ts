// SPDX-License-Identifier: Apache-2.0

// What the TV offers to apps beyond the web platform.

interface WebOsSystem {
  /** An empty path or "default" brings the normal cursor back. */
  setCursor?(path: string, x?: number, y?: number): void;
  platformBack?(): void;
  cursor?: { visibility?: boolean };
}

interface Bridge {
  onservicecallback: ((reply: string) => void) | null;
  call(uri: string, parameters: string): void;
  cancel(): void;
}

declare global {
  interface Window {
    /** webOS TV 5 and later. */
    webOSSystem?: WebOsSystem;
    PalmSystem?: WebOsSystem;
  }
  const PalmServiceBridge: new () => Bridge;
}

export const system: WebOsSystem = window.webOSSystem ?? window.PalmSystem ?? {};

/** The answer of a service on the TV. It has further fields, depending on the method. */
export interface Reply {
  returnValue?: boolean;
  errorCode?: number | string;
  errorText?: string;
  [field: string]: unknown;
}

export interface Subscription {
  cancel(): void;
}

/** The TV stops delivering replies when a bridge is garbage collected, so something has to hold on to it. */
const active = new Set<Bridge>();

/** Calls `onReply` for every answer until it is cancelled. */
export function subscribe(uri: string, parameters: object, onReply: (reply: Reply) => void): Subscription {
  const bridge = new PalmServiceBridge();
  active.add(bridge);
  bridge.onservicecallback = (json) => {
    // Replies that were already on their way when the subscription was cancelled.
    if (active.has(bridge)) onReply(parse(json));
  };
  bridge.call(uri, JSON.stringify(parameters));
  return {
    cancel() {
      if (active.delete(bridge)) bridge.cancel();
    },
  };
}

export function call(uri: string, parameters: object = {}): Promise<Reply> {
  return new Promise((resolve) => {
    const subscription = subscribe(uri, parameters, (reply) => {
      subscription.cancel();
      resolve(reply);
    });
  });
}

function parse(json: string): Reply {
  try {
    return JSON.parse(json) as Reply;
  } catch {
    return { returnValue: false, errorText: "The answer is not JSON" };
  }
}
