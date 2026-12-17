// SPDX-License-Identifier: Apache-2.0

// Writes THIRD-PARTY-LICENSES.txt: the licences of everything that ends up in MagicRemoteBridge.exe.
// Run `node tools/licenses.mjs` after changing dependencies. It fails if one has a licence that is not in ALLOWED.

import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ALLOWED = new Set([
  "0BSD",
  "Apache-2.0",
  "Apache-2.0 WITH LLVM-exception",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "BSL-1.0",
  "CC0-1.0",
  "ISC",
  "MIT",
  "MPL-2.0",
  "Unicode-3.0",
  "Unlicense",
  "Zlib",
]);

const TARGET = "x86_64-pc-windows-msvc";
const ROOT_CRATE = "magic-remote-bridge";
/** Folders whose npm dependencies are compiled into the program. */
const NPM_PROJECTS = ["app/ui", "tv-app"];

const root = dirname(dirname(fileURLToPath(import.meta.url)));

/** Rust crates that are linked into the program: no build tools, no tests, no compile-time macros. */
function crates() {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET], {
      cwd: root,
      maxBuffer: 1 << 28,
    }),
  );
  const packages = new Map(metadata.packages.map((entry) => [entry.id, entry]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const isMacro = (entry) => entry.targets.some((target) => target.kind.includes("proc-macro"));

  const seen = new Set();
  const visit = (id) => {
    if (seen.has(id) || isMacro(packages.get(id))) return;
    seen.add(id);
    for (const dependency of nodes.get(id).deps) {
      if (dependency.dep_kinds.some(({ kind }) => kind === null)) visit(dependency.pkg);
    }
  };
  visit(metadata.packages.find(({ name }) => name === ROOT_CRATE).id);

  return [...seen]
    .map((id) => packages.get(id))
    .filter(({ source }) => source !== null)
    .map(({ name, version, license, repository, authors, manifest_path }) => ({
      name,
      version,
      license,
      repository,
      authors,
      folder: dirname(manifest_path),
    }));
}

function npmPackages(project) {
  const folder = join(root, project);
  if (!existsSync(join(folder, "package.json"))) return [];
  const { dependencies = {} } = JSON.parse(readFileSync(join(folder, "package.json"), "utf8"));
  return Object.keys(dependencies).map((name) => {
    const packageFolder = join(folder, "node_modules", name);
    const { version, license, repository, author } = JSON.parse(
      readFileSync(join(packageFolder, "package.json"), "utf8"),
    );
    return {
      name,
      version,
      license,
      repository: repository?.url ?? repository,
      authors: author ? [author.name ?? author] : [],
      folder: packageFolder,
    };
  });
}

/** Whether an SPDX expression can be satisfied with the allowed licences. "/" is an old way to write OR. */
function isAllowed(expression) {
  const tokens = expression.replaceAll("/", " OR ").match(/\(|\)|[^\s()]+(?: WITH [^\s()]+)?/g) ?? [];
  let position = 0;
  const either = () => {
    let result = both();
    while (tokens[position] === "OR") {
      position++;
      result = both() || result;
    }
    return result;
  };
  const both = () => {
    let result = single();
    while (tokens[position] === "AND") {
      position++;
      result = single() && result;
    }
    return result;
  };
  const single = () => {
    const token = tokens[position++];
    if (token !== "(") return ALLOWED.has(token);
    const result = either();
    position++;
    return result;
  };
  return either();
}

/** Licence and notice files of a package. Where MIT is one of the choices, its text is enough. */
function texts({ folder, license }) {
  const files = readdirSync(folder, { withFileTypes: true })
    .filter((entry) => entry.isFile() && /^(licen[sc]e|copying|copyright|notice|unlicense)/i.test(entry.name))
    .map(({ name }) => name)
    .filter((name) => !/\.(spdx|rs|json|html)$/i.test(name));
  const mit = files.filter((name) => /mit/i.test(name));
  const chosen =
    /\bOR\b|\//.test(license) && mit.length > 0
      ? [...mit, ...files.filter((name) => /^(notice|copyright)/i.test(name))]
      : files;
  return chosen.map((name) => readFileSync(join(folder, name), "utf8").replaceAll("\r\n", "\n").trim());
}

const packages = [...crates(), ...NPM_PROJECTS.flatMap(npmPackages)].sort((a, b) =>
  a.name < b.name ? -1 : a.name > b.name ? 1 : a.version < b.version ? -1 : 1,
);

const refused = packages.filter(({ license }) => !license || !isAllowed(license));
if (refused.length > 0) {
  console.error("These licences are not allowed:");
  for (const { name, version, license } of refused) console.error(`  ${name} ${version}: ${license}`);
  process.exit(1);
}

// Packages with the same text share it.
const groups = new Map();
const withoutText = [];
for (const entry of packages) {
  const found = texts(entry);
  if (found.length === 0) withoutText.push(entry);
  for (const text of found) groups.set(text, [...(groups.get(text) ?? []), entry]);
}

// Comes inside the crate webview2-com-sys, which does not mention it.
groups.set(readFileSync(join(root, "tools/licenses/webview2-loader.txt"), "utf8").replaceAll("\r\n", "\n").trim(), [
  { name: "Microsoft WebView2 loader", version: "1", license: "BSD-3-Clause" },
]);

const line = "=".repeat(100);
const title = ({ name, version, license }) => `${name} ${version} (${license})`;
const parts = [
  "MagicRemoteBridge contains the software listed here. Their licences follow.",
  "The Rust standard library is also part of the program: Copyright The Rust Project Contributors, MIT OR Apache-2.0.",
];
if (withoutText.length > 0) {
  parts.push(
    [
      "These packages come without a licence file. Their licence is the standard text of the name in brackets:",
      "https://spdx.org/licenses/",
      "",
      ...withoutText.map((entry) => [title(entry), ...entry.authors, entry.repository].filter(Boolean).join(", ")),
    ].join("\n"),
  );
}
for (const [text, users] of groups) parts.push([line, ...users.map(title), line, "", text].join("\n"));

writeFileSync(join(root, "THIRD-PARTY-LICENSES.txt"), `${parts.join("\n\n")}\n`);
console.log(`THIRD-PARTY-LICENSES.txt: ${packages.length} packages, ${withoutText.length} without a licence file`);
