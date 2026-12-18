#!/usr/bin/env node
/**
 * Applies translations that are keyed by the line index of a sources file
 * produced with `i18n-missing.mjs` (see .work/<locale>-sources.txt). This keeps
 * the English key out of the translation payload entirely: only the translated
 * text is authored, and the source is resolved by index.
 *
 * Usage:
 *   node scripts/i18n-apply-indexed.mjs --locale=zh-CN \
 *     --sources=.work/zh-sources.txt --translations=.work/zh-1.json
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseDocument, parse } from "yaml";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const locale = (args.find((a) => a.startsWith("--locale="))?.split("=")[1] ?? "").trim();
const sourcesArg = args.find((a) => a.startsWith("--sources="))?.split("=")[1];
const translationsArg = args.find((a) => a.startsWith("--translations="))?.split("=")[1];
if (!locale || !sourcesArg || !translationsArg) {
  console.error("usage: node scripts/i18n-apply-indexed.mjs --locale=<l> --sources=<file> --translations=<file>");
  process.exit(2);
}

const sources = new Map();
for (const line of fs.readFileSync(path.resolve(root, sourcesArg), "utf8").split(/\r?\n/)) {
  const match = /^(\d+)\t(.*)$/.exec(line);
  if (!match) continue;
  sources.set(match[1], match[2].replaceAll(" ⏎ ", "\n"));
}

const translations = JSON.parse(fs.readFileSync(path.resolve(root, translationsArg), "utf8"));
const map = new Map();
for (const [index, value] of Object.entries(translations)) {
  const source = sources.get(String(index));
  if (!source || typeof value !== "string" || value.trim() === "") continue;
  map.set(source, value);
}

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
for (const catalog of catalogs.sort()) {
  const english = load(path.join(catalog, "en.yml"));
  if (!english) continue;
  const targetFile = path.join(catalog, `${locale}.yml`);
  const target = load(targetFile);
  const document = parseDocument(fs.existsSync(targetFile) ? fs.readFileSync(targetFile, "utf8") : "");
  let changed = false;

  for (const [key, source] of english) {
    if (!key || typeof source !== "string") continue;
    if (target && target.has(key)) continue;
    if (!map.has(source)) continue;
    document.setIn(key.split("."), map.get(source));
    applied++;
    changed = true;
  }

  if (changed) {
    fs.mkdirSync(path.dirname(targetFile), { recursive: true });
    fs.writeFileSync(targetFile, document.toString({ lineWidth: 0 }), "utf8");
  }
}

console.log(`${locale}: applied ${applied} translation(s) from ${translationsArg}`);
