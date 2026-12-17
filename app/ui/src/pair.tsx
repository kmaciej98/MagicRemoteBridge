// SPDX-License-Identifier: Apache-2.0

import { useEffect, useRef, useState } from "preact/hooks";
import { toFailure, type KeyChanged, type State, type Tv } from "./backend";
import { Button, Card, Dialog, FailureMessage, PageTitle, Spinner, TextField, useTask, useUi } from "./components";

const PASSPHRASE_LENGTH = 6;

export function isIpv4(text: string): boolean {
  const parts = text.split(".");
  return parts.length === 4 && parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255);
}

/** Adds a TV, or connects again to a known one after it changed its address, passphrase or key. */
export function Pair(props: { tv: Tv | null; onDone: (state: State, address: string) => void; onBack: () => void }) {
  const { t, backend } = useUi();
  const [address, setAddress] = useState(props.tv?.address ?? "");
  const [passphrase, setPassphrase] = useState("");
  const [keyChanged, setKeyChanged] = useState<KeyChanged | null>(null);
  const { busy, failure, run, clear } = useTask();
  // Leaving the page cancels a pairing, and what it answers later is of no interest any more.
  const left = useRef(false);

  const trimmed = address.trim();
  const code = failure ? toFailure(failure).code : null;

  // The button was disabled while connecting and lost the focus: continue where something has to be corrected.
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (failure === null) return;
    form.current?.querySelector<HTMLElement>('[aria-invalid="true"], button[type="submit"]')?.focus();
  }, [failure]);

  const pair = (acceptKey: string | null) =>
    run(async () => {
      if (!isIpv4(trimmed)) throw { code: "badAddress", detail: null };
      const request = { id: props.tv?.id ?? null, address: trimmed, passphrase: passphrase.trim(), acceptKey };
      const paired = await backend.pairTv(request);
      if (left.current) return;
      if ("keyChanged" in paired) setKeyChanged(paired.keyChanged);
      else props.onDone(paired.state, trimmed);
    });

  const back = () => {
    if (busy) void backend.cancelPairing();
    left.current = true;
    props.onBack();
  };

  return (
    <main>
      <PageTitle title={props.tv ? t.pair.titleAgain : t.pair.titleAdd} onBack={back} />

      <Card>
        <h2>{t.pair.stepsLabel}</h2>
        <ol class="steps">
          <li>
            <p>{t.pair.stepInstall}</p>
            <p class="hint">
              {t.pair.stepAccount}{" "}
              <button type="button" class="link" onClick={() => void backend.openLink("developerAccount")}>
                {t.pair.account}
              </button>
            </p>
          </li>
          <li>
            <p>{t.pair.stepDevMode}</p>
          </li>
          <li>
            <p>{t.pair.stepKeyServer}</p>
          </li>
        </ol>
      </Card>

      <Card>
        <form
          ref={form}
          aria-busy={busy}
          onSubmit={(event) => {
            event.preventDefault();
            void pair(null);
          }}
        >
          <h2>{t.pair.formLabel}</h2>
          <TextField
            label={t.pair.address}
            hint={t.pair.addressHint}
            value={address}
            invalid={code === "badAddress" || code === "unreachable"}
            placeholder="192.168.1.20"
            maxLength={40}
            disabled={busy}
            onInput={(value) => {
              setAddress(value);
              clear();
            }}
          />
          <TextField
            label={t.pair.passphrase}
            hint={t.pair.passphraseHint}
            value={passphrase}
            invalid={code === "wrongPassphrase"}
            maxLength={PASSPHRASE_LENGTH + 10}
            monospaced
            disabled={busy}
            onInput={(value) => {
              setPassphrase(value);
              clear();
            }}
          />
          {failure !== null && <FailureMessage failure={toFailure(failure)} />}
          <Button
            primary
            large
            submit
            disabled={busy || trimmed === "" || passphrase.trim().length !== PASSPHRASE_LENGTH}
          >
            {busy && <Spinner />}
            {busy ? t.pair.connecting : t.pair.connect}
          </Button>
        </form>
      </Card>
      {keyChanged && (
        <Dialog title={t.tv.keyChanged} onClose={() => setKeyChanged(null)}>
          <p>{t.tv.keyChangedText}</p>
          <dl class="keys-compared">
            <dt>{t.tv.keyBefore}</dt>
            <dd class="technical">{keyChanged.before}</dd>
            <dt>{t.tv.keyNow}</dt>
            <dd class="technical">{keyChanged.now}</dd>
          </dl>
          <div class="dialog-buttons">
            <Button
              primary
              onClick={() => {
                setKeyChanged(null);
                void pair(keyChanged.now);
              }}
            >
              {t.tv.keyAccept}
            </Button>
            <Button onClick={() => setKeyChanged(null)}>{t.cancel}</Button>
          </div>
        </Dialog>
      )}
    </main>
  );
}
