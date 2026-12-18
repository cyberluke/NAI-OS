#!/usr/bin/env node
/**
 * Localization coverage audit for the canonical NAI OS catalogs.
 *
 * Every UI owns an `i18n/translations` directory; `src/background/i18n` is the
 * backend catalog. This script treats `en.yml` as the source of truth for keys
 * and reports, per catalog and per target locale, how many keys are missing or
 * empty. It writes nothing.
 *
 * Usage:
 *   node scripts/i18n-audit.mjs                 # cs, sk, vi, zh-CN
 *   node scripts/i18n-audit.mjs --locales cs,sk
 *   node scripts/i18n-audit.mjs --json
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import YAML from "yaml";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const json = args.includes("--json");
const localeArg = args.find((arg) => arg.startsWith("--locales="));
const locales = (localeArg ? localeArg.slice("--locales=".length) : "cs,sk,vi,zh-CN")
  .split(",")
  .map((value) => value.trim())
  .filter(Boolean);

const catalogs = [];
for (const base of ["src"]) {
  walk(path.join(root, base));
}
catalogs.sort();

function walk(directory) {
  let entries;
  try {
    entries = fs.readdirSync(directory, { withFileTypes: true });
  } catch {
    return;
  }

  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    if (entry.name === "node_modules" || entry.name === "target" || entry.name === ".git") continue;
    const full = path.join(directory, entry.name);
    if (entry.name === "translations") {
      catalogs.push(full);
      continue;
    }
    walk(full);
  }
}

// The backend catalog has no `translations` subdirectory.
for (const extra of ["src/background/i18n"]) {
  const full = path.join(root, extra);
  if (fs.existsSync(path.join(full, "en.yml"))) catalogs.push(full);
}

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
    const next = prefix ? `${prefix}.${key}` : key;
    flatten(child, next, out);
  }
  return out;
}

function load(file) {
  if (!fs.existsSync(file)) return null;
  const text = fs.readFileSync(file, "utf8");
  try {
    return flatten(YAML.parse(text) ?? {});
  } catch (error) {
    throw new Error(`${file}: ${error.message}`);
  }
}

const rows = [];
const totals = new Map(locales.map((locale) => [locale, { missing: 0, empty: 0, keys: 0 }]));

for (const catalog of catalogs) {
  const relative = path.relative(root, catalog).replaceAll("\\", "/");
  const reference = load(path.join(catalog, "en.yml"));
  if (!reference) continue;

  const referenceKeys = [...reference.keys()].filter((key) => key.length > 0);
  const row = { catalog: relative, keys: referenceKeys.length, locales: {} };

  for (const locale of locales) {
    const target = load(path.join(catalog, `${locale}.yml`));
    let missing = 0;
    let empty = 0;
    for (const key of referenceKeys) {
      if (!target || !target.has(key)) {
        missing++;
        continue;
      }
      const value = target.get(key);
      if (value === "" || value === null || value === undefined) empty++;
    }

    row.locales[locale] = { missing, empty };
    const total = totals.get(locale);
    total.keys += referenceKeys.length;
    total.missing += missing;
    total.empty += empty;
  }

  rows.push(row);
}

if (json) {
  console.log(JSON.stringify({ locales, totals: Object.fromEntries(totals), rows }, null, 2));
  process.exit(0);
}

const header = ["catalog", "keys", ...locales.map((locale) => `${locale} miss/empty`)];
const table = rows.map((row) => [
  row.catalog,
  String(row.keys),
  ...locales.map((locale) => `${row.locales[locale].missing}/${row.locales[locale].empty}`),
]);

const widths = header.map((cell, index) =>
  Math.max(cell.length, ...table.map((row) => (row[index] ?? "").length)),
);

function line(cells) {
  return cells.map((cell, index) => cell.padEnd(widths[index])).join("  ");
}

console.log(line(header));
console.log(widths.map((width) => "-".repeat(width)).join("  "));
for (const row of table) console.log(line(row));
console.log("");
for (const locale of locales) {
  const total = totals.get(locale);
  console.log(
    `${locale}: ${total.missing} missing, ${total.empty} empty, of ${total.keys} keys ` +
      `(${((100 * (total.keys - total.missing)) / Math.max(1, total.keys)).toFixed(1)}% present)`,
  );
}
