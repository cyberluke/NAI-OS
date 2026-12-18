// ===== Predictive Dock — pure matching / identity-parsing logic =====
// Extracted from prediction.svelte.ts so the identity-mirroring rules are
// unit-testable without a webview runtime (deno test, see
// predictionMatch.test.ts). Mirrors the backend parsers in
// src/background/modules/weg_core/identity.rs — keep all sides in sync
// (identity.rs, preview.svelte.ts appKeyOf/vscodeGroupKey, this file).

import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";

/** Stable app-id prefix emitted by the backend (e.g. `nai.app.microsoft-edge`). */
export const PREDICTION_ID_PREFIX = "nai.app.";

/** Default visual strength-band minimums (overridable via settings
 * `predictiveDock.strengthBand*` — see state/settings/mod.rs). */
export const DEFAULT_STRENGTH_BANDS = {
  breath: 0.25,
  halo: 0.5,
  strong: 0.75,
  pulse: 1.0,
} as const;

/**
 * Title segments that carry no project meaning and are skipped by the
 * backend identity parser (`SKIP_SEGMENTS` in weg_core/identity.rs).
 */
const SKIP_TITLE_SEGMENTS = new Set([
  "visual studio code",
  "visual studio code - insiders",
  "microsoft visual studio code",
  "microsoft visual studio code - insiders",
  "insiders",
  "microsoft edge",
  "microsoft edge beta",
  "microsoft edge dev",
  "microsoft edge canary",
  "microsoft edge for business",
  "windows terminal",
  "terminal",
  "nushell",
  "command prompt",
  "powershell",
  "pwsh",
]);

/**
 * VS Code channel key ("code" | "vscode-insiders" | null). Mirrors
 * `vscodeGroupKey` in preview.svelte.ts and `vscode_group_key` in
 * identity.rs: VS Code can report different (or missing) AUMIDs for the same
 * channel, so the executable path decides.
 */
export function vscodeChannelOf(
  umid: string | null | undefined,
  path: string | null | undefined,
): string | null {
  const normalizedPath = path?.trim().replace(/^"|"$/g, "").toLowerCase() ?? "";
  const executable = normalizedPath.split(/[\\/]/).pop();
  const appId = umid?.toLowerCase() ?? "";
  if (
    executable !== "code.exe" &&
    executable !== "code - insiders.exe" &&
    !appId.startsWith("microsoft.visualstudiocode")
  ) {
    return null;
  }
  return executable === "code - insiders.exe" ||
      appId.includes("insiders") ||
      normalizedPath.includes("insiders")
    ? "vscode-insiders"
    : "code";
}

/**
 * Canonical application key of a WINDOW, mirroring `application_key` in
 * identity.rs (and `appKeyOf` in preview.svelte.ts). Channel families
 * (Edge / VS Code / Terminal) map to their normalized channel key; every
 * other app falls back to umid → exe stem → app name.
 */
export function windowAppKeyOf(w: UserAppWindow): string {
  // Provider-owned identity (installed PWA) wins over the browser that hosts
  // the process; the backend publishes the same key in `app_key`.
  if (w.appKey) return w.appKey.toLowerCase();
  const umid = w.umid?.toLowerCase().replace(/ /g, ".") ?? "";
  const stem = (w.process?.path?.toLowerCase().split(/[\\/]/).pop() ?? "").replace(/\.exe$/, "");
  const path = w.process?.path?.toLowerCase() ?? "";
  const app = w.appName?.toLowerCase() ?? "";

  if (stem.startsWith("msedge") || stem === "edge" || umid.startsWith("microsoft.edge")) {
    if (stem.endsWith("_beta") || umid.endsWith(".beta") || path.includes("edge beta")) return "edge-beta";
    if (stem.endsWith("_dev") || umid.endsWith(".dev") || path.includes("edge dev")) return "edge-dev";
    if (stem.endsWith("_canary") || umid.endsWith(".canary") || path.includes("edge canary")) return "edge-canary";
    return "edge-stable";
  }
  const codeGroup = vscodeChannelOf(w.umid, w.process?.path);
  if (codeGroup) return codeGroup;
  if (stem === "wt" || umid.startsWith("microsoft.windowsterminal")) {
    return umid.endsWith(".canary") || path.includes("canary") ? "wt-canary" : "wt";
  }
  return umid || stem || app;
}

/**
 * Canonical application key of a dock ITEM (channel families only; generic
 * apps return null and are matched by the raw umid/path/display-name rules).
 * Same normalization as `windowAppKeyOf` but for `AppOrFileWegItem` fields.
 */
export function itemAppKeyOf(item: AppOrFileWegItem): string | null {
  if (item.appKey) return item.appKey.toLowerCase();
  const umid = item.umid?.toLowerCase().replace(/ /g, ".") ?? "";
  const rawPaths = [item.path, item.relaunch?.command].filter(
    (p): p is string => !!p && p.trim().length > 0,
  );
  for (const raw of rawPaths) {
    const path = raw.trim().replace(/^"|"$/g, "").toLowerCase();
    const stem = (path.split(/[\\/]/).pop() ?? "").replace(/\.exe$/, "");
    if (stem === "code" || stem === "code - insiders" || umid.startsWith("microsoft.visualstudiocode")) {
      return stem === "code - insiders" || umid.includes("insiders") || path.includes("insiders")
        ? "vscode-insiders"
        : "code";
    }
    if (stem.startsWith("msedge") || stem === "edge" || umid.startsWith("microsoft.edge")) {
      if (stem.endsWith("_beta") || umid.endsWith(".beta") || path.includes("edge beta")) return "edge-beta";
      if (stem.endsWith("_dev") || umid.endsWith(".dev") || path.includes("edge dev")) return "edge-dev";
      if (stem.endsWith("_canary") || umid.endsWith(".canary") || path.includes("edge canary")) return "edge-canary";
      return "edge-stable";
    }
    if (stem === "wt" || umid.startsWith("microsoft.windowsterminal")) {
      return umid.endsWith(".canary") || path.includes("canary") ? "wt-canary" : "wt";
    }
  }
  return null;
}

/**
 * Editor-file-ish segment detector used to keep a VS Code window's identity
 * anchored to its workspace when the user's `window.title` template puts
 * `${activeEditorShort}` BEFORE `${rootName}`. Mirrors
 * `looks_like_editor_file` in weg_core/identity.rs.
 */
function looksLikeEditorFile(seg: string): boolean {
  if (!seg || seg.includes("\\") || seg.includes("/")) return false;
  const dot = seg.lastIndexOf(".");
  if (dot <= 0 || dot === seg.length - 1) return false;
  const ext = seg.slice(dot + 1);
  if (ext.length > 10) return false;
  return /^[a-zA-Z0-9]+$/.test(ext);
}

/**
 * Mirrors `logical_local_id` in src/background/modules/weg_core/identity.rs:
 * the first meaningful title segment (split on " - "), skipping app names,
 * numeric column markers and path-like segments. The backend emits this as the
 * `:<project>` suffix of window-level prediction ids, so matching on the
 * PARSED id (not a raw substring anywhere in the title) keeps both sides
 * identical.
 *
 * For VS Code (`isVsCode`), a leading editor-file segment (a
 * `${activeEditorShort}`-first template, e.g. `settings.json - BrowserOS - …`)
 * is skipped so the identity lands on the stable workspace name — otherwise a
 * file switch would fragment the window into a new prediction target.
 *
 * Keep in sync with the backend: the em-dash separator (" — ", used by custom
 * `window.title` formats like "{rootName} — {activeEditorShort}") is
 * normalized to the ASCII separator BEFORE splitting, so the identity stays
 * anchored to the STABLE segment (project / root name) instead of the active
 * editor — otherwise every file switch would fragment the window into a new
 * prediction target.
 */
export function logicalLocalId(title: string, isVsCode = false): string {
  const t = title.trim();
  const segments = t
    .replaceAll(" — ", " - ")
    .split(" - ")
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
  let skippedFile: string | null = null;
  for (const seg of segments) {
    const lower = seg.toLowerCase();
    if (SKIP_TITLE_SEGMENTS.has(lower)) continue;
    // skip bare drive/column markers ("C:", "1:") and real paths (contain a
    // separator). A colon WITHOUT a separator is NOT a path — e.g.
    // "nai-os [SSH: <private-ip>]" — and must stay a valid identity.
    const isPath = (seg.length === 2 && seg.endsWith(":")) || seg.includes("\\") || seg.includes("/");
    if (/^\d+$/.test(seg) || isPath) continue;
    // VS Code only: the leading segment may be the active editor filename, not
    // the workspace. Skip it once so the identity lands on the root name; the
    // skipped file becomes the identity only if no other usable segment exists.
    if (isVsCode && skippedFile === null && looksLikeEditorFile(seg)) {
      skippedFile = seg;
      continue;
    }
    return seg;
  }
  if (skippedFile !== null) return skippedFile;
  // CONCATENATED VS Code format (`window.titleSeparator = ""`): no separators
  // at all, e.g. `●Seelen-UID:\work\Seelen-UI\file.mdProfile`. The root
  // name is the leading text up to the first PATH marker (drive "D:\" / UNC
  // "\\" / bare slash) after stripping VS Code's ${dirty} marker. Mirrors
  // `project_from_concatenated` in weg_core/identity.rs.
  const stripped = t.replace(/^[●\s]+/, "");
  if (stripped.length > 0) {
    const cut = findTitlePathMarker(stripped);
    if (cut !== null) {
      const prefix = stripped.slice(0, cut).trim();
      if (prefix.length > 0 && !SKIP_TITLE_SEGMENTS.has(prefix.toLowerCase())) {
        return prefix;
      }
    }
  }
  return t;
}

/** Index of the first path marker in a separator-less VS Code title
 *  (the cut position: BEFORE a drive letter, AT a slash/UNC), or null. */
function findTitlePathMarker(s: string): number | null {
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === ":") {
      const next = s[i + 1];
      if (i >= 1 && (next === "\\" || next === "/")) return i - 1;
    } else if (c === "\\" || c === "/") {
      return i;
    }
  }
  return null;
}

/** Strip the `nai.app.` prefix (accepts a raw id without it too). */
export function stripPredictionPrefix(targetAppId: string): string {
  return targetAppId.startsWith(PREDICTION_ID_PREFIX) ? targetAppId.slice(PREDICTION_ID_PREFIX.length) : targetAppId;
}

/**
 * True when a prediction target refers to the same application as a dock
 * item. The backend emits stable ids like `nai.app.<key>`; `<key>` is the
 * normalized weg_core application key. Matching order:
 *
 * 1. channel-key families (VS Code / Edge / Terminal) via `itemAppKeyOf` —
 *    the backend normalizes them to `vscode-insiders` / `edge-stable` / `wt`,
 *    which never equal the item's raw umid/path/display name;
 * 2. the AUMID (space-normalized, case-insensitive);
 * 3. executable path containment / exe-stem;
 * 4. display name kebab-cased ("Microsoft Edge" → `microsoft-edge`).
 *
 * Window-level targets (settings `predictiveDock.windowLevel`) carry a
 * `:<project>` suffix, e.g. `nai.app.vscode-insiders:my-project`. Those map to
 * the SAME dock item as the bare app — the halo lights the app icon regardless
 * of which project window is predicted — so matching strips the suffix and
 * matches on the app prefix.
 */
export function predictionTargetsItem(
  targetAppId: string | null | undefined,
  item: AppOrFileWegItem,
  windows: UserAppWindow[],
): boolean {
  if (!targetAppId) return false;
  const key = stripPredictionPrefix(targetAppId);
  // Window-level suffix: everything after the first ':' is the project/title
  // local id; the dock item is keyed by app identity only, so strip it.
  const [appKey] = key.split(":");
  const keyLower = (appKey ?? key).toLowerCase();
  if (!keyLower) return false;

  // Channel-key families first (backend emits normalized channel keys).
  const itemKey = itemAppKeyOf(item);
  if (itemKey && itemKey === keyLower) return true;

  // Primary identity: the AUMID weg_core uses to bind windows to items.
  const identities = new Set<string>();
  for (const umid of [item.umid, ...windows.map((w) => w.umid)]) {
    if (umid) identities.add(umid.toLowerCase());
  }
  if (identities.has(keyLower)) return true;

  // Executable identity fallback: exe-stem match only. (Full-path containment
  // is intentionally NOT used: short keys like `code` or `git` would match
  // inside longer names like "Code - Insiders.exe" / "Program Files\Git" and
  // light the wrong icon.)
  const paths = [
    item.path,
    item.relaunch?.command,
    ...windows.map((w) => w.process.path ?? ""),
  ].filter((p): p is string => !!p);
  for (const p of paths) {
    const stem = p
      .toLowerCase()
      .split(/[\\/]/)
      .pop()
      ?.replace(/\.exe$/, "");
    if (stem && stem === keyLower) return true;
  }

  // Display-name fallback: "Microsoft Edge" → "microsoft-edge" matches the
  // spec's example ids (`nai.app.microsoft-edge`).
  const displayKey = item.displayName
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
  return displayKey === keyLower;
}

/**
 * Resolve a WINDOW-LEVEL predicted target id to the concrete window.
 *
 * The backend emits window-level ids like `nai.app.vscode-insiders:<project>`
 * when `predictiveDock.windowLevel` is on; `<project>` is the PARSED stable
 * window identity (`logical_local_id`, e.g. the project name for VS Code).
 * We reverse-map it to the matching `UserAppWindow` in the item's own window
 * set so we can (a) show the specific window in the dock and (b) focus it on
 * click.
 *
 * Matching mirrors the backend parser: a window whose PARSED local id equals
 * the target suffix wins (identity match), with raw-title equality and
 * containment as fallbacks for unparsable titles. Every candidate must also
 * carry the SAME application key as the target's app prefix (defense in
 * depth on top of the caller's item scoping — a project token can never match
 * a window of a different app). When several windows share the same project
 * identity, the most-recently foregrounded instance wins.
 *
 * Returns null when the prediction is an app-level id, has no window suffix,
 * or no window matches.
 */
export function predictedWindowForTarget(
  targetAppId: string | null | undefined,
  itemGroupWindows: UserAppWindow[],
): UserAppWindow | null {
  if (!targetAppId) return null;
  const key = stripPredictionPrefix(targetAppId);
  const sep = key.indexOf(":");
  if (sep < 0) return null; // app-level target, no window suffix

  const targetAppKey = key.slice(0, sep).toLowerCase();
  let project: string;
  try {
    project = decodeURIComponent(key.slice(sep + 1)).toLowerCase();
  } catch {
    project = key.slice(sep + 1).toLowerCase();
  }
  if (!project || !targetAppKey) return null;

  const sameApp = (w: UserAppWindow) => windowAppKeyOf(w) === targetAppKey;

  // VS Code runs the workspace-anchored parser on both sides. The backend
  // already resolves the project from an `${activeEditorShort}`-first title;
  // matching must apply the same rule (logicalLocalId's isVsCode refinement).
  const matchingIsVsCode = targetAppKey === "code" || targetAppKey === "vscode-insiders";
  // Primary: the backend-resolved logical id equals the target id. That id is
  // computed with the user's real VS Code `window.title` template, so custom
  // installs cannot drift; the local parser is the fallback for older data.
  let matches = itemGroupWindows.filter(
    (w) =>
      sameApp(w) &&
      ((w.logicalId && w.logicalId.toLowerCase() === project) ||
        logicalLocalId(w.title, matchingIsVsCode).toLowerCase() === project),
  );
  // Fallbacks: raw title equality, then containment (titles that cannot be
  // parsed, e.g. single-segment titles).
  if (matches.length === 0) {
    matches = itemGroupWindows.filter((w) => sameApp(w) && w.title.trim().toLowerCase() === project);
  }
  if (matches.length === 0) {
    matches = itemGroupWindows.filter(
      (w) => sameApp(w) && !w.isIconic && w.title.toLowerCase().includes(project),
    );
  }
  if (matches.length === 0) return null;

  // The identity cannot distinguish two windows of the SAME project: prefer
  // the most-recently foregrounded instance so the chip points at the window
  // the user actually last used.
  matches.sort((a, b) => b.lastForegroundAt - a.lastForegroundAt);
  return matches[0]!;
}

/**
 * Pure item-to-window ownership check mirroring `getWindowsForItem` in
 * `windows.svelte.ts` without requiring runtime `naiRegistry` / `Widget`.
 * Used by cross-monitor prediction helpers so they remain unit-testable in Deno.
 */
export function windowBelongsToItem(w: UserAppWindow, item: AppOrFileWegItem): boolean {
  const itemAppKey = item.appKey?.toLowerCase() ?? "";
  const winAppKey = w.appKey?.toLowerCase() ?? "";
  if (winAppKey) {
    if (itemAppKey === winAppKey) return true;
    return !!w.umid && !!item.umid && w.umid.toLowerCase() === item.umid.toLowerCase();
  }
  if (itemAppKey) return false;

  const itemChannel = itemAppKeyOf(item);
  const winCodeGroup = vscodeChannelOf(w.umid, w.process?.path);
  if (itemChannel || winCodeGroup) {
    return itemChannel === (winCodeGroup ?? windowAppKeyOf(w));
  }

  const winPath = w.process?.path?.trim().replace(/^"|"$/g, "").toLowerCase() ?? "";
  const itemPath = item.path?.trim().replace(/^"|"$/g, "").toLowerCase() ?? "";
  const itemCmd = item.relaunch?.command?.trim().replace(/^"|"$/g, "").toLowerCase() ?? "";
  if (winPath !== "" && (itemCmd === winPath || itemPath === winPath)) {
    return true;
  }

  if (w.umid && item.umid) {
    return item.umid.toLowerCase() === w.umid.toLowerCase();
  }

  return false;
}

/**
 * Returns live windows belonging to `item` that are currently hosted on a
 * different monitor than `currentMonitorId`, sorted with non-PiP windows first
 * and most-recently foregrounded first.
 */
export function offMonitorWindowsForItem(
  item: AppOrFileWegItem,
  allWindows: UserAppWindow[],
  currentMonitorId: string | null | undefined,
): UserAppWindow[] {
  if (!currentMonitorId || allWindows.length === 0) return [];
  const seen = new Set<number>();
  const matches: UserAppWindow[] = [];
  for (const w of allWindows) {
    if (seen.has(w.hwnd)) continue;
    seen.add(w.hwnd);
    if (w.monitor === currentMonitorId) continue;
    if (!windowBelongsToItem(w, item)) continue;
    matches.push(w);
  }
  matches.sort((a, b) => {
    if (a.isPip !== b.isPip) return a.isPip ? 1 : -1;
    return b.lastForegroundAt - a.lastForegroundAt;
  });
  return matches;
}

/**
 * Determines whether the predicted target for `item` currently lives on a
 * different monitor than `currentMonitorId` (while neither the specific
 * predicted window nor—for app-level targets—any window of `item` sits on
 * `currentMonitorId`).
 *
 * Returns the off-monitor `UserAppWindow` to pull onto `currentMonitorId`, or
 * `null` when the target is already on `currentMonitorId` or has no live
 * off-monitor window.
 */
export function predictedCrossMonitorWindow(
  targetAppId: string | null | undefined,
  item: AppOrFileWegItem,
  allWindows: UserAppWindow[],
  currentMonitorId: string | null | undefined,
): UserAppWindow | null {
  if (!targetAppId || !currentMonitorId || allWindows.length === 0) return null;

  const seen = new Set<number>();
  const itemWindows: UserAppWindow[] = [];
  for (const w of allWindows) {
    if (seen.has(w.hwnd)) continue;
    seen.add(w.hwnd);
    if (windowBelongsToItem(w, item)) {
      itemWindows.push(w);
    }
  }
  if (itemWindows.length === 0) return null;
  if (!predictionTargetsItem(targetAppId, item, itemWindows)) return null;

  const specific = predictedWindowForTarget(targetAppId, itemWindows);
  if (specific) {
    return specific.monitor !== currentMonitorId ? specific : null;
  }

  if (itemWindows.some((w) => w.monitor === currentMonitorId)) {
    return null;
  }

  const offMonitor = offMonitorWindowsForItem(item, itemWindows, currentMonitorId);
  return offMonitor[0] ?? null;
}
