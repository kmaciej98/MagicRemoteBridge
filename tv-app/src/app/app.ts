// SPDX-License-Identifier: Apache-2.0

import { connect, type Link, type TvMessage } from "../link/link.ts";
import { Buttons, wheelDelta } from "./buttons.ts";
import { type ConnectionProblem, Connector } from "./connector.ts";
import { Keyboard } from "./keyboard.ts";
import { Key } from "./keys.ts";
import { Motion, type Sample } from "./motion.ts";
import { findProblem, Notices } from "./notices.ts";
import { Picture, watchSignal } from "./picture.ts";
import { Screensaver } from "./power.ts";
import { Press } from "./press.ts";
import { type Dialog, element, Screen } from "./screen.ts";
import { Sensors } from "./sensors.ts";
import { hexToBytes, type Settings } from "./settings.ts";
import { textsFor } from "./texts.ts";
import { call, type LastingSubscription, system } from "./webos.ts";

const APP_ID = "io.github.kmaciej98.magicremotebridge";
const SERVICE = `luna://${APP_ID}.service/`;
const CONNECT_TIMEOUT_MS = 4000;
/** The largest movement that fits into one message. */
const MAX_MOVE = 32767;

/** Connects all the parts: the remote belongs to the PC, except while something of the TV is in front. */
export class App {
  private readonly settings: Settings;
  private readonly texts = textsFor(navigator.language);

  private readonly motion = new Motion();
  private readonly sensors = new Sensors((sample) => this.moved(sample));
  private readonly press: Press;
  private readonly buttons = new Buttons((message) => this.send(message));
  private readonly keyboard: Keyboard;
  private readonly screen = new Screen(() => this.refresh());
  private readonly notices: Notices;
  private readonly picture: Picture;
  private readonly connector: Connector;

  private link: Link | undefined;
  private failure: ConnectionProblem = "unreachable";
  private signal: boolean | undefined;
  /** What the PC said about its display: off, or its screensaver runs, while this is false. */
  private pcDisplayActive = true;
  /** Not asked at the start, when the TV may not have given the focus yet. */
  private focused = true;
  private pointerShown = system.cursor?.visibility ?? false;
  /** Whether the PC has been told that the remote steers it. */
  private steering = false;
  private waitingMove = { dx: 0, dy: 0 };
  private shutDownDialog: Dialog | undefined;
  /** Keys that went down while a dialog was open. Their release belongs to the dialog. */
  private readonly dialogKeys = new Set<number>();
  private signalWatch: LastingSubscription | undefined;

  constructor(settings: Settings) {
    this.settings = settings;
    const send = (message: TvMessage): void => this.send(message);
    this.press = new Press(send, settings.longPressMs);
    this.keyboard = new Keyboard(element("keyboard") as HTMLInputElement, send, () => this.refresh());
    this.notices = new Notices(this.screen, this.texts, settings, () => this.wakePc());
    this.picture = new Picture(element("picture"), settings.hdmiInput);

    const key = hexToBytes(settings.pairingKey);
    this.connector = new Connector(
      settings.addresses,
      (address, events) => connect(`ws://${address}:${settings.port}/`, key, events, CONNECT_TIMEOUT_MS),
      {
        connected: (link) => {
          this.link = link;
          // Until the PC says otherwise.
          this.pcDisplayActive = true;
          this.failure = "unreachable";
          this.refresh();
        },
        disconnected: () => {
          this.link = undefined;
          this.refresh();
        },
        failed: (problem) => {
          this.failure = problem;
          this.refresh();
        },
        message: (message) => {
          if (message === "confirmShutDown") this.confirmShutDown();
          else if (message === "toggleKeyboard") this.keyboard.toggle();
          else this.pcDisplayActive = message === "displayOn";
        },
      },
    );
  }

  start(): void {
    this.listen();
    // While the PC is not steered, or does not show anything, the screen of the TV is better protected. While the app is hidden,
    // whatever is in front decides.
    new Screensaver(APP_ID, () => document.hidden || !this.link || this.signal === false || !this.pcDisplayActive).start();
    this.signalWatch = watchSignal(this.settings.hdmiInput, (signal) => {
      this.signal = signal;
      this.refresh();
    });
    void call(`${SERVICE}keepDeveloperMode`, { enabled: this.settings.extendDeveloperMode });
    this.visibilityChanged();
  }

  private listen(): void {
    document.addEventListener("visibilitychange", () => this.visibilityChanged());
    document.addEventListener("cursorStateChange", (event) => {
      this.pointerShown = (event as CustomEvent<{ visibility: boolean }>).detail.visibility;
      this.refresh();
    });
    for (const type of ["focus", "blur"]) {
      window.addEventListener(type, () => {
        this.focused = type === "focus";
        this.refresh();
      });
    }

    document.addEventListener("keydown", (event) => this.keyDown(event));
    document.addEventListener("keyup", (event) => {
      this.motion.shake(performance.now());
      this.buttons.up(event.keyCode);
      if (!this.dialogKeys.delete(event.keyCode)) this.notices.attention();
    });
    document.addEventListener("mousedown", (event) => {
      if (event.button !== 0 || !this.remoteIsForPc) return;
      // Otherwise the page would take the focus away from where it is.
      event.preventDefault();
      this.motion.shake(performance.now());
      this.press.down();
    });
    document.addEventListener("mouseup", (event) => {
      if (event.button !== 0) return;
      this.motion.shake(performance.now());
      this.press.up();
      this.notices.attention();
    });
    document.addEventListener("wheel", (event) => {
      this.motion.shake(performance.now());
      const delta = wheelDelta(event);
      if (this.remoteIsForPc && delta !== 0) this.send({ type: "wheel", delta });
    });
  }

  /** Whether there is nothing between the remote and the PC. */
  private get remoteIsForPc(): boolean {
    return this.link !== undefined && this.focused && !this.screen.hasDialog && !this.keyboard.visible;
  }

  private visibilityChanged(): void {
    if (document.hidden) {
      this.connector.stop();
      this.picture.hide();
    } else {
      this.focused = true;
      // The service may have been restarted while the app was in the background.
      this.signalWatch?.renew();
      this.picture.show();
      this.connector.start();
    }
    this.refresh();
  }

  /** Brings everything in line with what has changed. */
  private refresh(): void {
    const connected = this.link !== undefined;
    if (!connected) {
      this.keyboard.hide();
      if (this.shutDownDialog) this.screen.closeDialog(this.shutDownDialog);
    }

    const forPc = this.remoteIsForPc;
    if (!forPc) {
      this.press.cancel();
      if (!this.keyboard.visible) this.buttons.releaseAll();
    }
    const steering = forPc && this.pointerShown;
    if (steering !== this.steering) {
      this.steering = steering;
      this.sensors.active = steering;
      this.waitingMove = { dx: 0, dy: 0 };
      this.send({ type: "pointerVisible", visible: steering });
    }
    this.showTvCursor(!forPc);

    const { signal, failure, settings } = this;
    const problem = document.hidden ? undefined : findProblem(connected, failure, signal, settings.directHdmi);
    // With a connection the remote can still wake the screen of the PC, if no dialog is in the way.
    this.notices.update(problem, connected);
  }

  /** The pointer that moves is that of the PC, so the one of the TV becomes transparent. */
  private showTvCursor(show: boolean): void {
    if (show) system.setCursor?.("default");
    else system.setCursor?.(decodeURIComponent(new URL("no-cursor.png", location.href).pathname), 0, 0);
  }

  private moved(sample: Sample): void {
    const { dx, dy } = this.motion.update(sample);
    const waiting = this.waitingMove;
    waiting.dx += dx;
    waiting.dy += dy;
    if ((waiting.dx === 0 && waiting.dy === 0) || this.link?.congested) return;
    this.waitingMove = { dx: 0, dy: 0 };
    // Movement that had to wait is sent with the time of its last part.
    this.press.move(limit(waiting.dx), limit(waiting.dy), sample.time);
  }

  private keyDown(event: KeyboardEvent): void {
    const code = event.keyCode;
    // A held key repeats, and the hand that holds it does not shake any more.
    if (!event.repeat) this.motion.shake(performance.now());
    if (this.screen.hasDialog) {
      this.dialogKeys.add(code);
      this.screen.keyDown(event);
    } else if (!this.link) {
      if (code === Key.Back) system.platformBack?.();
    } else if (!this.keyboard.visible) {
      event.preventDefault();
      this.buttons.down(code, event.repeat);
    } else if (code === Key.Back) {
      event.preventDefault();
      this.keyboard.hide();
    } else if (!this.keyboard.handles(code)) {
      this.buttons.down(code, event.repeat);
      if (code === Key.Ok) this.keyboard.clear();
    }
  }

  private confirmShutDown(): void {
    const { title, advice, confirm } = this.texts.shutDown;
    this.shutDownDialog = {
      title,
      text: advice,
      buttons: [
        { label: confirm, action: () => this.send({ type: "shutDownConfirmed" }) },
        { label: this.texts.cancel, action: () => {} },
      ],
      dismissed: () => {},
    };
    this.screen.openDialog(this.shutDownDialog);
  }

  private async wakePc(): Promise<boolean> {
    const reply = await call(`${SERVICE}wake`, { targets: this.settings.wake });
    return reply.returnValue === true;
  }

  private send(message: TvMessage): void {
    this.link?.send(message);
  }
}

function limit(pixels: number): number {
  return Math.min(Math.max(pixels, -MAX_MOVE), MAX_MOVE);
}
