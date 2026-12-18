import type { UserAppWindow } from "@seelen-ui/lib/types";

/**
 * Returns whether clicking a multi-window dock item should cycle its windows
 * (`true`) or delegate to `clickGroupedItem` (`false`).
 *
 * `Ctrl+Click` always cycles windows (matching the Windows taskbar).
 * Bare click falls back to cycling when `@seelen/weg-preview` is disabled and
 * the configured `groupedClickAction` is `"OpenPreview"` (the default), so
 * explicit `"ActivateLastUsed"` / `"MinimizeRestoreGroup"` preferences are still
 * honored.
 */
export function shouldCycleWindowsOnClick(
  ctrlKey: boolean,
  previewEnabled: boolean,
  groupedClickAction: string = "OpenPreview",
): boolean {
  return ctrlKey || (!previewEnabled && groupedClickAction === "OpenPreview");
}

/**
 * Chooses which open window of a dock item to focus next when cycling.
 *
 * Checks `rapidLastCycledHwnd` first so rapid clicks keep advancing even while
 * the OS foreground event lags on the previous window, then falls back to
 * `activeHwnd` (wrapping in dock order). When neither matches an open window,
 * picks the most recently foregrounded window so clicking an unfocused app
 * returns to its last active window.
 */
export function pickNextWindowToFocus<T extends Pick<UserAppWindow, "hwnd" | "lastForegroundAt">>(
  windows: readonly T[],
  activeHwnd: number | null | undefined,
  rapidLastCycledHwnd?: number | null,
): T | null {
  if (windows.length === 0) return null;
  if (windows.length === 1) return windows[0]!;

  for (const currentHwnd of [rapidLastCycledHwnd, activeHwnd]) {
    if (currentHwnd == null) continue;
    const idx = windows.findIndex((w) => w.hwnd === currentHwnd);
    if (idx !== -1) {
      return windows[(idx + 1) % windows.length]!;
    }
  }

  let best = windows[0]!;
  for (let i = 1; i < windows.length; i++) {
    const candidate = windows[i]!;
    if (candidate.lastForegroundAt > best.lastForegroundAt) {
      best = candidate;
    }
  }
  return best;
}
