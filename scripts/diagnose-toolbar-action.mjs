// Diagnose a Fancy Toolbar plugin action exactly the way the toolbar runs it.
//
// The toolbar compiles `plugin.onClick` / `plugin.onClickV2` with
// `sandbox.compile(source)` and executes it with
// `executor({ ...scope, ...{ SeelenCommand, invoke, open } }).run()` — a
// SYNCHRONOUS, fire-and-forget call. This script replays that pipeline against
// a plugin YAML so a "button does nothing" bug is diagnosable without clicking:
// it reports whether the action compiles, whether it throws, and which
// commands reached the `invoke` gate.
//
// Usage:
//   node scripts/diagnose-toolbar-action.mjs src/static/plugins/tb_nai_lattice/metadata.yml
//
// Exit codes: 0 action compiled and invoked at least one command; 1 action
// threw; 2 action compiled but never invoked anything.

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import Sandbox from "@nyariv/sandboxjs";

const file = process.argv[2];
if (!file) {
  console.error("usage: node scripts/diagnose-toolbar-action.mjs <plugin-metadata.yml>");
  process.exit(64);
}

function unquote(value) {
  const text = String(value).trim();
  if (
    (text.startsWith('"') && text.endsWith('"')) ||
    (text.startsWith("'") && text.endsWith("'"))
  ) {
    return text.slice(1, -1);
  }
  return text;
}

/** Minimal front-matter reader: we only need `plugin.onClick(V2)` from the YAML. */
function readOnClick(yaml) {
  const lines = yaml.split(/\r?\n/);
  const pluginIdx = lines.findIndex((line) => /^plugin:\s*$/.test(line));
  const scope = pluginIdx >= 0 ? lines.slice(pluginIdx + 1) : lines;

  for (let i = 0; i < scope.length; i++) {
    const match = /^(\s+)(onClickV2|onClick):\s*(.*)$/.exec(scope[i]);
    if (!match) continue;
    const [, indent, key, rest] = match;
    if (rest && !/^[|>][-+]?$/.test(rest.trim())) {
      return { key, source: unquote(rest) };
    }
    // Block scalar: keep every following line that is deeper indented.
    const body = [];
    for (let j = i + 1; j < scope.length; j++) {
      const line = scope[j];
      if (line.trim() === "") {
        body.push("");
        continue;
      }
      const lineIndent = line.length - line.trimStart().length;
      if (lineIndent <= indent.length) break;
      body.push(line);
    }
    const baseIndent = Math.min(
      ...body.filter((line) => line.trim() !== "").map((line) => line.length - line.trimStart().length),
    );
    return {
      key,
      source: body.map((line) => line.slice(baseIndent)).join("\n"),
    };
  }
  return null;
}

const yaml = readFileSync(resolve(file), "utf8");
const action = readOnClick(yaml);
if (!action) {
  console.error(`no plugin.onClick/onClickV2 found in ${file}`);
  process.exit(1);
}

console.log(`plugin: ${file}`);
console.log(`key:    ${action.key}`);
console.log(`source: ${action.source.split("\n").length} line(s)`);

const calls = [];
const SeelenCommand = new Proxy(
  { OpenLatticeDashboard: "open_lattice_dashboard" },
  { get: (target, prop) => target[prop] ?? String(prop) },
);

const scope = {
  SeelenCommand,
  invoke(command, args) {
    calls.push({ command, args });
    // Mirror the toolbar's void wrapper: return undefined, never a Promise.
    return undefined;
  },
  open(path) {
    calls.push({ command: "open_file", args: { path } });
    return undefined;
  },
  trigger(widgetId) {
    calls.push({ command: "trigger_widget", args: { widgetId } });
    return undefined;
  },
};

const sandbox = new Sandbox();
let executor;
try {
  executor = sandbox.compile(action.source);
} catch (error) {
  console.error(`compile failed: ${error}`);
  process.exit(1);
}

try {
  executor({ ...scope }).run();
} catch (error) {
  console.error(`execution threw: ${error}`);
  process.exit(1);
}

if (calls.length === 0) {
  console.error("execution completed but no command was invoked");
  process.exit(2);
}

console.log("invoked:");
for (const call of calls) {
  console.log(`  ${call.command} ${JSON.stringify(call.args ?? null)}`);
}
if (!calls.some((call) => call.command === "open_lattice_dashboard")) {
  console.error("open_lattice_dashboard was not among the invoked commands");
  process.exit(2);
}
console.log("OK: the action reaches open_lattice_dashboard");
