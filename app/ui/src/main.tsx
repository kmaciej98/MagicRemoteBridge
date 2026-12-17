// SPDX-License-Identifier: Apache-2.0

import { render } from "preact";
import { toFailure, type Backend } from "./backend";
import { FailureMessage, Ui } from "./components";
import { Settings } from "./settings";
import { Setup } from "./setup";
import "./style.css";
import { tauri } from "./tauri";
import { texts } from "./texts";

async function chooseBackend(): Promise<Backend> {
  // The fake is left out of the program: the condition is false at build time.
  if (import.meta.env.DEV) return (await import("./fake")).createFake(new URLSearchParams(location.search));
  return tauri;
}

if (!import.meta.env.DEV) {
  // It is a window, not a web page: "Reload" and "Save as" make no sense here.
  window.addEventListener("contextmenu", (event) => {
    if (!(event.target instanceof HTMLInputElement)) event.preventDefault();
  });
}

const backend = await chooseBackend();
try {
  const start = await backend.start();
  document.documentElement.lang = start.language;
  render(
    <Ui.Provider value={{ t: texts[start.language], backend }}>
      {start.mode === "setup" ? <Setup start={start} /> : <Settings version={start.version} />}
    </Ui.Provider>,
    document.body,
  );
} catch (error) {
  // Without the program's answer the browser knows the language best.
  const language = navigator.language.startsWith("pl") ? "pl" : "en";
  document.documentElement.lang = language;
  render(
    <Ui.Provider value={{ t: texts[language], backend }}>
      <main>
        <FailureMessage failure={toFailure(error)} />
      </main>
    </Ui.Provider>,
    document.body,
  );
}
// The window appears in any case: a hidden window would look as if nothing had happened.
void backend.ready().catch(() => {});
