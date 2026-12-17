// SPDX-License-Identifier: Apache-2.0

import { useEffect, useState } from "preact/hooks";
import type { Action, ActionType, ButtonId, KeyEvent, MouseButton } from "./backend";
import { Button, Card, PageTitle, Section, Select, useUi } from "./components";
import { combinationName, isModifier, ordered } from "./keys";
import type { Texts } from "./texts";

type Bindings = Record<ButtonId, Action>;

const DIGITS = Array.from({ length: 10 }, (_, digit) => `key_${48 + digit}`);

const GROUPS: { heading: (t: Texts) => string; buttons: ButtonId[] }[] = [
  { heading: (t) => t.buttons.main, buttons: ["click", "long_press", "key_13", "key_461"] },
  { heading: (t) => t.buttons.colours, buttons: ["key_403", "key_404", "key_405", "key_406"] },
  { heading: (t) => t.buttons.media, buttons: ["key_33", "key_34", "key_415", "key_19", "key_417", "key_412", "key_413"] },
  { heading: (t) => t.buttons.arrows, buttons: ["key_38", "key_40", "key_37", "key_39"] },
  { heading: (t) => t.buttons.digits, buttons: [...DIGITS, "key_8"] },
];

const COLOURS: Record<ButtonId, string> = {
  key_403: "#d13438",
  key_404: "#128a3e",
  key_405: "#e8b400",
  key_406: "#0f6cbd",
};

const ACTIONS: ActionType[] = ["mouse", "keys", "toggle_keyboard", "command", "shut_down", "nothing"];
const MOUSE_BUTTONS: MouseButton[] = ["left", "right", "middle", "back", "forward"];

function buttonName(button: ButtonId, t: Texts): string {
  if (button in t.buttons.names) return t.buttons.names[button as keyof typeof t.buttons.names];
  return t.buttons.digit(Number(button.slice("key_".length)) - 48);
}

export function Buttons(props: {
  bindings: Bindings;
  defaults: Bindings;
  onChange: (bindings: Bindings) => void;
  onBack: () => void;
}) {
  const { t } = useUi();
  return (
    <main>
      <PageTitle title={t.buttons.title} onBack={props.onBack} />
      {GROUPS.map((group) => (
        <Section key={group.buttons[0]} heading={group.heading(t)}>
          <Card>
            {group.buttons.map((button) => (
              <Binding
                // A new action, for example after restoring the defaults, starts the row anew.
                key={`${button} ${JSON.stringify(props.bindings[button])}`}
                name={buttonName(button, t)}
                colour={COLOURS[button]}
                action={props.bindings[button] ?? { type: "nothing" }}
                onChange={(action) => props.onChange({ ...props.bindings, [button]: action })}
              />
            ))}
          </Card>
        </Section>
      ))}
      <div class="page-end">
        <Button onClick={() => props.onChange(props.defaults)}>{t.buttons.reset}</Button>
      </div>
    </main>
  );
}

function Binding(props: {
  name: string;
  colour: string | undefined;
  action: Action;
  onChange: (action: Action) => void;
}) {
  const { t } = useUi();
  const { name, action, onChange } = props;
  // Keys and commands are saved once they are complete; until then the choice lives only here.
  const [chosen, setChosen] = useState<ActionType | null>(null);
  const type = chosen ?? action.type;

  const choose = (next: ActionType) => {
    if (next === action.type) return setChosen(null);
    if (next === "keys" || next === "command") return setChosen(next);
    setChosen(null);
    onChange(next === "mouse" ? { type: next, button: "left" } : { type: next });
  };
  const complete = (next: Action) => {
    setChosen(null);
    onChange(next);
  };

  return (
    <div class="binding" role="group" aria-label={name}>
      <span class="label">
        {props.colour && <span class="swatch" style={{ background: props.colour }} />}
        {name}
      </span>
      <div class="binding-controls">
        <Select
          label={t.buttons.actionFor(name)}
          value={type}
          options={ACTIONS.map((value) => ({ value, label: t.buttons.actions[value] }))}
          onChange={choose}
        />
        {type === "mouse" && action.type === "mouse" && (
          <Select
            label={t.buttons.mouseFor(name)}
            value={action.button}
            options={MOUSE_BUTTONS.map((value) => ({ value, label: t.buttons.mouse[value] }))}
            onChange={(button) => onChange({ type: "mouse", button })}
          />
        )}
        {type === "keys" && (
          <KeyRecorder
            label={t.buttons.keysFor(name)}
            keys={action.type === "keys" ? action.keys : []}
            onChange={(keys) => complete({ type: "keys", keys })}
          />
        )}
        {type === "command" && (
          <CommandField
            label={t.buttons.commandFor(name)}
            command={action.type === "command" ? action.command : ""}
            onChange={complete}
          />
        )}
      </div>
    </div>
  );
}

/** An empty command means that the button does nothing. */
function CommandField(props: { label: string; command: string; onChange: (action: Action) => void }) {
  const { t } = useUi();
  return (
    <input
      type="text"
      aria-label={props.label}
      placeholder={t.buttons.commandPlaceholder}
      spellcheck={false}
      maxLength={1000}
      defaultValue={props.command}
      onChange={(event) => {
        const command = event.currentTarget.value.trim();
        props.onChange(command === "" ? { type: "nothing" } : { type: "command", command });
      }}
    />
  );
}

const ESCAPE = 0x1b;
/** After Esc alone there is this long to cancel with a second Esc. Otherwise Esc is the key. */
const ESCAPE_AGAIN_MS = 1500;

/**
 * Press the button, then the keys. The combination is complete when all keys are released. The program catches every
 * key meanwhile, also those that Windows would act on, so the keyboard cannot leave: Esc twice cancels, and so does the
 * Cancel button or clicking anywhere else.
 */
function KeyRecorder(props: { label: string; keys: number[]; onChange: (keys: number[]) => void }) {
  const { t, backend } = useUi();
  const [recording, setRecording] = useState(false);
  const [held, setHeld] = useState<number[]>([]);
  const [escapePending, setEscapePending] = useState(false);

  useEffect(() => {
    if (!recording) return;
    let stopped = false;
    let stop: (() => Promise<void>) | null = null;
    let timer = 0;
    const down = new Set<number>();
    let combination: number[] = [];
    let escapeOnce = false;

    const end = (keys: number[] | null) => {
      if (stopped) return;
      stopped = true;
      window.clearTimeout(timer);
      void stop?.();
      setRecording(false);
      setHeld([]);
      setEscapePending(false);
      if (keys) props.onChange(keys);
    };
    const released = (keys: number[]) => {
      const escape = keys.length === 1 && keys[0] === ESCAPE;
      if (escape && escapeOnce) return end(null);
      if (!escape) return end(keys);
      escapeOnce = true;
      setEscapePending(true);
      timer = window.setTimeout(() => end([ESCAPE]), ESCAPE_AGAIN_MS);
    };
    const listener = ({ key, down: pressed }: KeyEvent) => {
      if (pressed) {
        if (down.has(key)) return;
        down.add(key);
        if (combination.length === 0 && !(key === ESCAPE && escapeOnce)) {
          window.clearTimeout(timer);
          escapeOnce = false;
          setEscapePending(false);
        }
        // One ordinary key together with any modifiers.
        combination = ordered([...combination.filter((other) => isModifier(other) || isModifier(key)), key]);
        setHeld(combination);
      } else if (down.delete(key) && down.size === 0 && combination.length > 0) {
        const keys = combination;
        combination = [];
        released(keys);
      }
    };

    const cancel = () => end(null);
    window.addEventListener("blur", cancel);
    void backend.recordKeys(listener).then(
      (stopRecording) => {
        stop = stopRecording;
        if (stopped) void stop();
      },
      cancel,
    );
    return () => {
      window.removeEventListener("blur", cancel);
      end(null);
    };
  }, [recording]);

  if (!recording) {
    const text = combinationName(props.keys, t) || t.buttons.record;
    return (
      <button
        type="button"
        class="button keys"
        aria-label={`${props.label}: ${text}`}
        onClick={() => setRecording(true)}
      >
        {text}
      </button>
    );
  }
  const text = combinationName(held, t) || t.buttons.recording;
  return (
    <span class="recorder">
      <span class="button keys recording" role="status" aria-label={`${text}. ${t.buttons.recordingHint}`}>
        {text}
      </span>
      <span class="hint">{escapePending ? t.buttons.escapeAgain : t.buttons.recordingHint}</span>
      <Button onClick={() => setRecording(false)}>{t.cancel}</Button>
    </span>
  );
}
