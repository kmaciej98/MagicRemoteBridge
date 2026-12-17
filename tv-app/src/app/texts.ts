// SPDX-License-Identifier: Apache-2.0

// Every text of the app. Polish has the type of the English table, so a missing translation does not compile.

const en = {
  noSignal: {
    message: (input: number) => `No signal on HDMI ${input}`,
    title: "No picture from the PC",
    advice: (input: number) => `There is no signal on HDMI ${input}. The PC may be off or asleep.`,
  },
  unreachable: {
    message: "Connecting to the PC…",
    title: "The PC does not answer",
    advice: "It may be off, asleep or in another network. This app keeps trying to connect.",
  },
  pairing: {
    message: "The PC does not recognise this TV",
    title: "The PC does not recognise this TV",
    advice: "Open MagicRemoteBridge on the PC and install the app on the TV again.",
  },
  shutDown: {
    title: "Shut down the PC?",
    advice: "Unsaved work will be lost.",
    confirm: "Shut down",
  },
  wake: "Wake the PC",
  waking: "Waking the PC…",
  wakeFailed: "The TV could not send the wake-up signal",
  cancel: "Cancel",
  close: "Close",
};

export type Texts = typeof en;

const pl: Texts = {
  noSignal: {
    message: (input) => `Brak sygnału na HDMI ${input}`,
    title: "Brak obrazu z komputera",
    advice: (input) => `Na wejściu HDMI ${input} nie ma sygnału. Komputer może być wyłączony lub uśpiony.`,
  },
  unreachable: {
    message: "Łączenie z komputerem…",
    title: "Komputer nie odpowiada",
    advice: "Może być wyłączony, uśpiony albo w innej sieci. Aplikacja cały czas próbuje się połączyć.",
  },
  pairing: {
    message: "Komputer nie rozpoznaje tego telewizora",
    title: "Komputer nie rozpoznaje tego telewizora",
    advice: "Otwórz MagicRemoteBridge na komputerze i zainstaluj aplikację na telewizorze jeszcze raz.",
  },
  shutDown: {
    title: "Wyłączyć komputer?",
    advice: "Niezapisana praca przepadnie.",
    confirm: "Wyłącz",
  },
  wake: "Obudź komputer",
  waking: "Budzenie komputera…",
  wakeFailed: "Telewizor nie mógł wysłać sygnału budzenia",
  cancel: "Anuluj",
  close: "Zamknij",
};

/** `language` is what the browser reports, for example "pl-PL". */
export function textsFor(language: string): Texts {
  return /^pl\b/i.test(language) ? pl : en;
}
