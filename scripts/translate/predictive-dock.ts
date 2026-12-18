/**
 * Scoped i18n completion for Settings → Dock/Taskbar → Predictive Dock.
 *
 * The repo-wide `npm run translate` (scripts/translate/mod.ts) walks every
 * translation bundle of every UI app and fires one request per string; Google
 * rate-limits that burst (HTTP 429, then an IP challenge). This script only
 * completes the `weg.predictiveDock` subtree of the Settings app and sends
 * the missing strings in batches through the `translate_a/t` endpoint, so the
 * whole 71-locale backfill stays under the rate limit.
 *
 * Behaviour:
 * - Only keys missing from a locale (or listed in ALWAYS_RETRANSLATE) are sent
 *   to the translator; existing translations are preserved.
 * - Stale keys that no longer exist in `en.yml` are dropped (WAR MODE: no
 *   legacy keys).
 * - `{{placeholders}}` are masked before translation and restored afterwards.
 * - Only the `predictiveDock` block is spliced into each file; the rest of the
 *   YAML is preserved byte-for-byte (no whole-file reformat churn).
 * - On a full run (no language arguments) `hash.yml` is updated for the
 *   subtree so a later repo-wide `npm run translate` does not churn it again.
 *
 * Usage:
 *   npx tsx scripts/translate/predictive-dock.ts            # all languages
 *   npx tsx scripts/translate/predictive-dock.ts cs de ja   # subset
 */
import { SupportedLanguages } from "@seelen-ui/lib";
import { readFileSync, writeFileSync } from "fs";
import yaml from "js-yaml";

const LOCALES_DIR = "src/ui/react/settings/i18n/translations";
const EN_PATH = `${LOCALES_DIR}/en.yml`;
const HASH_PATH = `${LOCALES_DIR}/hash.yml`;
const BLOCK_KEY = "predictiveDock";
const SOURCE_PATH = ["weg", BLOCK_KEY] as const;
const HASH_PREFIX = "weg.predictiveDock.";
const GTX_ENDPOINT = "https://translate.googleapis.com/translate_a/t";
const MAX_QUERY_CHARS = 6_000;
const CHUNK_GAP_MS = 600;

/** Keys whose English copy changed meaning or contains placeholders; always refresh. */
const ALWAYS_RETRANSLATE = new Set([
  "neural_primary",
  "neural_primary_desc",
  "training_unavailable",
  "offline_metrics",
]);

type Dict = Record<string, unknown>;

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** Defender/AV occasionally holds a just-read file; retry transient open errors. */
async function writeFileWithRetry(path: string, content: string): Promise<void> {
  for (let attempt = 0; attempt < 10; attempt++) {
    try {
      writeFileSync(path, content);
      return;
    } catch (error) {
      const retryable = /UNKNOWN|EBUSY|EPERM|EACCES/i.test(String(error));
      if (attempt === 9 || !retryable) throw error;
      await sleep(400 * (attempt + 1));
    }
  }
}

function readYaml(path: string): Dict {
  return (yaml.load(readFileSync(path, "utf8")) ?? {}) as Dict;
}

function getSubtree(root: Dict, path: readonly string[]): Dict | undefined {
  let current: unknown = root;
  for (const part of path) {
    current = (current as Dict | undefined)?.[part];
  }
  return current && typeof current === "object" && !Array.isArray(current)
    ? (current as Dict)
    : undefined;
}

function hasLeaf(obj: Dict, path: string): boolean {
  let current: unknown = obj;
  for (const part of path.split(".")) {
    current = (current as Dict | undefined)?.[part];
  }
  return typeof current === "string" && current.length > 0;
}

function fnv1a32(str: string): string {
  let hash = 2166136261;
  for (let i = 0; i < str.length; i++) {
    hash ^= str.charCodeAt(i);
    hash = (hash * 16777619) >>> 0;
  }
  return hash.toString(16);
}

/**
 * Replace `{{name}}` placeholders and literal `acc@N` tokens with ASCII
 * markers that survive MT in every script, then restore them verbatim.
 * Google translates the *inside* of `{{...}}` for some languages
 * (e.g. `{{कारण}}`) and transliterates `acc@1` (e.g. `акк@1`), so both are
 * masked instead of passed through.
 */
function maskPlaceholders(text: string): { masked: string; restore: (value: string) => string } {
  const protectedTokens: string[] = [];
  const masked = text.replace(
    /\{\{[^}]+\}\}|acc@\d+|NAI Multi-Hop|Multi-Hop-1|Multi-Hop|LUSI/g,
    (match) => {
      protectedTokens.push(match);
      return `__PH${protectedTokens.length - 1}__`;
    },
  );
  return {
    masked,
    restore: (value) =>
      // Cyrillic MT may transliterate the marker itself (`__ПХ0__`), so accept
      // P/H homoglyphs as well as the ASCII form.
      value.replace(/__\s*[PРΡП]\s*[HНΗХ]\s*(\d+)\s*__/gi, (_match, index) => protectedTokens[Number(index)] ?? ""),
  };
}

function chunkByQueryLength(items: string[]): string[][] {
  const chunks: string[][] = [];
  let current: string[] = [];
  let length = 0;
  for (const item of items) {
    const itemLength = encodeURIComponent(item).length + 3;
    if (current.length > 0 && length + itemLength > MAX_QUERY_CHARS) {
      chunks.push(current);
      current = [];
      length = 0;
    }
    current.push(item);
    length += itemLength;
  }
  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}

async function requestBatch(texts: string[], language: string): Promise<string[]> {
  const params = new URLSearchParams({ client: "gtx", sl: "en", tl: language });
  for (const text of texts) {
    params.append("q", text);
  }

  let lastError: unknown;
  for (let attempt = 0; attempt < 5; attempt++) {
    try {
      const response = await fetch(`${GTX_ENDPOINT}?${params}`, {
        headers: {
          "user-agent":
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36",
          accept: "application/json",
        },
      });
      if (!response.ok) {
        throw new Error(`HTTP ${response.status} ${response.statusText}`);
      }
      const data: unknown = await response.json();
      const output = Array.isArray(data)
        ? data.flatMap((entry) => (Array.isArray(entry) ? entry : [entry]))
        : [data];
      const translated = output.map((entry) => (typeof entry === "string" ? entry : String(entry)));
      if (translated.length !== texts.length) {
        throw new Error(`expected ${texts.length} translations, got ${translated.length}`);
      }
      return translated;
    } catch (error) {
      lastError = error;
      const retryable = /429|too many requests|HTTP 5\d\d|fetch failed|ECONN|ETIMEDOUT/i.test(
        String(error),
      );
      if (attempt === 4 || !retryable) {
        throw error;
      }
      await sleep(1_500 * 2 ** attempt);
    }
  }
  throw lastError;
}

/**
 * Replace (or insert) one YAML block inside `weg:` without re-serializing the
 * rest of the file. A whole-file `yaml.dump` re-wraps every long string and
 * re-quotes scalars, which produces hundreds of unrelated diff lines per
 * language.
 */
function spliceBlock(text: string, key: string, block: Dict): string {
  const dumped = yaml.dump({ [key]: block }).replace(/\n$/, "");
  const blockLines = dumped.split("\n").map((line) => `  ${line}`);
  const lines = text.split(/\r?\n/);

  const start = lines.findIndex((line) => line === `  ${key}:`);
  if (start >= 0) {
    let end = lines.length;
    for (let i = start + 1; i < lines.length; i++) {
      const line = lines[i] ?? "";
      if (line === "") continue;
      if (/^ {0,2}\S/.test(line)) {
        end = i;
        break;
      }
    }
    lines.splice(start, end - start, ...blockLines);
    return lines.join("\n");
  }

  const weg = lines.findIndex((line) => line === "weg:");
  if (weg < 0) {
    throw new Error(`Cannot find 'weg:' section in locale file`);
  }
  let insertAt = lines.length;
  for (let i = weg + 1; i < lines.length; i++) {
    const line = lines[i] ?? "";
    if (line === "") continue;
    if (/^\S/.test(line) || line === "  preview:") {
      insertAt = i;
      break;
    }
  }
  lines.splice(insertAt, 0, ...blockLines);
  return lines.join("\n");
}

async function translateLanguage(language: string, missing: Map<string, string>): Promise<Map<string, string>> {
  const paths = [...missing.keys()];
  const masked = paths.map((path) => maskPlaceholders(missing.get(path) ?? ""));
  const chunks = chunkByQueryLength(masked.map((entry) => entry.masked));
  const results = new Map<string, string>();
  let cursor = 0;
  let request = 0;

  for (const chunk of chunks) {
    request++;
    const translated = await requestBatch(chunk, language);
    for (let index = 0; index < translated.length; index++) {
      const path = paths[cursor + index] as string;
      const value = masked[cursor + index]?.restore(translated[index] ?? "");
      if (!value || !value.trim()) {
        throw new Error(`empty translation for "${path}"`);
      }
      results.set(path, value);
    }
    cursor += translated.length;
    if (request < chunks.length) {
      await sleep(CHUNK_GAP_MS);
    }
  }
  return results;
}

const source = getSubtree(readYaml(EN_PATH), SOURCE_PATH);
if (!source) {
  throw new Error(`Missing translation subtree: ${SOURCE_PATH.join(".")} in ${EN_PATH}`);
}
const sourceEntries = Object.entries(source).filter((entry): entry is [string, string] => typeof entry[1] === "string");
const hashTable = readYaml(HASH_PATH);

const requested = process.argv.slice(2);
const fullRun = requested.length === 0;
const languages = SupportedLanguages.filter((lang) => lang.value !== "en")
  .filter((lang) => fullRun || requested.includes(lang.value))
  .map((lang) => lang.value);

if (languages.length === 0) {
  console.error(`Unknown language(s): ${requested.join(", ")}`);
  process.exit(1);
}

let failures = 0;
let translatedLanguages = 0;

for (const language of languages) {
  const filePath = `${LOCALES_DIR}/${language}.yml`;
  let raw: string;
  let target: Dict;
  try {
    raw = readFileSync(filePath, "utf8");
    target = (yaml.load(raw) ?? {}) as Dict;
  } catch (error) {
    console.error(`  x ${language}: cannot read ${filePath}: ${error}`);
    failures++;
    continue;
  }

  const cached = getSubtree(target, SOURCE_PATH) ?? {};
  const missing = new Map<string, string>();
  for (const [key, value] of sourceEntries) {
    const oldHash = hashTable[`${HASH_PREFIX}${key}`];
    const changed = oldHash !== fnv1a32(value);
    if (ALWAYS_RETRANSLATE.has(key) || !hasLeaf(cached, key) || changed) {
      missing.set(key, value);
    }
  }

  if (missing.size === 0) {
    console.info(`  = ${language}: already complete`);
    continue;
  }

  try {
    const fresh = await translateLanguage(language, missing);
    const block: Dict = {};
    for (const [key] of sourceEntries) {
      const value = fresh.get(key) ?? (cached[key] as string | undefined);
      if (!value) {
        throw new Error(`missing value for "${key}" after translation`);
      }
      block[key] = value;
    }
    await writeFileWithRetry(filePath, spliceBlock(raw, BLOCK_KEY, block));
    translatedLanguages++;
    console.info(`  ok ${language}: ${fresh.size} translated, ${sourceEntries.length} keys total`);
  } catch (error) {
    console.error(`  x ${language}: ${error}`);
    failures++;
  }
}

if (fullRun) {
  for (const [key, value] of sourceEntries) {
    hashTable[`${HASH_PREFIX}${key}`] = fnv1a32(value);
  }
  const sorted = Object.fromEntries(
    Object.entries(hashTable).sort(([a], [b]) => a.localeCompare(b)),
  );
  await writeFileWithRetry(HASH_PATH, yaml.dump(sorted, { lineWidth: 120 }));
  console.info(`  ok hash.yml: ${sourceEntries.length} predictiveDock hashes recorded`);
} else {
  console.info("  · partial run: hash.yml left untouched");
}

if (failures > 0) {
  console.error(`Done with ${failures} failure(s); re-run to retry them.`);
  process.exit(1);
}
console.info(`Done: ${translatedLanguages} language(s) translated, ${sourceEntries.length} keys.`);
