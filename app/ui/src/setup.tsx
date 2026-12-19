// SPDX-License-Identifier: Apache-2.0

import icon from "../../icons/icon.svg";
import { useEffect, useState } from "preact/hooks";
import { toFailure, type SetupStep, type Start } from "./backend";
import { Button, FailureMessage, Icon, ProgressBar, useUi } from "./components";
import { compareVersions, isDevelopment } from "./version";

/** In this order. The progress bar shows how many are done. */
const STEPS: SetupStep[] = [
  "preparing",
  "closing_old_version",
  "copying_files",
  "registering",
  "starting_service",
  "starting_tray",
];

type Phase =
  | { name: "ask"; refused: boolean }
  | { name: "running"; step: SetupStep }
  | { name: "done" }
  | { name: "failed"; error: unknown };

export function Setup({ start }: { start: Start }) {
  const { t, backend } = useUi();
  const [phase, setPhase] = useState<Phase>(
    start.installNow ? { name: "running", step: "preparing" } : { name: "ask", refused: false },
  );

  const install = async () => {
    setPhase({ name: "running", step: "preparing" });
    try {
      const allowed = await backend.install((step) => setPhase({ name: "running", step }));
      setPhase(allowed ? { name: "done" } : { name: "ask", refused: true });
    } catch (error) {
      setPhase({ name: "failed", error });
    }
  };

  useEffect(() => {
    if (start.installNow) void install();
  }, []);

  const { installed, version } = start;
  const development = isDevelopment(version) || (installed !== null && isDevelopment(installed));
  const order = installed === null || development ? null : compareVersions(installed, version);
  const updating = order !== null && order < 0;
  const older = order !== null && order > 0;

  return (
    <main class="setup">
      <img src={icon} alt="" width="88" height="88" />
      <h1>{t.productName}</h1>

      {phase.name === "ask" && (
        <>
          {updating && <p class="label">{t.setup.updateTitle}</p>}
          {older && <p class="label">{t.setup.olderTitle}</p>}
          {development && <p class="label">{t.setup.developmentTitle}</p>}
          <p>
            {development
              ? t.setup.developmentHint
              : updating
              ? t.setup.updateHint(installed!, version)
              : older
                ? t.setup.olderHint(installed!, version)
                : t.setup.intro}
          </p>
          <div class="setup-action">
            <Button primary large onClick={install}>
              {updating ? t.setup.update : older ? t.setup.older : t.setup.install}
            </Button>
            {phase.refused ? (
              <p class="note" role="alert">
                {t.setup.refused}
              </p>
            ) : (
              <p class="hint">{t.setup.installHint}</p>
            )}
          </div>
        </>
      )}

      {phase.name === "running" && (
        <div class="setup-action">
          <ProgressBar
            label={t.setup.steps[phase.step]}
            fraction={STEPS.includes(phase.step) ? STEPS.indexOf(phase.step) / STEPS.length : null}
          />
        </div>
      )}

      {phase.name === "done" && (
        <div class="setup-action" role="status">
          <p class="done">
            <Icon name="check" />
            {t.setup.done}
          </p>
          <p class="hint">{t.setup.doneHint}</p>
        </div>
      )}

      {phase.name === "failed" && (
        <FailureMessage
          failure={toFailure(phase.error)}
          title={t.setup.failed}
          advice={
            // A known cause has its own advice.
            toFailure(phase.error).code !== "other"
              ? undefined
              : installed === null
                ? t.setup.failedHint
                : t.setup.failedUpdateHint
          }
        >
          {/* The same file would only fail the same way. */}
          {toFailure(phase.error).code !== "setupFileChanged" && <Button onClick={install}>{t.tryAgain}</Button>}
        </FailureMessage>
      )}

      {!isDevelopment(version) && <footer>{t.setup.version(version)}</footer>}
    </main>
  );
}
