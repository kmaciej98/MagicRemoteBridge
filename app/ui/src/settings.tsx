// SPDX-License-Identifier: Apache-2.0

import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  isUsablePort,
  toFailure,
  type Failure,
  type Outdated,
  type Progress,
  type Settings as SettingsData,
  type State,
  type Status,
  type Tv,
  type TvOptions,
  type TvStep,
} from "./backend";
import { Buttons } from "./buttons";
import {
  ActionRow,
  Button,
  Card,
  Checkbox,
  Dialog,
  FailureMessage,
  Icon,
  IconButton,
  ProgressBar,
  Row,
  Section,
  Segments,
  Select,
  Spinner,
  Switch,
  useTask,
  useUi,
  type IconName,
  type Option,
} from "./components";
import pointer from "../../icons/pointer.svg";
import { Pair } from "./pair";
import { SaveQueue } from "./saving";
import type { Texts } from "./texts";

const STATUS_INTERVAL_MS = 2000;

type Page = { name: "main" } | { name: "pair"; tv: Tv | null } | { name: "buttons" };

/** What happened to the last installation on a TV. */
type Installation =
  | { tv: string; phase: "running"; progress: Progress<TvStep> }
  | { tv: string; phase: "done" }
  | { tv: string; phase: "failed"; failure: Failure };

export function Settings({ version }: { version: string }) {
  const { t, backend } = useUi();
  const [state, setState] = useState<State | null>(null);
  const [status, setStatus] = useState<Status | "unknown" | null>(null);
  const [failure, setFailure] = useState<unknown>(null);
  const [page, setPage] = useState<Page>({ name: "main" });
  const [selected, setSelected] = useState<string | null>(null);
  const [installation, setInstallation] = useState<Installation | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);

  const load = async (loaded: (state: State) => void) => {
    try {
      loaded(await backend.state());
    } catch (error) {
      setFailure(error);
    }
  };

  const queue = useMemo(
    () =>
      new SaveQueue(setState, (error) => {
        setFailure(error);
        void load(setState);
      }),
    [],
  );

  const opened = (loaded: State) => {
    setFailure(null);
    setState(loaded);
    // With nothing to set up yet, adding a TV is the only thing to do.
    if (loaded.tvs.length === 0) setPage({ name: "pair", tv: null });
  };

  useEffect(() => {
    void load(opened);
  }, []);

  useEffect(() => {
    let stopped = false;
    let timer = 0;
    const poll = async () => {
      try {
        const next = await backend.status();
        if (!stopped) setStatus(next);
      } catch {
        if (!stopped) setStatus("unknown");
      } finally {
        if (!stopped) timer = window.setTimeout(poll, STATUS_INTERVAL_MS);
      }
    };
    void poll();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, []);

  if (!state) {
    return (
      <main>
        {failure === null ? (
          <p class="loading" role="status">
            <Spinner />
            {t.loading}
          </p>
        ) : (
          <LoadFailure
            failure={toFailure(failure)}
            onRetry={() => {
              setFailure(null);
              void load(opened);
            }}
            onReset={opened}
          />
        )}
      </main>
    );
  }

  const tv = state.tvs.find((known) => known.id === selected) ?? state.tvs[0] ?? null;

  const saveSettings = (change: Partial<SettingsData>) => {
    const settings = { ...state.settings, ...change };
    setFailure(null);
    setState({ ...state, settings });
    queue.add("settings", () => backend.saveSettings(settings));
  };

  const saveTv = (changed: Tv, change: Partial<TvOptions>) => {
    const options = { ...changed.options, ...change };
    setFailure(null);
    // A message about the last installation is out of date now, its progress is not.
    setInstallation((current) => (current?.phase === "running" ? current : null));
    setState({ ...state, tvs: state.tvs.map((known) => (known === changed ? { ...known, options } : known)) });
    queue.add(`tv ${changed.id}`, () => backend.saveTv(changed.id, options));
  };

  const saveStart = (on: boolean) => {
    setFailure(null);
    setState({ ...state, startWithWindows: on });
    queue.add("start", () => backend.setStartWithWindows(on));
  };

  const install = async (target: Tv) => {
    const show = (progress: Progress<TvStep>) => setInstallation({ tv: target.id, phase: "running", progress });
    show({ step: "connecting", fraction: null });
    try {
      setState(await backend.installOnTv(target.id, show));
      setInstallation({ tv: target.id, phase: "done" });
    } catch (error) {
      setInstallation({ tv: target.id, phase: "failed", failure: toFailure(error) });
    }
  };

  const openAdvanced = (control: "port" | "adapter") => {
    setAdvancedOpen(true);
    requestAnimationFrame(() => document.getElementById(control)?.focus());
  };

  if (page.name === "pair") {
    return (
      <Pair
        tv={page.tv}
        onBack={() => setPage({ name: "main" })}
        onDone={(next, address) => {
          setState(next);
          setSelected(next.tvs.find((known) => known.address === address)?.id ?? null);
          setInstallation(null);
          setPage({ name: "main" });
        }}
      />
    );
  }

  if (page.name === "buttons") {
    return (
      <Buttons
        bindings={state.settings.bindings}
        defaults={state.defaultBindings}
        onChange={(bindings) => saveSettings({ bindings })}
        onBack={() => setPage({ name: "main" })}
      />
    );
  }

  const installing = installation?.phase === "running";
  return (
    <main>
      <h1 class="visually-hidden">{t.productName}</h1>
      <StatusLine
        state={state}
        status={status}
        onAdvanced={openAdvanced}
        locked={installing}
        onInstall={(target) => {
          // The progress is shown on the card of that TV.
          setSelected(target.id);
          void install(target);
        }}
      />
      {failure !== null && <FailureMessage failure={toFailure(failure)} />}

      <Section heading={t.tv.heading}>
        {tv && (
          <TvCard
            key={tv.id}
            tv={tv}
            tvs={state.tvs}
            installation={installation?.tv === tv.id ? installation : null}
            locked={installing}
            onSelect={setSelected}
            onPair={() => setPage({ name: "pair", tv })}
            onInstall={() => void install(tv)}
            onOptions={(change) => saveTv(tv, change)}
            onRemoved={setState}
          />
        )}
        <Button large={!tv} primary={!tv} disabled={installing} onClick={() => setPage({ name: "pair", tv: null })}>
          <Icon name="plus" />
          {tv ? t.tv.addAnother : t.tv.add}
        </Button>
      </Section>

      <Section heading={t.pointer.heading}>
        <Card>
          <PointerSize
            value={state.settings.pointerSize}
            limits={state.pointerSizes}
            onChange={(pointerSize) => saveSettings({ pointerSize })}
          />
          <Row
            label={t.pointer.keepCursor}
            hint={t.pointer.keepCursorHint}
            control={(ids) => (
              <Switch
                {...ids}
                checked={state.settings.keepCursor}
                onChange={(keepCursor) => saveSettings({ keepCursor })}
              />
            )}
          />
        </Card>
      </Section>

      <Card>
        <Row
          label={t.startWithWindows}
          hint={t.startWithWindowsHint}
          control={(ids) => <Switch {...ids} checked={state.startWithWindows} onChange={saveStart} />}
        />
      </Card>

      <details
        class="advanced"
        open={advancedOpen}
        onToggle={(event) => setAdvancedOpen(event.currentTarget.open)}
      >
        <summary>
          <Icon name="chevronRight" />
          <h2>{t.advanced.heading}</h2>
        </summary>
        <Advanced
          version={version}
          state={state}
          tv={tv}
          onSettings={saveSettings}
          onTv={saveTv}
          locked={installing}
          onButtons={() => setPage({ name: "buttons" })}
          onFailure={setFailure}
        />
      </details>
    </main>
  );
}

/** There is nothing to show without the settings. Damaged ones can be replaced, for anything else there is a retry. */
function LoadFailure(props: { failure: Failure; onRetry: () => void; onReset: (state: State) => void }) {
  const { t, backend } = useUi();
  const { busy, failure, run } = useTask();
  return (
    <FailureMessage failure={failure === null ? props.failure : toFailure(failure)}>
      {props.failure.code === "badSettings" ? (
        <Button disabled={busy} onClick={() => void run(async () => props.onReset(await backend.resetSettings()))}>
          {t.status.reset}
        </Button>
      ) : (
        <span class="buttons">
          <Button onClick={props.onRetry}>{t.tryAgain}</Button>
          <Button disabled={busy} onClick={() => void run(() => backend.openLogs())}>
            {t.status.openLog}
          </Button>
        </span>
      )}
    </FailureMessage>
  );
}

/* Status */

interface StatusView {
  tone: "good" | "neutral" | "bad";
  icon: IconName | "busy";
  title: string;
  hint: string;
  action?: { label: string; run: () => void };
}

function StatusLine(props: {
  state: State;
  status: Status | "unknown" | null;
  onAdvanced: (control: "port" | "adapter") => void;
  onInstall: (tv: Tv) => void;
  /** An installation is running. */
  locked: boolean;
}) {
  const { t, backend } = useUi();
  const { busy, failure, run } = useTask();
  if (!props.status) return null;

  const unknown: StatusView = { tone: "bad", icon: "warning", title: t.status.unknown, hint: t.status.unknownHint };
  const view = props.status === "unknown" ? unknown : describe(props.state, props.status, t, {
    port: () => props.onAdvanced("port"),
    adapter: () => props.onAdvanced("adapter"),
    log: () => void run(() => backend.openLogs()),
    startService: () => void run(() => backend.startService()),
    install: props.onInstall,
  });
  return (
    <>
      <section class={`status ${view.tone}`} aria-label={t.status.label}>
        <span class="status-icon">{view.icon === "busy" ? <Spinner /> : <Icon name={view.icon} />}</span>
        <div role="status">
          <p class="status-title">{view.title}</p>
          <p class="hint">{view.hint}</p>
        </div>
        {view.action && (
          <Button disabled={busy || props.locked} onClick={view.action.run}>
            {view.action.label}
          </Button>
        )}
      </section>
      {failure !== null && <FailureMessage failure={toFailure(failure)} />}
    </>
  );
}

const BLOCKING: Outdated[] = ["version", "address", "port"];

/** The one thing worth saying now: what prevents the remote from working first, then the next step. */
function describe(
  state: State,
  status: Status,
  t: Texts,
  run: {
    port: () => void;
    adapter: () => void;
    log: () => void;
    startService: () => void;
    install: (tv: Tv) => void;
  },
): StatusView {
  const s = t.status;
  const bad = (title: string, hint: string, label?: string, action?: () => void): StatusView => ({
    tone: "bad",
    icon: "warning",
    title,
    hint,
    action: label && action ? { label, run: action } : undefined,
  });
  const neutral = (title: string, hint: string): StatusView => ({ tone: "neutral", icon: "tv", title, hint });

  if (status.service === "starting") return { ...neutral(s.starting, s.startingHint), icon: "busy" };
  if (status.service !== "running") return bad(s.stopped, s.stoppedHint, s.start, run.startService);

  const { problem } = status;
  switch (problem?.type) {
    case "port_in_use":
      return bad(s.portInUse(problem.port), s.portInUseHint, s.choosePort, run.port);
    case "cannot_listen":
      return bad(s.cannotListen(problem.port), s.cannotListenHint, s.choosePort, run.port);
    case "adapter_missing":
      return bad(s.adapterMissing, s.adapterMissingHint, s.chooseAdapter, run.adapter);
    case "no_input":
      return bad(s.noInput, s.noInputHint, s.openLog, run.log);
    case "other_users_logged_on":
      return bad(s.otherUsers, s.otherUsersHint);
    case "bad_config":
      return bad(s.badConfig, s.badConfigHint, s.openLog, run.log);
    case "tv_app_outdated": {
      const tv = state.tvs.find(({ address }) => address === problem.address);
      return tv
        ? bad(s.tvAppOutdated, s.tvAppOutdatedHint, t.tv.installAgain, () => run.install(tv))
        : bad(s.tvAppOutdated, s.tvAppOutdatedHint);
    }
  }

  if (status.connected.length > 0) {
    const names = status.connected.map(({ name }) => name).join(", ");
    return { tone: "good", icon: "check", title: s.connected(names), hint: s.connectedHint };
  }
  if (problem?.type === "unknown_tv") return bad(s.unknownTv, s.unknownTvHint(problem.address));
  if (state.tvs.length === 0) return neutral(s.noTv, s.noTvHint);
  const installed = state.tvs.filter((tv) => tv.installed);
  if (installed.length === 0) return neutral(s.notInstalled, s.notInstalledHint);
  // With an old address, port or protocol the app on the TV cannot work with this PC. Other changes can wait.
  const blocking = (tv: Tv) => tv.outdated.find((reason) => BLOCKING.includes(reason));
  const reason = installed.every(blocking) ? blocking(installed[0]!) : undefined;
  return reason ? bad(s.outdated, t.tv.outdated[reason]) : neutral(s.ready, s.readyHint);
}

/* TV */

function TvCard(props: {
  tv: Tv;
  tvs: Tv[];
  installation: Installation | null;
  locked: boolean;
  onSelect: (id: string) => void;
  onPair: () => void;
  onInstall: () => void;
  onOptions: (change: Partial<TvOptions>) => void;
  onRemoved: (state: State) => void;
}) {
  const { t } = useUi();
  const { tv, tvs, installation, locked } = props;
  const [removing, setRemoving] = useState(false);
  const outdated = tv.installed && tv.outdated.length > 0;

  return (
    <Card>
      <div class="tv">
        <Icon name="tv" />
        <div class="tv-name">
          {tvs.length > 1 ? (
            <Select
              label={t.tv.select}
              value={tv.id}
              options={tvs.map(({ id, name }) => ({ value: id, label: name }))}
              disabled={locked}
              onChange={props.onSelect}
            />
          ) : (
            <p class="label">{tv.name}</p>
          )}
          <p class="hint">{tv.address}</p>
        </div>
        <IconButton icon="link" label={t.tv.edit} disabled={locked} onClick={props.onPair} />
        <IconButton icon="trash" label={t.tv.remove} disabled={locked} onClick={() => setRemoving(true)} />
      </div>

      <Segments
        label={t.tv.hdmi}
        value={tv.options.hdmiInput}
        options={[1, 2, 3, 4].map((value) => ({ value, label: t.tv.hdmiInput(value) }))}
        disabled={locked}
        onChange={(hdmiInput) => props.onOptions({ hdmiInput })}
      />

      <div class="install">
        {outdated && !installation && (
          <div class="message notice">
            <Icon name="warning" />
            <div>
              {tv.outdated.map((reason) => (
                <p key={reason}>{t.tv.outdated[reason]}</p>
              ))}
            </div>
          </div>
        )}
        {installation?.phase === "failed" && (
          <FailureMessage failure={installation.failure}>
            {(installation.failure.code === "hostKeyChanged" || installation.failure.code === "wrongPassphrase" ||
              installation.failure.code === "devModeExpired") && <Button onClick={props.onPair}>{t.tv.edit}</Button>}
          </FailureMessage>
        )}
        {installation?.phase === "done" && (
          <p class="done" role="status">
            <Icon name="check" />
            {t.tv.installed}
          </p>
        )}
        {installation?.phase === "running" ? (
          <ProgressBar label={t.tv.steps[installation.progress.step]} fraction={installation.progress.fraction} />
        ) : (
          <>
            <Button large primary={!tv.installed || outdated} disabled={locked} onClick={props.onInstall}>
              {tv.installed ? t.tv.installAgain : t.tv.install}
            </Button>
            <p class="hint">{t.tv.keepOn}</p>
          </>
        )}
      </div>

      {removing && <RemoveTv tv={tv} onClose={() => setRemoving(false)} onRemoved={props.onRemoved} />}
    </Card>
  );
}

function RemoveTv(props: { tv: Tv; onClose: () => void; onRemoved: (state: State) => void }) {
  const { t, backend } = useUi();
  const [removeApp, setRemoveApp] = useState(props.tv.installed);
  const { busy, failure, run, clear } = useTask();

  const remove = () =>
    run(async () => {
      const state = await backend.removeTv(props.tv.id, removeApp);
      props.onClose();
      props.onRemoved(state);
    });

  return (
    <Dialog title={t.removeTv.title(props.tv.name)} onClose={props.onClose}>
      <Checkbox
        label={t.removeTv.removeApp}
        checked={removeApp}
        onChange={(on) => {
          setRemoveApp(on);
          clear();
        }}
      />
      {failure !== null && <FailureMessage failure={toFailure(failure)} />}
      <div class="dialog-buttons">
        <Button primary disabled={busy} onClick={() => void remove()}>
          {busy && <Spinner />}
          {t.removeTv.confirm}
        </Button>
        <Button disabled={busy} onClick={props.onClose}>
          {t.cancel}
        </Button>
      </div>
    </Dialog>
  );
}

/* Pointer */

/** A slider with a preview of the cursor in its size. */
function PointerSize(props: { value: number; limits: State["pointerSizes"]; onChange: (value: number) => void }) {
  const { t } = useUi();
  const { value, limits } = props;
  const filled = ((value - limits.min) / (limits.max - limits.min)) * 100;
  return (
    <div class="slider pointer-size">
      <label class="label" for="pointer-size">
        {t.pointer.size}
      </label>
      <output for="pointer-size">{t.pointer.percent(value)}</output>
      <div class="preview" aria-hidden="true">
        <img src={pointer} alt="" style={{ width: `${(PREVIEW_PX * value) / 100}px` }} />
      </div>
      <input
        id="pointer-size"
        type="range"
        min={limits.min}
        max={limits.max}
        step={5}
        value={value}
        style={{ "--filled": `${filled}%` }}
        aria-valuetext={t.pointer.percent(value)}
        aria-describedby="pointer-size-hint"
        onInput={(event) => props.onChange(event.currentTarget.valueAsNumber)}
      />
      <p class="hint" id="pointer-size-hint">
        {t.pointer.sizeHint}
      </p>
    </div>
  );
}

/** Height of the cursor in the preview at 100 %: what it is on a 1080p TV, at half the size of the window. */
const PREVIEW_PX = 48;

/* Advanced */

const SHUTDOWN_MINUTES = [30, 60, 120, 180, 240];
const MOTION_BUFFER_MS = [0, 10, 20, 30, 50, 75, 100];
const LONG_PRESS_MS = [400, 600, 800, 1000, 1200, 1500];

/** The usual choices, and the current value if it is not one of them. */
function withCurrent(values: number[], current: number | null): number[] {
  return current === null || values.includes(current) ? values : [...values, current].sort((a, b) => a - b);
}

function Advanced(props: {
  version: string;
  state: State;
  tv: Tv | null;
  onSettings: (change: Partial<SettingsData>) => void;
  onTv: (tv: Tv, change: Partial<TvOptions>) => void;
  /** An installation is running: what goes into it cannot change now. */
  locked: boolean;
  onButtons: () => void;
  onFailure: (error: unknown) => void;
}) {
  const { t, backend } = useUi();
  const { state, tv, locked, onSettings, onTv, onFailure } = props;
  const { settings, adapters } = state;
  const a = t.advanced;

  const adapterOptions: Option<string | null>[] = [
    { value: null, label: a.adapterAll },
    ...adapters.map(({ id, name, address }) => ({ value: id, label: `${name} (${address})` })),
  ];
  if (settings.adapter !== null && !adapters.some(({ id }) => id === settings.adapter)) {
    adapterOptions.push({ value: settings.adapter, label: a.adapterMissing });
  }

  const noteFor = (option: keyof TvOptions) => tv !== null && tv.outdated.includes(option) && t.tv.outdatedHere;
  const portNote = state.tvs.some(({ outdated }) => outdated.includes("port")) && t.tv.outdatedHere;

  return (
    <>
      <Card>
        <ActionRow
          label={a.buttons}
          hint={a.buttonsHint}
          control={(describedBy) => (
            <IconButton icon="chevronRight" label={a.buttons} describedBy={describedBy} onClick={props.onButtons} />
          )}
        />
        <Row
          label={a.shutdown}
          hint={a.shutdownHint}
          control={({ id }) => (
            <Select<number | null>
              id={id}
              value={settings.autoShutdownMinutes}
              options={[
                { value: null, label: a.shutdownOff },
                ...withCurrent(SHUTDOWN_MINUTES, settings.autoShutdownMinutes).map((minutes) => ({
                  value: minutes,
                  label: a.minutes(minutes),
                })),
              ]}
              onChange={(autoShutdownMinutes) => onSettings({ autoShutdownMinutes })}
            />
          )}
        />
        <Row
          label={a.motionBuffer}
          hint={a.motionBufferHint}
          control={({ id, describedBy }) => (
            <Select<number | null>
              id={id}
              describedBy={describedBy}
              value={settings.motionBufferMs}
              options={[
                { value: null, label: a.motionBufferAuto },
                ...withCurrent(MOTION_BUFFER_MS, settings.motionBufferMs).map((ms) => ({
                  value: ms,
                  label: a.milliseconds(ms),
                })),
              ]}
              onChange={(motionBufferMs) => onSettings({ motionBufferMs })}
            />
          )}
        />
        <Row
          id="adapter"
          label={a.adapter}
          control={({ id }) => (
            <Select<string | null>
              id={id}
              value={settings.adapter}
              options={adapterOptions}
              onChange={(adapter) => onSettings({ adapter })}
            />
          )}
        />
        <PortRow
          port={settings.port}
          blocked={state.blockedPorts}
          note={portNote}
          onChange={(port) => onSettings({ port })}
        />
      </Card>

      {tv && (
        <Card>
          <h3>{a.onTv(tv.name)}</h3>
          <Row
            label={a.longPress}
            note={noteFor("longPressMs")}
            control={({ id }) => (
              <Select
                id={id}
                disabled={locked}
                value={tv.options.longPressMs}
                options={withCurrent(LONG_PRESS_MS, tv.options.longPressMs).map((value) => ({
                  value,
                  label: a.seconds(String(value / 1000)),
                }))}
                onChange={(longPressMs) => onTv(tv, { longPressMs })}
              />
            )}
          />
          <Row
            label={a.directHdmi}
            hint={a.directHdmiHint}
            note={noteFor("directHdmi")}
            control={(ids) => (
              <Switch
                {...ids}
                disabled={locked}
                checked={tv.options.directHdmi}
                onChange={(directHdmi) => onTv(tv, { directHdmi })}
              />
            )}
          />
          <Row
            label={a.extendDevMode}
            hint={a.extendDevModeHint}
            note={noteFor("extendDevMode")}
            control={(ids) => (
              <Switch
                {...ids}
                disabled={locked}
                checked={tv.options.extendDevMode}
                onChange={(extendDevMode) => onTv(tv, { extendDevMode })}
              />
            )}
          />
          {tv.hostKey && (
            <div class="identity">
              <p>{t.tv.identity}</p>
              <p class="hint technical">{t.tv.identityHint(tv.hostKey)}</p>
            </div>
          )}
        </Card>
      )}

      <Card>
        <ActionRow
          label={a.logs}
          control={(describedBy) => (
            <Button describedBy={describedBy} onClick={() => void backend.openLogs().catch(onFailure)}>
              {a.open}
            </Button>
          )}
        />
        <ActionRow
          label={a.about(props.version)}
          hint={a.aboutHint}
          control={(describedBy) => (
            <Button describedBy={describedBy} onClick={() => void backend.openLicences().catch(onFailure)}>
              {a.licences}
            </Button>
          )}
        />
        <ActionRow
          label={a.uninstall}
          control={(describedBy) => (
            <Button describedBy={describedBy} onClick={() => void backend.uninstall().catch(onFailure)}>
              {a.uninstallButton}
            </Button>
          )}
        />
      </Card>
    </>
  );
}

function PortRow(props: {
  port: number;
  blocked: number[];
  note: string | false;
  onChange: (port: number) => void;
}) {
  const { t } = useUi();
  const [text, setText] = useState(String(props.port));
  const saved = useRef(props.port);
  if (saved.current !== props.port) {
    saved.current = props.port;
    setText(String(props.port));
  }

  const port = /^\d{1,5}$/.test(text.trim()) ? Number(text) : NaN;
  const valid = isUsablePort(port, props.blocked);
  const save = () => {
    if (valid && port !== props.port) props.onChange(port);
  };

  return (
    <div class="row">
      <div class="row-text">
        <label class="label" for="port">
          {t.advanced.port}
        </label>
        <div id="port-hint" role="status">
          {!valid && <p class="note">{t.advanced.portInvalid}</p>}
          {valid && props.note && <p class="note">{props.note}</p>}
        </div>
      </div>
      <div class="row-control">
        <input
          id="port"
          type="text"
          inputMode="numeric"
          maxLength={5}
          value={text}
          aria-invalid={!valid}
          aria-describedby="port-hint"
          onInput={(event) => setText(event.currentTarget.value)}
          onBlur={save}
          onKeyDown={(event) => event.key === "Enter" && save()}
        />
      </div>
    </div>
  );
}
