// Copyright (c) NAI OS
// Licensed under the MIT License.
//
// Generates pack metadata for the bundled icon packs.
//
// The Candy pack metadata is generated (not hand-maintained) from:
//   1. a curated Windows mapping  (scripts/iconpack-data/candy-mapping.json)
//   2. the installed-app scan     (scripts/iconpack-data/*.json|*.txt)
//   3. top-app lists              (scripts/iconpack-data/choco-top100.json, top-apps.json)
//   4. the imported asset index + alias manifest (aliases.json)
//
// Output: src/static/iconpacks/<pack>/metadata.json (plain JSON; the loader
// already supports metadata.json natively). The hand-written metadata.yml of
// the generated packs is removed once metadata.json is written.
//
// Usage: deno run -A scripts/gen-iconpacks.ts

// yaml is a build-time-only dep via the npm specifier (deliberate: keeps
// Deno script self-contained, matching the repo's other standalone generators).
// deno-lint-ignore no-import-prefix
import yaml from "npm:yaml@^2.6.1";

const repoRoot = new URL("../", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const packsRoot = `${repoRoot}src/static/iconpacks`;
const dataRoot = `${repoRoot}scripts/iconpack-data`;

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

function readJson<T>(path: string): T {
  return JSON.parse(Deno.readTextFileSync(path));
}

function readText(path: string): string {
  return Deno.readTextFileSync(path);
}

function writeJson(path: string, value: unknown) {
  Deno.writeTextFileSync(path, JSON.stringify(value, null, 2) + "\n");
}

/** existsSync was only added in newer Deno; keep the script compatible with older runtimes. */
function exists(path: string): boolean {
  try {
    Deno.statSync(path);
    return true;
  } catch {
    return false;
  }
}

/** Normalized lookup key: lowercase, no .exe, no separators. */
function canonicalKey(name: string): string {
  return String(name)
    .toLowerCase()
    .replace(/\.exe$/i, "")
    .replace(/[-_.\s]+/g, "");
}

// ---------------------------------------------------------------------------
// 1. asset index + aliases
// ---------------------------------------------------------------------------

interface AssetIndex {
  byName: Map<string, string>; // canonical basename -> relative asset path
  byAlias: Map<string, string>; // canonical alias -> relative asset path
}

function indexAssets(packDir: string): AssetIndex {
  const byName = new Map<string, string>();
  const byAlias = new Map<string, string>();

  for (const entry of Deno.readDirSync(packDir)) {
    if (!entry.isDirectory) continue;
    const dir = `${packDir}/${entry.name}`;
    for (const file of Deno.readDirSync(dir)) {
      if (!file.isFile || !file.name.endsWith(".svg")) continue;
      const key = canonicalKey(file.name.replace(/\.svg$/i, ""));
      if (!byName.has(key)) byName.set(key, `${entry.name}/${file.name}`);
    }
  }

  const aliasesPath = `${packDir}/aliases.json`;
  if (exists(aliasesPath)) {
    const aliases: { alias: string; asset: string }[] = readJson(aliasesPath);
    for (const a of aliases) {
      const key = canonicalKey(a.alias);
      if (!byAlias.has(key)) byAlias.set(key, a.asset);
    }
  }
  return { byName, byAlias };
}

// ---------------------------------------------------------------------------
// 2. curated mapping (extracted from the legacy hand-written metadata.yml)
// ---------------------------------------------------------------------------

interface CuratedMapping {
  extensions: Record<string, string>; // ext -> asset
  exe: Record<string, string>; // "firefox.exe" -> asset
  umid: Record<string, string>; // aumid -> asset
  custom: { key: string; base: string }[]; // dock keys etc.
  names: Record<string, string>; // canonical display name -> asset (overrides)
}

function parseLegacyYamlEntries(packDir: string): CuratedMapping | null {
  const legacy = `${packDir}/metadata.yml`;
  if (!exists(legacy)) return null;

  const doc = yaml.parse(readText(legacy)) as {
    missing?: { base?: string };
    entries: {
      type: string;
      extension?: string;
      path?: string;
      umid?: string;
      key?: string;
      icon?: { base?: string };
    }[];
  };

  const mapping: CuratedMapping = {
    extensions: {},
    exe: {},
    umid: {},
    custom: [],
    names: {},
  };
  for (const e of doc.entries ?? []) {
    const base = e.icon?.base;
    if (!base) continue;
    if (e.type === "shared" && e.extension) mapping.extensions[e.extension.toLowerCase()] = base;
    else if (e.type === "unique" && e.path) mapping.exe[e.path.toLowerCase()] = base;
    else if (e.type === "unique" && e.umid) mapping.umid[e.umid] = base;
    else if (e.type === "custom" && e.key) mapping.custom.push({ key: e.key, base });
  }
  return mapping;
}

function loadMapping(packDir: string): CuratedMapping {
  const cachePath = `${dataRoot}/candy-mapping.json`;
  const legacy = parseLegacyYamlEntries(packDir);
  let mapping: CuratedMapping;
  if (legacy) {
    writeJson(cachePath, legacy);
    console.log(
      `extracted curated mapping from metadata.yml (${Object.keys(legacy.exe).length} exe, ${
        Object.keys(legacy.umid).length
      } umid, ${Object.keys(legacy.extensions).length} extensions)`,
    );
    mapping = legacy;
  } else {
    mapping = readJson(cachePath);
  }
  // curated display-name overrides live in a separate file for reviewability
  try {
    mapping.names = readJson(`${dataRoot}/candy-names.json`);
  } catch {
    mapping.names = {};
  }
  return mapping;
}

// ---------------------------------------------------------------------------
// 3. app identities from scans + top lists
// ---------------------------------------------------------------------------

interface AppIdentity {
  name: string;
  exe?: string;
  umid?: string;
  source: string;
}

function loadIdentities(): AppIdentity[] {
  const ids: AppIdentity[] = [];
  const seen = new Set<string>();

  function add(id: AppIdentity) {
    const key = canonicalKey(id.name) + "|" + (id.exe ?? "") + "|" + (id.umid ?? "");
    if (seen.has(key)) return;
    seen.add(key);
    ids.push(id);
  }

  // winget installed (Name  Id  Version  Source) — machine-captured input,
  // optional: a fresh clone has no local inventory and still generates packs.
  try {
    if (Deno.statSync(`${dataRoot}/winget-installed.txt`).isFile) {
      for (const line of readText(`${dataRoot}/winget-installed.txt`).split(/\r?\n/).slice(2)) {
        const cols = line.split(/\s{2,}/);
        const first = cols[0]?.trim() ?? "";
        if (cols.length >= 2 && first && first !== "Name") {
          add({ name: first, source: "winget" });
        }
      }
    }
  } catch { /* optional */ }

  // MSIX packages
  try {
    const appx: { Name: string; PackageFamilyName: string }[] = readJson(`${dataRoot}/appx-installed.json`);
    for (const p of appx) add({ name: p.Name, umid: `${p.PackageFamilyName}!App`, source: "appx" });
  } catch { /* optional */ }

  // Start menu apps (AUMIDs)
  try {
    const startApps: { Name: string; AppID: string }[] = readJson(`${dataRoot}/start-apps.json`);
    for (const s of startApps) add({ name: s.Name, umid: s.AppID, source: "startapps" });
  } catch { /* optional */ }

  // Start menu shortcuts (real exe names)
  try {
    const lnks: { Name: string; Target: string }[] = readJson(`${dataRoot}/startmenu-lnks.json`);
    for (const l of lnks) {
      if (!l.Target) continue;
      const base = (l.Target.split(/[\\/]/).pop() ?? "").toLowerCase();
      if (!base.endsWith(".exe")) continue;
      add({ name: l.Name, exe: base, source: "lnk" });
    }
  } catch { /* optional */ }

  // choco top 100
  try {
    const choco: { Id: string }[] = readJson(`${dataRoot}/choco-top100.json`);
    for (const c of choco) add({ name: c.Id, source: "choco" });
  } catch { /* optional */ }

  // curated top apps
  try {
    const top: string[] = readJson(`${dataRoot}/top-apps.json`);
    for (const t of top) add({ name: t, source: "top-apps" });
  } catch { /* optional */ }

  return ids;
}

// ---------------------------------------------------------------------------
// 4. resolution
// ---------------------------------------------------------------------------

/** Candidate keys for a display name, most specific first. */
function nameKeys(name: string): string[] {
  const cleaned = name
    .replace(/\s*\([^)]*\)/g, "") // "(x64)", "(64-bit)" ...
    .replace(/\s+v?\d+(?:\.\d+)*.*$/i, "") // trailing " 26.02", " v2.0.1" ...
    .trim();
  const keys = [canonicalKey(name), canonicalKey(cleaned)];
  if (canonicalKey(cleaned) !== canonicalKey(name)) keys.push(canonicalKey(cleaned));
  // leading token(s): "7-Zip File Manager" -> "7zip"
  const tokens = cleaned.split(/\s+/).filter(Boolean);
  if (tokens.length > 1) {
    keys.push(canonicalKey(tokens.slice(0, 2).join(" ")));
    keys.push(canonicalKey(tokens[0] ?? ""));
  }
  return [...new Set(keys)];
}

/** Skip noise identities (GUIDs, pure-version names, helper entries). */
function isNoiseIdentity(identity: AppIdentity): boolean {
  const name = identity.name.trim();
  if (!name) return true;
  if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(name)) return true;
  if (/^(KB\d+|chocolatey.*extension|vcredist\d*|dotnetfx|flashplayer.*|Silverlight)$/i.test(name)) return true;
  if (/^(.*\s)?(help|readme|uninstall|unins\d+)$/i.test(name)) return true;
  if (/^[\d\s.,()x×+-]+$/i.test(name)) return true;
  return false;
}

function resolveIcon(
  identity: AppIdentity,
  mapping: CuratedMapping,
  assets: AssetIndex,
): string | null {
  // 1. curated exe mapping (exact, highest priority)
  if (identity.exe) {
    const icon = mapping.exe[identity.exe];
    if (icon) return icon;
  }
  // 2. curated umid mapping
  if (identity.umid) {
    const icon = mapping.umid[identity.umid];
    if (icon) return icon;
  }
  // 3. curated display-name overrides (values are icon names, resolved via assets)
  for (const key of nameKeys(identity.name)) {
    const iconName = mapping.names[key];
    if (!iconName) continue;
    const ikey = canonicalKey(iconName);
    const asset = assets.byName.get(ikey) ?? assets.byAlias.get(ikey);
    if (asset) return asset;
  }
  // 4. exact asset name / alias manifest (freedesktop names)
  for (const key of nameKeys(identity.name)) {
    if (assets.byName.has(key)) return assets.byName.get(key)!;
    if (assets.byAlias.has(key)) return assets.byAlias.get(key)!;
  }
  // 5. exe basename against assets
  if (identity.exe) {
    const exeKey = canonicalKey(identity.exe);
    if (assets.byName.has(exeKey)) return assets.byName.get(exeKey)!;
    if (assets.byAlias.has(exeKey)) return assets.byAlias.get(exeKey)!;
  }
  return null;
}

// ---------------------------------------------------------------------------
// 5. emit pack metadata
// ---------------------------------------------------------------------------

interface Icon {
  base: string;
}

function emitCandyPack() {
  const packDir = `${packsRoot}/candy-icons`;
  const mapping = loadMapping(packDir);
  const assets = indexAssets(packDir);
  const identities = loadIdentities();

  // resolve all identities
  const resolved = new Map<string, string>(); // canonical name -> asset
  const unresolved: string[] = [];
  for (const id of identities) {
    if (isNoiseIdentity(id)) continue;
    const asset = resolveIcon(id, mapping, assets);
    if (asset) resolved.set(canonicalKey(id.name), asset);
    else unresolved.push(`${id.name} [${id.source}]`);
  }

  // entries: shared (extensions)
  const entries: unknown[] = [];
  for (const [ext, base] of Object.entries(mapping.extensions).sort()) {
    entries.push({ type: "shared", extension: ext, icon: { base } });
  }

  // entries: unique (curated exe + umid)
  const seenExe = new Set<string>();
  for (const [exe, base] of Object.entries(mapping.exe)) {
    entries.push({ type: "unique", path: exe, icon: { base } });
    seenExe.add(exe);
  }
  for (const [umid, base] of Object.entries(mapping.umid)) {
    entries.push({ type: "unique", umid, icon: { base } });
  }

  // entries: unique (auto-resolved real exe names from the start menu scan)
  const lnkExes = new Set(
    identities.filter((i) => i.source === "lnk" && i.exe).map((i) => i.exe!.toLowerCase()),
  );
  for (const exe of [...lnkExes].sort()) {
    if (seenExe.has(exe)) continue;
    const asset = resolveIcon({ name: exe.replace(/\.exe$/i, ""), exe, source: "lnk" }, mapping, assets);
    if (asset) {
      entries.push({ type: "unique", path: exe, icon: { base: asset } });
      seenExe.add(exe);
    }
  }

  // entries: unique (auto-resolved AUMIDs)
  const seenUmid = new Set(Object.keys(mapping.umid));
  for (const id of identities) {
    if (!id.umid || seenUmid.has(id.umid)) continue;
    const asset = resolveIcon(id, mapping, assets);
    if (asset) {
      entries.push({ type: "unique", umid: id.umid, icon: { base: asset } });
      seenUmid.add(id.umid);
    }
  }

  // entries: custom (dock keys etc.)
  for (const c of mapping.custom) {
    entries.push({ type: "custom", key: c.key, icon: { base: c.base } });
  }

  // validate referenced assets exist
  let dropped = 0;
  const valid = entries.filter((e: any) => {
    const base = e.icon?.base;
    const ok = !!base && exists(`${packDir}/${base}`);
    if (!ok) dropped++;
    return ok;
  });

  const metadata = {
    id: "@seelen/candy-icons",
    metadata: {
      displayName: "Candy",
      description:
        "Candy icon pack for NAI OS, based on the community Candy icon theme. Provides app, file-type and system icons.",
      tags: ["icons", "apps"],
      premium: false,
    },
    missing: { base: "system/missing.png" },
    entries: valid,
    remoteEntries: [],
    downloaded: false,
  };

  writeJson(`${packDir}/metadata.json`, metadata);
  if (exists(`${packDir}/metadata.yml`)) Deno.removeSync(`${packDir}/metadata.yml`);
  console.log(
    `candy-icons: ${valid.length} entries (${
      Object.keys(mapping.extensions).length
    } shared, ${seenExe.size} exe, ${seenUmid.size} umid, ${mapping.custom.length} custom), ${dropped} dropped (missing asset)`,
  );
  console.log(`candy-icons: ${resolved.size} apps resolved, ${unresolved.length} unresolved`);

  // report unresolved (trimmed to the interesting ones)
  const report = unresolved
    .filter((u) => !/^(KB\d+|chocolatey|vcredist|dotnetfx|flashplayer|Silverlight)/i.test(u))
    .sort();
  writeJson(`${dataRoot}/unresolved-apps.json`, report);
  if (report.length) console.log(`candy-icons: sample unresolved: ${report.slice(0, 30).join(", ")}`);
}

// ---------------------------------------------------------------------------
// sweet-rainbow pack (folders + color variants)
// ---------------------------------------------------------------------------

function emitSweetRainbowPack() {
  const packDir = `${packsRoot}/sweet-rainbow`;
  const f = (name: string) => `folders/${name}`;

  const custom: { key: string; base: string }[] = [
    { key: "@seelen/weg::folder", base: f("folder.svg") },
    { key: "@seelen/weg::folder-home", base: f("user-home.svg") },
    { key: "@seelen/weg::folder-desktop", base: f("user-desktop.svg") },
    { key: "@seelen/weg::folder-downloads", base: f("folder-download.svg") },
    { key: "@seelen/weg::folder-documents", base: f("folder-documents.svg") },
    { key: "@seelen/weg::folder-music", base: f("folder-music.svg") },
    { key: "@seelen/weg::folder-pictures", base: f("folder-pictures.svg") },
    { key: "@seelen/weg::folder-videos", base: f("folder-videos.svg") },
    { key: "@seelen/weg::folder-templates", base: f("folder-templates.svg") },
    { key: "@seelen/weg::folder-publicshare", base: f("folder-publicshare.svg") },
    // semantic folders (consumed by the exported theme / Files by folder name)
    { key: "@seelen/weg::folder-github", base: f("folder-github.svg") },
    { key: "@seelen/weg::folder-development", base: f("folder-development.svg") },
    { key: "@seelen/weg::folder-cloud", base: f("folder-cloud.svg") },
    { key: "@seelen/weg::folder-network", base: f("folder-network.svg") },
    { key: "@seelen/weg::folder-mail", base: f("folder-mail.svg") },
    { key: "@seelen/weg::folder-locked", base: f("folder-locked.svg") },
    { key: "@seelen/weg::folder-favorites", base: f("folder-favorites.svg") },
    { key: "@seelen/weg::folder-gdrive", base: f("folder-gdrive.svg") },
    { key: "@seelen/weg::folder-activities", base: f("folder-activities.svg") },
    { key: "@seelen/weg::folder-add", base: f("folder-add.svg") },
    { key: "@seelen/weg::folder-open", base: f("folder-open.svg") },
    { key: "@seelen/weg::folder-important", base: f("folder-important.svg") },
    { key: "@seelen/weg::folder-print", base: f("folder-print.svg") },
    { key: "@seelen/weg::folder-script", base: f("folder-script.svg") },
    { key: "@seelen/weg::folder-sound", base: f("folder-sound.svg") },
    { key: "@seelen/weg::folder-tar", base: f("folder-tar.svg") },
    { key: "@seelen/weg::folder-temp", base: f("folder-temp.svg") },
    { key: "@seelen/weg::folder-text", base: f("folder-text.svg") },
    // trash
    { key: "bin::empty", base: f("user-trash.svg") },
    { key: "bin::full", base: f("user-trash-full.svg") },
  ];

  // deterministic color variants for generic folders (hash-based selection)
  for (
    const color of ["blue", "cyan", "green", "magenta", "orange", "red", "violet", "yellow", "black", "brown", "grey"]
  ) {
    custom.push({ key: `@seelen/weg::folder-variant-${color}`, base: f(`folder-${color}.svg`) });
  }

  // keep only entries whose assets exist
  const valid = custom.filter((c) => Deno.statSync(`${packDir}/${c.base}`).isFile);

  const metadata = {
    id: "@seelen/sweet-rainbow-folders",
    metadata: {
      displayName: "Sweet Rainbow Folders",
      description:
        "Sweet Rainbow folder icons for NAI OS, ported from the Sweet folders icon theme. Includes semantic folder glyphs and deterministic color variants for generic folders.",
      tags: ["icons", "folders"],
      premium: false,
    },
    missing: { base: f("folder.svg") },
    entries: valid.map((c) => ({ type: "custom", key: c.key, icon: { base: c.base } })),
    remoteEntries: [],
    downloaded: false,
  };

  writeJson(`${packDir}/metadata.json`, metadata);
  if (exists(`${packDir}/metadata.yml`)) Deno.removeSync(`${packDir}/metadata.yml`);
  console.log(`sweet-rainbow: ${valid.length} custom entries (incl. ${11} color variants)`);
}

// ---------------------------------------------------------------------------

emitCandyPack();
emitSweetRainbowPack();
