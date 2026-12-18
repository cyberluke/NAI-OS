#!/usr/bin/env node
/**
 * Reports the exact strings missing from a target locale across every canonical
 * NAI OS catalog. Output is a JSON report (unique strings + per-catalog keys) so
 * translations can be produced once and applied everywhere.
 *
 * Usage:
 *   node scripts/i18n-missing.mjs --locale zh-CN [--out report.json]
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import YAML from "yaml";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const locale = (args.find((a) => a.startsWith("--locale="))?.split("=")[1] ?? "zh-CN").trim();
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
  return flatten(YAML.parse(fs.readFileSync(file, "utf8")) ?? {});
}

const unique = new Map();
const perCatalog = {};
let totalMissing = 0;

for (const catalog of catalogs.sort()) {
  const relative = path.relative(root, catalog).replaceAll("\\", "/");
  const reference = load(path.join(catalog, "en.yml"));
  if (!reference) continue;
  const target = load(path.join(catalog, `${locale}.yml`));

  const missing = [];
  for (const [key, value] of reference) {
    if (!key) continue;
    if (target && target.has(key)) continue;
    missing.push(key);
    totalMissing++;
    const text = String(value ?? "");
    const entry = unique.get(text) ?? { count: 0, keys: [] };
    entry.count++;
    if (entry.keys.length < 6) entry.keys.push(`${relative}:${key}`);
    unique.set(text, entry);
  }

  if (missing.length > 0) {
    perCatalog[relative] = { missing: missing.length, keys: missing };
  }
}

const report = {
  locale,
  catalogs: catalogs.length,
  totalMissing,
  uniqueMissing: unique.size,
  strings: [...unique.entries()]
    .sort((a, b) => b[1].count - a[1].count)
    .map(([source, entry]) => ({ source, count: entry.count, sampleKeys: entry.keys })),
  catalogsWithGaps: perCatalog,
};

const output = JSON.stringify(report, null, 2);
if (outArg) {
  fs.writeFileSync(path.resolve(root, outArg), output + "\n", "utf8");
  console.log(
    `${locale}: ${totalMissing} missing slots, ${unique.size} unique strings -> ${outArg}`,
  );
} else {
  console.log(output);
}
