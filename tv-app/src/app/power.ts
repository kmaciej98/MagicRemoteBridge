// SPDX-License-Identifier: Apache-2.0

import { call, type Reply, subscribe, type Subscription } from "./webos.ts";

const SERVICE = "luna://com.webos.service.tvpower/power/";
/** The answer when the name is still registered, by an earlier page of this app for example. Measured on webOS 6.5. */
const ALREADY_REGISTERED = -3;
const RETRY_MS = 3000;

/**
 * Answers the TV each time it wants to start the screensaver. It starts if nobody answers.
 *
 * The registration is made once for the life of the page and never cancelled: registering a name again fails while the
 * service still knows it, and then nobody would answer.
 */
export class Screensaver {
  private readonly appId: string;
  private readonly isAllowed: () => boolean;
  private clientName: string;
  private subscription: Subscription | undefined;
  /** Failed registrations in a row. */
  private failures = 0;

  constructor(appId: string, isAllowed: () => boolean) {
    this.appId = appId;
    this.isAllowed = isAllowed;
    this.clientName = appId;
  }

  start(): void {
    const clientName = this.clientName;
    this.subscription = subscribe(`${SERVICE}registerScreenSaverRequest`, { subscribe: true, clientName }, (reply) =>
      this.received(reply, clientName),
    );
  }

  private received(reply: Reply, clientName: string): void {
    const { timestamp } = reply;
    if (timestamp !== undefined) {
      void call(`${SERVICE}responseScreenSaverRequest`, { clientName, ack: this.isAllowed(), timestamp });
    } else if (reply.returnValue === false) {
      this.failed(Number(reply.errorCode) === ALREADY_REGISTERED);
    } else {
      this.failures = 0;
    }
  }

  /** The service was restarted and forgot the registration, or another one holds the name. */
  private failed(nameTaken: boolean): void {
    this.subscription?.cancel();
    this.failures += 1;
    if (nameTaken) this.clientName = `${this.appId}.${Math.random().toString(36).slice(2, 10)}`;
    // A name that is taken is replaced at once, but not again and again without a pause.
    if (nameTaken && this.failures === 1) this.start();
    else setTimeout(() => this.start(), RETRY_MS);
  }
}
