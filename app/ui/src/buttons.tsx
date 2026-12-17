// SPDX-License-Identifier: Apache-2.0

import { useEffect, useRef, useState } from "preact/hooks";
import type { Action, ActionType, ButtonId, MouseButton } from "./backend";
import { Button, Card, PageTitle, Section, Select, useUi } from "./components";
import { combinationName, isModifier, keyCode, ordered } from "./keys";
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
                key={button}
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
            label={t.buttons.mouse[action.button]}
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
            onChange={(command) => complete({ type: "command", command })}
          />
        )}
      </div>
    </div>
  );
}

function CommandField(props: { label: string; command: string; onChange: (command: string) => void }) {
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
        if (command !== "") props.onChange(command);
      }}
    />
  );
}

/** Press the button, then the keys. The combination is complete when the first key is released. */
function KeyRecorder(props: { label: string; keys: number[]; onChange: (keys: number[]) => void }) {
  const { t } = useUi();
  const [recording, setRecording] = useState(false);
  const [held, setHeld] = useState<number[]>([]);
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!recording) return;
    let pressed: number[] = [];
    const finish = () => {
      setRecording(false);
      setHeld([]);
      if (pressed.length > 0) props.onChange(pressed);
    };
    const down = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      const code = keyCode(event);
      if (code === null || event.repeat) return;
      // One ordinary key together with any modifiers.
      pressed = ordered([...pressed.filter((key) => isModifier(key) || isModifier(code)), code]);
      setHeld(pressed);
    };
    const up = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      // The release of the Enter or Space that started the recording does not count.
      if (pressed.length > 0) finish();
    };
    const cancel = () => {
      pressed = [];
      finish();
    };
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", up, true);
    window.addEventListener("blur", cancel);
    button.current?.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("keydown", down, true);
      window.removeEventListener("keyup", up, true);
      window.removeEventListener("blur", cancel);
      button.current?.removeEventListener("blur", cancel);
    };
  }, [recording]);

  const text = recording
    ? combinationName(held, t) || t.buttons.recording
    : combinationName(props.keys, t) || t.buttons.record;

  return (
    <button
      ref={button}
      type="button"
      class={`button keys${recording ? " recording" : ""}`}
      aria-label={`${props.label}: ${text}`}
      onClick={() => setRecording(true)}
    >
      {text}
    </button>
  );
}
