#!/usr/bin/env node
/**
 * Applies a translation map (English source -> translated string) to every
 * missing key of one locale. Existing translations are never overwritten.
 *
 * Usage:
 *   node scripts/i18n-apply-map.mjs --locale=zh-CN --map=.work/zh-1.json
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseDocument, parse } from "yaml";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const locale = (args.find((a) => a.startsWith("--locale="))?.split("=")[1] ?? "").trim();
const mapArg = args.find((a) => a.startsWith("--map="))?.split("=")[1];
if (!locale || !mapArg) {
  console.error("usage: node scripts/i18n-apply-map.mjs --locale=<locale> --map=<file>");
  process.exit(2);
}
const map = JSON.parse(fs.readFileSync(path.resolve(root, mapArg), "utf8"));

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

let applied = 0;
let untouched = 0;

for (const catalog of catalogs.sort()) {
  const relative = path.relative(root, catalog).replaceAll("\\", "/");
  const english = load(path.join(catalog, "en.yml"));
  if (!english) continue;
  const targetFile = path.join(catalog, `${locale}.yml`);
  const target = load(targetFile);
  const document = parseDocument(fs.existsSync(targetFile) ? fs.readFileSync(targetFile, "utf8") : "");

  let changed = false;
  for (const [key, source] of english) {
    if (!key || typeof source !== "string") continue;
    if (target && target.has(key)) continue;
    if (!Object.prototype.hasOwnProperty.call(map, source)) continue;
    const translated = map[source];
    if (typeof translated !== "string" || translated.trim() === "") continue;
    document.setIn(key.split("."), translated);
    applied++;
    changed = true;
  }

  if (changed) {
    fs.mkdirSync(path.dirname(targetFile), { recursive: true });
    fs.writeFileSync(targetFile, document.toString({ lineWidth: 0 }), "utf8");
  } else {
    untouched++;
  }
}

console.log(`${locale}: applied ${applied} translation(s) from ${mapArg}; ${untouched} catalog(s) untouched`);
