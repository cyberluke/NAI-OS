// ===== First-class PWA identity for the dock =====
// Installed web apps run inside a browser process, so grouping by executable or
// AUMID alone collapses every PWA into "NAI Browser". These pure helpers mirror
// the backend resolver (`pwa::window_app_key` + `weg_core::identity`) so the
// dock, previews and predictive matching all agree on one identity:
//
//   - window.appKey / item.appKey are authoritative when present (backend);
//   - otherwise the Chromium AUMID embeds `_crx_<app id>` (or `_<app id>`);
//     the app-name component may be SHORTENED by Windows' 64-char AUMID budget;
//   - when the provider registry is unavailable, the normalized AUMID is still
//     a stable per-app key so PWAs never collapse into the host browser;
//   - title fallback only applies to browser windows WITHOUT an AUMID.
//
// Keep in sync with src/background/modules/nai/pwa.rs and identity.rs.

import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";

/** Registry row fields needed to map provider app ids back to launcher keys. */
export interface PwaRegistryApp {
  id: string;
  name: string;
  pwaAppId?: string | null;
  pwa_app_id?: string | null;
}

/** Chromium `installer::kMaxAppModelIdLength` (BuildAppUserModelId). */
const MAX_APP_MODEL_ID_LENGTH = 64;

export function pwaAppIdOf(app: PwaRegistryApp): string | null {
  const id = app.pwaAppId ?? app.pwa_app_id ?? "";
  return id ? id.toLowerCase() : null;
}

/** Browser processes that can host an installed PWA window. */
export function isBrowserProcess(path: string | null | undefined): boolean {
  const stem = (path ?? "").toLowerCase().split(/[\\/]/).pop()?.replace(/\.(exe|bin|lnk)$/, "") ?? "";
  return stem === "browseros" || stem === "browser" || stem === "chrome" || stem === "msedge" ||
    stem === "nai_navigator" || stem === "nai_browser" || stem === "chrome_proxy" || stem.startsWith("msedge");
}

/**
 * Web-app id token embedded in a Chromium AUMID. Real builds use
 * `<base>._crx_<appid>[.<profile>]` (`GenerateApplicationNameFromAppId`);
 * older/odd builds use `_<appid>`.
 */
export function appIdFromUmid(umid: string | null | undefined): string | null {
  const lower = (umid ?? "").toLowerCase();
  if (!lower) return null;
  const parts = lower.split(".");
  const part = parts.find((p) => p.startsWith("_crx_")) ?? parts.find((p) => p.startsWith("_") && p.length > 1);
  if (!part) return null;
  return part.startsWith("_crx_") ? part.slice(5) : part.slice(1);
}

/** Chromium `ShortenAppModelIdComponent`: keep first/last halves. */
export function shortenAppModelIdComponent(component: string, desiredLength: number): string {
  if (component.length <= desiredLength) return component;
  const head = Math.floor(desiredLength / 2);
  const tail = desiredLength - head;
  return component.slice(0, head) + component.slice(component.length - tail);
}

/**
 * Does a (possibly shortened) AUMID web-app token belong to `appId`?
 *
 * Mirrors `ShellUtil::BuildAppUserModelId`: the app-name component is
 * `_crx_<app_id>`; with N components the per-component budget is
 * `(64 - (N - 1)) / N`, and longer components are shortened by keeping the
 * first/last halves. The live 2-component AUMID maps a 32-char app id to a
 * 26-char token: first 10 + last 16 chars.
 */
export function aumidTokenMatchesAppId(token: string, appId: string): boolean {
  const component = `_crx_${appId}`;
  const lower = token.toLowerCase();
  for (let components = 1; components <= 4; components++) {
    const budget = Math.floor((MAX_APP_MODEL_ID_LENGTH - (components - 1)) / components);
    if (budget < 2) continue;
    const shortened = shortenAppModelIdComponent(component, budget);
    const candidate = shortened.startsWith("_crx_") ? shortened.slice(5) : shortened;
    if (candidate.toLowerCase() === lower) return true;
  }
  return false;
}

/** Resolve a PWA registry row from a window/shortcut AUMID. */
export function pwaAppForUmid(
  apps: PwaRegistryApp[],
  umid: string | null | undefined,
): PwaRegistryApp | null {
  const lower = (umid ?? "").toLowerCase();
  if (!lower) return null;
  const token = appIdFromUmid(lower);
  if (token) {
    const exact = apps.find((app) => pwaAppIdOf(app) === token);
    if (exact) return exact;
    const shortened = apps.find((app) => {
      const appId = pwaAppIdOf(app);
      return !!appId && aumidTokenMatchesAppId(token, appId);
    });
    if (shortened) return shortened;
  }
  // Unshortened/odd builds may embed the full app id directly.
  return apps.find((app) => {
    const id = pwaAppIdOf(app);
    return !!id && lower.includes(id);
  }) ?? null;
}

export function pwaAppByKey(apps: PwaRegistryApp[], key: string | null | undefined): PwaRegistryApp | null {
  if (!key) return null;
  const lower = key.toLowerCase();
  return apps.find((app) => app.id.toLowerCase() === lower) ?? null;
}

/**
 * Stable fallback key for a PWA whose registry row is not available yet.
 * This is the same normalized AUMID the generic backend identity uses for the
 * window, so prediction and dock grouping agree while the provider is offline.
 */
function fallbackKey(umid: string): string {
  return umid.trim().toLowerCase().replace(/ /g, ".");
}

/**
 * Human-readable fallback name for a PWA window whose registry row is not
 * available yet. Chromium app-window titles read `<app name> - <subtitle>`, so
 * the prefix is the app identity; single-segment titles are kept as-is.
 */
export function pwaFallbackName(w: UserAppWindow): string | null {
  const title = (w.title ?? "").trim();
  if (!title) return null;
  return title.split(" - ")[0]?.trim() || title;
}

/** Canonical PWA app key of a window, or null when it is not a PWA. */
export function pwaKeyOfWindow(apps: PwaRegistryApp[], w: UserAppWindow): string | null {
  const token = appIdFromUmid(w.umid);
  const byUmid = pwaAppForUmid(apps, w.umid);
  if (w.appKey) {
    const row = pwaAppByKey(apps, w.appKey);
    if (row) return row.id.toLowerCase();
    // A backend launcher key stays authoritative while the registry is empty.
    if (!byUmid) return w.appKey.toLowerCase();
  }
  if (byUmid) return byUmid.id.toLowerCase();
  // Provider offline/empty: the AUMID is still a per-app identity, so the PWA
  // gets its own dock slot instead of collapsing into the browser.
  if (token) return fallbackKey(w.umid!);
  // A normal browser tab titled like a PWA publishes an AUMID and must stay a
  // browser window; the backend applies the same guard.
  if (w.umid) return null;
  if (!isBrowserProcess(w.process?.path)) return null;
  const title = (w.title ?? "").trim().toLowerCase();
  if (!title) return null;
  return apps.find((app) => {
    const name = app.name.trim().toLowerCase();
    return !!pwaAppIdOf(app) && !!name && title.startsWith(name);
  })?.id.toLowerCase() ?? null;
}

/** Canonical PWA app key of a dock item, or null when it is not a PWA. */
export function pwaKeyOfItem(apps: PwaRegistryApp[], item: AppOrFileWegItem): string | null {
  const token = appIdFromUmid(item.umid);
  const byUmid = pwaAppForUmid(apps, item.umid);
  if (item.appKey) {
    const row = pwaAppByKey(apps, item.appKey);
    if (row) return row.id.toLowerCase();
    if (!byUmid) return item.appKey.toLowerCase();
  }
  if (byUmid) return byUmid.id.toLowerCase();
  if (token) return fallbackKey(item.umid!);
  if (item.umid) return null;
  const command = item.relaunch?.command ?? item.path;
  if (!isBrowserProcess(command)) return null;
  const title = (item.displayName ?? "").trim().toLowerCase();
  if (!title) return null;
  return apps.find((app) => {
    const name = app.name.trim().toLowerCase();
    return !!pwaAppIdOf(app) && !!name && title.startsWith(name);
  })?.id.toLowerCase() ?? null;
}
