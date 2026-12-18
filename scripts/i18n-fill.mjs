#!/usr/bin/env node
/**
 * Fills missing locale keys from a translation memory built out of the same
 * locale's existing translations across all catalogs. "Cancel" translated in
 * one widget is reused everywhere; conflicting translations are never guessed.
 *
 * Usage:
 *   node scripts/i18n-fill.mjs --locale=zh-CN            # report only
 *   node scripts/i18n-fill.mjs --locale=zh-CN --apply    # write catalogs
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseDocument, parse } from "yaml";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const locale = (args.find((a) => a.startsWith("--locale="))?.split("=")[1] ?? "zh-CN").trim();
const apply = args.includes("--apply");
const outArg = args.find((a) => a.startsWith("--out="))?.split("=")[1];

const catalogs = [];
(function walk(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    if (["node_modules", "target", ".git"].includes(entry.name)) continue;
    const full = path.join(directory, entry.name);
    if (entry.name === "translations") {
      catalogs.push(full);
      continue;
    }
    walk(full);
  }
})(path.join(root, "src"));

const backend = path.join(root, "src/background/i18n");
if (fs.existsSync(path.join(backend, "en.yml"))) catalogs.push(backend);

function flatten(value, prefix = "", out = new Map()) {
  if (value === null || value === undefined) {
    out.set(prefix, "");
    return out;
  }
  if (typeof value !== "object" || Array.isArray(value)) {
    out.set(prefix, value);
    return out;
  }
  for (const [key, child] of Object.entries(value)) {
    flatten(child, prefix ? `${prefix}.${key}` : key, out);
  }
  return out;
}

function load(file) {
  if (!fs.existsSync(file)) return null;
  return flatten(parse(fs.readFileSync(file, "utf8")) ?? {});
}

// Translation memory: english value -> set of existing translations.
const memory = new Map();
for (const catalog of catalogs) {
  const english = load(path.join(catalog, "en.yml"));
  const target = load(path.join(catalog, `${locale}.yml`));
  if (!english || !target) continue;
  for (const [key, source] of english) {
    if (!key) continue;
    if (!target.has(key)) continue;
    const translated = target.get(key);
    if (typeof translated !== "string" || translated.trim() === "") continue;
    if (typeof source !== "string" || source.trim() === "") continue;
    const entry = memory.get(source) ?? new Set();
    entry.add(translated);
    memory.set(source, entry);
  }
}

const unambiguous = new Map();
for (const [source, values] of memory) {
  if (values.size === 1) unambiguous.set(source, [...values][0]);
}

const filled = [];
const remaining = new Map();
let filledSlots = 0;

for (const catalog of catalogs.sort()) {
  const relative = path.relative(root, catalog).replaceAll("\\", "/");
  const english = load(path.join(catalog, "en.yml"));
  if (!english) continue;
  const targetFile = path.join(catalog, `${locale}.yml`);
  const target = load(targetFile);

  const document = parseDocument(fs.existsSync(targetFile) ? fs.readFileSync(targetFile, "utf8") : "");
  let changed = false;

  for (const [key, source] of english) {
    if (!key) continue;
    if (target && target.has(key)) continue;
    if (typeof source !== "string") continue;

    if (unambiguous.has(source)) {
      document.setIn(key.split("."), unambiguous.get(source));
      filled.push({ catalog: relative, key, source });
      filledSlots++;
      changed = true;
      continue;
    }

    const entry = remaining.get(source) ?? { count: 0, keys: [] };
    entry.count++;
    if (entry.keys.length < 6) entry.keys.push(`${relative}:${key}`);
    remaining.set(source, entry);
  }

  if (apply && changed) {
    fs.mkdirSync(path.dirname(targetFile), { recursive: true });
    fs.writeFileSync(targetFile, document.toString(), "utf8");
  }
}

const report = {
  locale,
  applied: apply,
  memoryStrings: memory.size,
  unambiguousStrings: unambiguous.size,
  filledSlots,
  remainingUnique: remaining.size,
  remainingSlots: [...remaining.values()].reduce((sum, entry) => sum + entry.count, 0),
  remaining: [...remaining.entries()]
    .sort((a, b) => b[1].count - a[1].count)
    .map(([source, entry]) => ({ source, count: entry.count, sampleKeys: entry.keys })),
  filled,
};

if (outArg) {
  fs.writeFileSync(path.resolve(root, outArg), JSON.stringify(report, null, 2) + "\n", "utf8");
}

console.log(
  `${locale}: memory ${memory.size} strings (${unambiguous.size} unambiguous); ` +
    `${apply ? "filled" : "would fill"} ${filledSlots} slot(s); ` +
    `${report.remainingSlots} slot(s) / ${report.remainingUnique} unique still missing`,
);
if (outArg) console.log(`report: ${outArg}`);
