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

/** How long a service gets for its answer. */
const CALL_TIMEOUT_MS = 10000;
/** After an error a subscription is made again, but not at once, in case the service is starting. */
const RENEW_AFTER_MS = 3000;

/** Calls a method once. An error, also no answer in time, is an answer with `returnValue: false`. */
export function call(uri: string, parameters: object = {}, timeoutMs = CALL_TIMEOUT_MS): Promise<Reply> {
  return new Promise((resolve) => {
    const finish = (reply: Reply): void => {
      clearTimeout(timer);
      subscription.cancel();
      resolve(reply);
    };
    const timer = setTimeout(() => finish({ returnValue: false, errorText: "No answer in time" }), timeoutMs);
    const subscription = subscribe(uri, parameters, finish);
  });
}

/**
 * A subscription that is made again when the service reports an error, which it also does when it was restarted. Error
 * replies are not passed on.
 */
export class LastingSubscription {
  private readonly uri: string;
  private readonly parameters: object;
  private readonly onReply: (reply: Reply) => void;
  private subscription: Subscription | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(uri: string, parameters: object, onReply: (reply: Reply) => void) {
    this.uri = uri;
    this.parameters = parameters;
    this.onReply = onReply;
  }

  /** Subscribes, or subscribes again, because a service may have ended a subscription without saying so. */
  renew(): void {
    this.cancel();
    this.subscription = subscribe(this.uri, this.parameters, (reply) => {
      if (reply.returnValue !== false) {
        this.onReply(reply);
      } else if (this.timer === undefined) {
        this.timer = setTimeout(() => this.renew(), RENEW_AFTER_MS);
      }
    });
  }

  cancel(): void {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.subscription?.cancel();
  }
}

function parse(json: string): Reply {
  try {
    const reply: unknown = JSON.parse(json);
    if (typeof reply === "object" && reply !== null && !Array.isArray(reply)) return reply as Reply;
  } catch {
    // Like any other answer that is not an object.
  }
  return { returnValue: false, errorText: "The answer is not a JSON object" };
}
