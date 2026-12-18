import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";

/**
 * Same appKey (for PWAs), same umid when both carry one, or same path
 * (case-insensitive on Windows). Prevents an installed PWA from matching the
 * hosting browser executable or another PWA when pinning.
 */
export function isSameAppOrFile(
  a: Pick<AppOrFileWegItem, "umid" | "path" | "appKey">,
  b: Pick<AppOrFileWegItem, "umid" | "path" | "appKey">,
): boolean {
  if (a.appKey || b.appKey) {
    if (a.appKey && b.appKey) {
      return a.appKey === b.appKey;
    }
    return !!(a.umid && b.umid && a.umid === b.umid);
  }
  if (a.umid && b.umid) {
    return a.umid === b.umid;
  }
  const path = a.path.toLowerCase();
  return path !== "" && path === b.path.toLowerCase();
}

/**
 * Apps like Chrome web apps set their relaunch command and display name after
 * the window is created, so items created from the first window snapshot would
 * keep stale data. Never touches NAI registry / PWA items so their curated
 * `displayName`, `appKey`, and `relaunch` metadata are never clobbered.
 */
export function syncItemWithWindows(
  item: AppOrFileWegItem,
  windows: UserAppWindow[],
  isNaiManaged: (item: AppOrFileWegItem, win: UserAppWindow) => boolean,
): AppOrFileWegItem | null {
  if (item.appKey) return null;

  // only windows identified by the item's umid, path-matched windows may belong to another app
  const sameApp = windows.filter((w) => item.umid && w.umid === item.umid);
  const win = sameApp.find((w) => w.relaunch) ?? sameApp[0];
  if (!win) return null;

  if (isNaiManaged(item, win)) return null;

  if (item.pinned) {
    return !item.relaunch && win.relaunch ? { ...item, relaunch: win.relaunch } : null;
  }

  const displayName = win.appName || item.displayName;
  const relaunch = win.relaunch ?? null;
  const unchanged = item.displayName === displayName &&
    item.preventPinning === win.preventPinning &&
    JSON.stringify(item.relaunch) === JSON.stringify(relaunch);
  if (unchanged) return null;

  return { ...item, displayName, preventPinning: win.preventPinning, relaunch };
}
