/**
 * Guard against raw translation keys leaking into the Settings UI.
 *
 * Scans every literal `t("some.key")` in the Settings React app and asserts
 * that the key exists in `i18n/translations/en.yml`. i18next falls back to the
 * raw key when a key is missing, which is exactly how
 * `weg.predictiveDock.shadowOnly` ended up rendered in the UI instead of a
 * label.
 *
 * Dynamic keys (`t(`prefix.${value}`)`) cannot be validated statically; keep
 * their prefixes aligned with en.yml by hand.
 *
 * Usage:
 *   node scripts/translate/check-settings-keys.mjs
 */
import { readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import yaml from "js-yaml";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "../../src/ui/react/settings");
const enPath = join(root, "i18n/translations/en.yml");

function leaves(obj, prefix = "") {
  const out = [];
  for (const [key, value] of Object.entries(obj ?? {})) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (value && typeof value === "object") {
      out.push(...leaves(value, path));
    } else {
      out.push(path);
    }
  }
  return out;
}

function sourceFiles(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      out.push(...sourceFiles(path));
    } else if (/\.tsx?$/.test(path)) {
      out.push(path);
    }
  }
  return out;
}

const known = new Set(leaves(yaml.load(readFileSync(enPath, "utf8"))));
const files = sourceFiles(root);
const missing = new Map();

for (const file of files) {
  const text = readFileSync(file, "utf8");
  for (const match of text.matchAll(/\bt\(\s*"([a-zA-Z0-9_.@-]+)"/g)) {
    const key = match[1];
    if (!known.has(key)) {
      if (!missing.has(key)) missing.set(key, new Set());
      missing.get(key).add(relative(root, file));
    }
  }
}

if (missing.size === 0) {
  console.log(`OK: every literal t() key resolves in en.yml (${files.length} files)`);
} else {
  for (const [key, where] of missing) {
    console.log(`MISSING ${key}  <- ${[...where].join(", ")}`);
  }
  process.exit(1);
}
