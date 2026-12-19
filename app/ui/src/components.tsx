// SPDX-License-Identifier: Apache-2.0

import { createContext, type ComponentChildren } from "preact";
import { useContext, useEffect, useId, useRef, useState } from "preact/hooks";
import type { Backend, Failure } from "./backend";
import type { Texts } from "./texts";

export const Ui = createContext<{ t: Texts; backend: Backend } | null>(null);

export function useUi() {
  const ui = useContext(Ui);
  if (!ui) throw new Error("Ui context is missing");
  return ui;
}

/* Icons: 20 px, drawn with the text colour */

const ICONS = {
  back: <path d="M9 4 3 10l6 6M3 10h14" />,
  check: <path d="m4 10.5 4 4 8-9" />,
  chevronDown: <path d="m5 8 5 5 5-5" />,
  chevronRight: <path d="m8 5 5 5-5 5" />,
  link: <path d="M8.5 6H7a4 4 0 0 0 0 8h1.5M11.5 6H13a4 4 0 0 1 0 8h-1.5M7 10h6" />,
  plus: <path d="M10 4v12M4 10h12" />,
  trash: <path d="M3.5 5.5h13M8 5.5V4a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.5M5 5.5l.8 10a1.5 1.5 0 0 0 1.5 1.5h5.4a1.5 1.5 0 0 0 1.5-1.5l.8-10M8.5 8.5v5M11.5 8.5v5" />,
  tv: <path d="M4 4h12a1.5 1.5 0 0 1 1.5 1.5v7A1.5 1.5 0 0 1 16 14H4a1.5 1.5 0 0 1-1.5-1.5v-7A1.5 1.5 0 0 1 4 4ZM7 17h6" />,
  warning: <path d="M10 2.5a7.5 7.5 0 1 1 0 15 7.5 7.5 0 0 1 0-15ZM10 6.3v4.4M10 13.4v.1" />,
};

export type IconName = keyof typeof ICONS;

export function Icon({ name }: { name: IconName }) {
  return (
    <svg class="icon" viewBox="0 0 20 20" aria-hidden="true">
      {ICONS[name]}
    </svg>
  );
}

export function Spinner() {
  return <span class="spinner" aria-hidden="true" />;
}

/* Controls */

interface ButtonProps {
  describedBy?: string;
  children: ComponentChildren;
  onClick?: () => void;
  primary?: boolean;
  large?: boolean;
  disabled?: boolean;
  submit?: boolean;
}

export function Button({ describedBy, children, onClick, primary, large, disabled, submit }: ButtonProps) {
  return (
    <button
      aria-describedby={describedBy}
      type={submit ? "submit" : "button"}
      class={`button${primary ? " primary" : ""}${large ? " large" : ""}`}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

export function IconButton(props: {
  icon: IconName;
  label: string;
  onClick: () => void;
  disabled?: boolean;
  describedBy?: string;
}) {
  return (
    <button
      type="button"
      class="icon-button"
      title={props.label}
      aria-label={props.label}
      aria-describedby={props.describedBy}
      disabled={props.disabled}
      onClick={props.onClick}
    >
      <Icon name={props.icon} />
    </button>
  );
}

export interface Option<T> {
  value: T;
  label: string;
}

interface SelectProps<T> {
  id?: string;
  describedBy?: string;
  label?: string;
  value: T;
  options: Option<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
}

/** A native list, so that keyboard and screen readers work as everywhere else. Values may be of any type. */
export function Select<T>({ id, describedBy, label, value, options, onChange, disabled }: SelectProps<T>) {
  return (
    <span class="select">
      <select
        id={id}
        aria-label={label}
        aria-describedby={describedBy}
        disabled={disabled}
        value={String(options.findIndex((option) => option.value === value))}
        onChange={(event) => {
          const option = options[Number(event.currentTarget.value)];
          if (option) onChange(option.value);
        }}
      >
        {options.map((option, index) => (
          <option key={index} value={String(index)}>
            {option.label}
          </option>
        ))}
      </select>
      <Icon name="chevronDown" />
    </span>
  );
}

export function Switch(props: {
  id?: string;
  checked: boolean;
  onChange: (on: boolean) => void;
  describedBy?: string;
  disabled?: boolean;
}) {
  return (
    <input
      id={props.id}
      class="switch"
      type="checkbox"
      role="switch"
      checked={props.checked}
      disabled={props.disabled}
      aria-describedby={props.describedBy}
      onChange={(event) => props.onChange(event.currentTarget.checked)}
    />
  );
}

export function Checkbox(props: { label: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <label class="checkbox">
      <input
        type="checkbox"
        checked={props.checked}
        onChange={(event) => props.onChange(event.currentTarget.checked)}
      />
      {props.label}
    </label>
  );
}

/** Buttons side by side of which one is chosen. */
export function Segments<T extends number | string>(props: {
  label: string;
  value: T;
  options: Option<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
}) {
  const name = useId();
  return (
    <fieldset class="segments" disabled={props.disabled}>
      <legend class="label">{props.label}</legend>
      <div>
        {props.options.map((option) => (
          <label key={option.value}>
            <input
              type="radio"
              name={name}
              checked={option.value === props.value}
              onChange={() => props.onChange(option.value)}
            />
            <span>{option.label}</span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}

/* Layout */

export function Card({ children }: { children: ComponentChildren }) {
  return <div class="card">{children}</div>;
}

export function Section({ heading, children }: { heading: string; children: ComponentChildren }) {
  const id = useId();
  return (
    <section aria-labelledby={id}>
      <h2 id={id}>{heading}</h2>
      {children}
    </section>
  );
}

interface RowProps {
  /** For a control that something else refers to. */
  id?: string;
  label: string;
  hint?: string;
  /** Shown when the setting has to reach the TV first. */
  note?: string | false;
  /** Gets the ids that connect the control with its label and hint. */
  control: (ids: { id: string; describedBy: string }) => ComponentChildren;
}

/** One setting: text on the left, its control on the right. */
export function Row({ id: known, label, hint, note, control }: RowProps) {
  const generated = useId();
  const id = known ?? generated;
  const describedBy = `${id}-hint`;
  return (
    <div class="row">
      <div class="row-text">
        <label class="label" for={id}>
          {label}
        </label>
        <div id={describedBy}>
          {hint && <p class="hint">{hint}</p>}
          {note && <p class="note">{note}</p>}
        </div>
      </div>
      <div class="row-control">{control({ id, describedBy })}</div>
    </div>
  );
}

/**
 * A row whose control is a button with its own text. The text of the row only describes it: a screen reader reads the
 * button's text first, as it is seen.
 */
export function ActionRow(props: { label: string; hint?: string; control: (describedBy: string) => ComponentChildren }) {
  const id = useId();
  return (
    <div class="row">
      <div class="row-text">
        <p class="label" id={`${id}-label`}>
          {props.label}
        </p>
        {props.hint && (
          <p class="hint" id={`${id}-hint`}>
            {props.hint}
          </p>
        )}
      </div>
      <div class="row-control">{props.control(props.hint ? `${id}-label ${id}-hint` : `${id}-label`)}</div>
    </div>
  );
}

/** Title of a sub-page. Takes the focus, so that keyboard and screen reader continue from here. */
export function PageTitle({ title, onBack }: { title: string; onBack: () => void }) {
  const { t } = useUi();
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    heading.current?.focus();
    window.scrollTo(0, 0);
  }, []);
  return (
    <header class="page-title">
      <IconButton icon="back" label={t.back} onClick={onBack} />
      <h1 ref={heading} tabIndex={-1}>
        {title}
      </h1>
    </header>
  );
}

/* Messages */

export function ProgressBar({ label, fraction }: { label: string; fraction: number | null }) {
  const percent = fraction === null ? undefined : Math.round(fraction * 100);
  return (
    <div class="progress">
      <p role="status">{label}</p>
      <div
        class={percent === undefined ? "bar busy" : "bar"}
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
      >
        <span style={percent === undefined ? undefined : { width: `${percent}%` }} />
      </div>
    </div>
  );
}

export function FailureMessage(props: {
  failure: Failure;
  title?: string;
  advice?: string;
  children?: ComponentChildren;
}) {
  const { t } = useUi();
  const explained = t.errors[props.failure.code] ?? t.errors.other;
  return (
    <div class="message error" role="alert">
      <Icon name="warning" />
      <div>
        <p class="label">{props.title ?? explained.title}</p>
        <p>{props.advice ?? explained.advice}</p>
        {props.failure.detail && (
          <details>
            <summary>{t.details}</summary>
            <p class="technical">{props.failure.detail}</p>
          </details>
        )}
        {props.children && <div class="actions">{props.children}</div>}
      </div>
    </div>
  );
}

/** Modal window. Closes with Escape; the browser keeps the focus inside and gives it back afterwards. */
export function Dialog(props: { title: string; onClose: () => void; children: ComponentChildren }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  return (
    <dialog ref={dialog} aria-labelledby={id} onClose={props.onClose}>
      <h2 id={id}>{props.title}</h2>
      {props.children}
    </dialog>
  );
}

interface TextFieldProps {
  label: string;
  hint: string;
  value: string;
  onInput: (value: string) => void;
  invalid?: boolean;
  disabled?: boolean;
  placeholder?: string;
  maxLength: number;
  monospaced?: boolean;
}

export function TextField(props: TextFieldProps) {
  const { label, hint, value, onInput, invalid, disabled, placeholder, maxLength, monospaced } = props;
  const id = useId();
  return (
    <div class="field">
      <label class="label" for={id}>
        {label}
      </label>
      <input
        id={id}
        type="text"
        class={monospaced ? "monospaced" : undefined}
        disabled={disabled}
        placeholder={placeholder}
        maxLength={maxLength}
        autoComplete="off"
        autoCapitalize="off"
        autoCorrect="off"
        spellcheck={false}
        value={value}
        aria-describedby={`${id}-hint`}
        aria-invalid={invalid}
        onInput={(event) => onInput(event.currentTarget.value)}
      />
      <p class="hint" id={`${id}-hint`}>
        {hint}
      </p>
    </div>
  );
}

/** Runs something that can fail and remembers how it went. */
export function useTask() {
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<unknown>(null);
  const run = async (task: () => Promise<void>) => {
    setBusy(true);
    setFailure(null);
    try {
      await task();
    } catch (error) {
      setFailure(error);
    } finally {
      setBusy(false);
    }
  };
  return { busy, failure, run, clear: () => setFailure(null) };
}
