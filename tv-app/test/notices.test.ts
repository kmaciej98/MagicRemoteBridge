// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { findProblem, Notices } from "../src/app/notices.ts";
import type { Dialog } from "../src/app/screen.ts";
import { textsFor } from "../src/app/texts.ts";

const texts = textsFor("en-US");

class FakeScreen {
  message: string | undefined;
  dialog: Dialog | undefined;
  onChange = (): void => {};

  showMessage(text: string | undefined): void {
    this.message = text;
  }

  openDialog(dialog: Dialog): void {
    this.dialog = dialog;
    this.onChange();
  }

  closeDialog(dialog: Dialog): void {
    if (this.dialog !== dialog) return;
    this.dialog = undefined;
    this.onChange();
  }

  press(label: string): void {
    const { dialog } = this;
    const button = dialog?.buttons.find((b) => b.label === label);
    assert.ok(dialog && button, `no button "${label}"`);
    this.closeDialog(dialog);
    button.action();
  }
}

function setUp(wakeTargets = 1) {
  mock.timers.enable({ apis: ["setTimeout"] });
  const screen = new FakeScreen();
  const wake = mock.fn(() => Promise.resolve(true));
  const settings = { hdmiInput: 3, wake: Array(wakeTargets).fill({ mac: "", broadcast: "" }) };
  return { screen, wake, notices: new Notices(screen, texts, settings, wake) };
}

test("problems are found in the right order", () => {
  assert.equal(findProblem(true, "unreachable", true, true), undefined);
  assert.equal(findProblem(false, "unreachable", undefined, true), "unreachable");
  assert.equal(findProblem(false, "pairing", true, true), "pairing");
  assert.equal(findProblem(false, "unreachable", false, true), "noSignal");
  assert.equal(findProblem(true, "unreachable", false, false), undefined);
});

test("a short problem is not mentioned", () => {
  const { screen, notices } = setUp();
  notices.update("unreachable");
  mock.timers.tick(2000);
  notices.update(undefined);
  mock.timers.tick(60000);
  assert.deepEqual([screen.message, screen.dialog], [undefined, undefined]);
  mock.timers.reset();
});

test("first comes a message, then a dialog, and both go away with the problem", () => {
  const { screen, notices } = setUp();
  // The app looks for problems again whenever a dialog opens or closes.
  let problem: "noSignal" | undefined = "noSignal";
  screen.onChange = () => notices.update(problem);
  notices.update(problem);
  mock.timers.tick(3000);
  assert.equal(screen.message, "No signal on HDMI 3");
  assert.equal(screen.dialog, undefined);
  mock.timers.tick(10000);
  assert.equal(screen.message, undefined);
  assert.equal((screen.dialog as Dialog | undefined)?.title, texts.noSignal.title);
  problem = undefined;
  notices.update(problem);
  assert.equal(screen.dialog, undefined);
  mock.timers.tick(60000);
  assert.deepEqual([screen.message, screen.dialog], [undefined, undefined]);
  mock.timers.reset();
});

test("a dialog that was closed comes back when the user presses something, or after a while", () => {
  const { screen, notices } = setUp();
  screen.onChange = () => notices.update("unreachable");
  notices.update("unreachable");
  mock.timers.tick(12000);
  screen.press(texts.close);
  assert.equal(screen.message, texts.unreachable.message);
  mock.timers.tick(60000);
  assert.deepEqual([screen.message, screen.dialog], [undefined, undefined]);
  notices.attention();
  assert.equal((screen.dialog as Dialog | undefined)?.title, texts.unreachable.title);
  screen.press(texts.close);
  mock.timers.tick(5 * 60000 - 1);
  assert.equal(screen.dialog, undefined);
  mock.timers.tick(1);
  assert.ok(screen.dialog);
  mock.timers.reset();
});

test("a message does not stay on the screen for long, and comes back when the user presses something", () => {
  const { screen, notices } = setUp();
  notices.update("noSignal", true);
  notices.attention();
  assert.equal(screen.message, undefined);
  mock.timers.tick(2500);
  assert.equal(screen.message, "No signal on HDMI 3");
  mock.timers.tick(60000);
  assert.equal(screen.message, undefined);
  notices.attention();
  assert.equal(screen.message, "No signal on HDMI 3");
  assert.equal(screen.dialog, undefined);
  mock.timers.reset();
});

test("after waking the PC the user hears about the problem again only when it lasts", () => {
  const { screen, notices, wake } = setUp();
  screen.onChange = () => notices.update("unreachable");
  notices.update("unreachable");
  mock.timers.tick(12000);
  screen.press(texts.wake);
  assert.equal(wake.mock.callCount(), 1);
  assert.equal(screen.message, texts.waking);
  mock.timers.tick(44000);
  assert.equal(screen.dialog, undefined);
  mock.timers.tick(1000);
  assert.ok(screen.dialog);
  mock.timers.reset();
});

test("waking is only offered when it can help", () => {
  for (const [problem, targets] of [["pairing", 1], ["unreachable", 0]] as const) {
    const { screen, notices } = setUp(targets);
    notices.update(problem);
    mock.timers.tick(12000);
    assert.deepEqual(screen.dialog?.buttons.map((b) => b.label), [texts.close]);
    mock.timers.reset();
  }
});

test("while the PC is connected there is no dialog", () => {
  const { screen, notices } = setUp();
  notices.update("noSignal", true);
  mock.timers.tick(30000);
  assert.equal(screen.message, "No signal on HDMI 3");
  mock.timers.tick(300000);
  assert.equal(screen.dialog, undefined);
  mock.timers.reset();
});

test("Polish is for Polish TVs, English for all others", () => {
  assert.equal(textsFor("pl-PL").cancel, "Anuluj");
  assert.equal(textsFor("pl").cancel, "Anuluj");
  for (const language of ["en-GB", "de-DE", "plx", ""]) assert.equal(textsFor(language).cancel, "Cancel");
});
