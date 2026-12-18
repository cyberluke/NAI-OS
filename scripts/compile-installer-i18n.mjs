#!/usr/bin/env node
/**
 * Compiles the canonical NAI OS installer strings into flat JSON catalogs for
 * Setup Center. The source of truth is NAI OS's own i18n tree
 * (`src/background/i18n/*.yml`, `setup:` section). Setup Center never keeps a
 * second copy of these strings.
 *
 * Usage:
 *   node scripts/compile-installer-i18n.mjs --out=<dir> [--locales=en,cs,sk,vi,zh-CN]
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import YAML from "yaml";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const outArg = args.find((arg) => arg.startsWith("--out="));
if (!outArg) {
  console.error("usage: node scripts/compile-installer-i18n.mjs --out=<dir>");
  process.exit(2);
}
const outDir = path.resolve(outArg.slice("--out=".length));
const locales = (args.find((arg) => arg.startsWith("--locales="))?.split("=")[1] ??
  "en,cs,sk,vi,zh-CN")
  .split(",")
  .map((value) => value.trim())
  .filter(Boolean);

const sourceDir = path.join(root, "src/background/i18n");

function flatten(value, prefix = "", out = {}) {
  if (value === null || value === undefined) {
    out[prefix] = "";
    return out;
  }
  if (typeof value !== "object" || Array.isArray(value)) {
    out[prefix] = value;
    return out;
  }
  for (const [key, child] of Object.entries(value)) {
    flatten(child, prefix ? `${prefix}.${key}` : key, out);
  }
  return out;
}

function readSetup(locale) {
  const file = path.join(sourceDir, `${locale}.yml`);
  if (!fs.existsSync(file)) {
    throw new Error(`canonical locale file is missing: ${path.relative(root, file)}`);
  }
  const document = YAML.parse(fs.readFileSync(file, "utf8")) ?? {};
  if (!document.setup || typeof document.setup !== "object") {
    throw new Error(`${path.relative(root, file)} has no "setup:" section`);
  }
  return flatten(document.setup, "setup");
}

const english = readSetup("en");
const referenceKeys = Object.keys(english).sort();
if (referenceKeys.length === 0) {
  throw new Error("the English setup catalog is empty");
}

fs.mkdirSync(outDir, { recursive: true });

for (const locale of locales) {
  const catalog = locale === "en" ? english : readSetup(locale);
  const missing = referenceKeys.filter((key) => !(key in catalog));
  const extra = Object.keys(catalog).filter((key) => !(key in english));

  if (missing.length > 0) {
    console.warn(`warn: ${locale} is missing ${missing.length} setup key(s); English is used for them`);
  }
  if (extra.length > 0) {
    console.warn(`warn: ${locale} has ${extra.length} setup key(s) not present in English`);
  }

  fs.writeFileSync(
    path.join(outDir, `setup.${locale}.json`),
    JSON.stringify(catalog, null, 2) + "\n",
    "utf8",
  );
}

// A tiny index lets the localizer know which catalogs were compiled.
const index = {
  schema: "nai.setup.i18n.v1",
  source: "src/background/i18n",
  locales,
  keys: referenceKeys.length,
};
fs.writeFileSync(path.join(outDir, "setup.index.json"), JSON.stringify(index, null, 2) + "\n", "utf8");

console.log(
  `installer i18n: ${locales.length} locale(s), ${referenceKeys.length} keys -> ${outDir}`,
);
