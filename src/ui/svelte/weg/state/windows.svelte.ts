import { SeelenEvent, subscribe, Widget } from "@seelen-ui/lib";
import {
  type FocusedApp,
  SeelenWegSide,
  type UserAppWindow,
  type UserAppWindowColors,
  WegTemporalItemsVisibility,
} from "@seelen-ui/lib/types";
import { settingsState } from "./settings.svelte.ts";
import { systemState } from "./system.svelte.ts";
import { debounce } from "lodash";
import type { AppOrFileWegItem } from "../types.ts";
import { windowsOnActiveWorkspaces } from "libs/ui/svelte/utils/workspaceFilter.ts";
import { focused, interactables, previews, selfWinId, virtualDesktops, widgetStatuses, windowsColors } from "./getters.svelte.ts";
import { vscodeGroupKey } from "./preview.svelte.ts";
import { naiRegistry } from "./naiRegistry.svelte.ts";

export { focused, interactables, previews, widgetStatuses, windowsColors };

const widget = Widget.getCurrent();

let _delayedFocused = $state<FocusedApp | null>(
  focused.isInitialized() ? (focused.value ?? null) : null,
);
const setDelayedFocused = debounce((v: FocusedApp) => {
  _delayedFocused = v;
}, 200);

subscribe(SeelenEvent.GlobalFocusChanged, (e) => {
  focused.value = e.payload;
  if (e.payload.hwnd === selfWinId.value) {
    setDelayedFocused.cancel();
    return;
  }
  if (interactables.value?.some((w) => w.hwnd === e.payload.hwnd)) {
    setDelayedFocused(e.payload);
    setDelayedFocused.flush();
  }
});

/** Windows that belong to this dock, honoring the "On Monitor" / "On Workspace" temporal items visibility. */
const _dockWindows = $derived.by(() => {
  const list = interactables.value ?? [];
  const visibility = settingsState.value.temporalItemsVisibility;
  if (visibility === WegTemporalItemsVisibility.All) {
    return list;
  }

  const monitorId = systemState.currentMonitor.id;
  const onMonitor = list.filter((w) => w.monitor === monitorId);
  if (visibility !== WegTemporalItemsVisibility.OnWorkspace) {
    return onMonitor;
  }

  const activeHwnds = windowsOnActiveWorkspaces(virtualDesktops.value, [monitorId]);
  if (!activeHwnds) {
    return onMonitor;
  }
  return onMonitor.filter((w) => activeHwnds.has(w.hwnd));
});

const _topInteractableWindow = $derived(
  (interactables.value ?? [])
    .toSorted((a, b) => b.lastForegroundAt - a.lastForegroundAt)
    .find((w) => w.monitor === widget.decoded.monitorId && !w.isIconic),
);

const _currentMonitorMaximizedColors = $derived.by((): UserAppWindowColors | null => {
  const monitorId = widget.decoded.monitorId;
  const maximized = (interactables.value ?? [])
    .toSorted((a, b) => b.lastForegroundAt - a.lastForegroundAt)
    .find((w) => !w.isIconic && w.isZoomed && w.monitor === monitorId);
  if (!maximized) return null;
  return windowsColors.value?.[maximized.hwnd] ?? null;
});

const _isDockOverlapped = $derived.by(() => {
  // If foreground is not in interactable windows, return false directly, this handled start menu or desktop focus cases.
  const foreground = focused.value;
  if (!(interactables.value ?? []).some((w) => w.hwnd === foreground.hwnd)) {
    return false;
  }

  // Check if any interactable window overlaps with the hitbox
  const a = settingsState.widgetRect.hitboxRect;
  for (const app of interactables.value ?? []) {
    if (app.monitor !== widget.decoded.monitorId || app.isIconic || !app.rect) continue;
    const b = app.rect;

    if (!(a.right <= b.left || a.left >= b.right || a.bottom <= b.top || a.top >= b.bottom)) {
      return true;
    }
  }

  return false;
});

class WindowsState {
  get dockWindows() {
    return _dockWindows;
  }

  get topInteractableWindow() {
    return _topInteractableWindow;
  }

  get delayedFocused(): FocusedApp | null {
    return _delayedFocused;
  }

  get isDockOverlapped() {
    return _isDockOverlapped;
  }
}

export const windowsState = new WindowsState();

// on change of this function update src\background\widgets\weg\cli.rs too.
export function getWindowsForItem(
  item: AppOrFileWegItem,
  windows: UserAppWindow[],
): UserAppWindow[] {
  // `relaunch` is null for unpackaged Chromium/Electron windows with no
  // property-store AppUserModelId (ChatGPT, BrowserOS, NAI Browser). Guard the
  // optional chain end-to-end, mirroring the Rust twin (cli.rs uses
  // `relaunch.as_ref().map(|r| r.command.to_lowercase())`). An unguarded
  // `.toLowerCase()` here throws TypeError on null relaunch, which aborts the
  // whole dock-item reconciliation effect and permanently drops those apps from
  // the dock even though they remain valid Alt+Tab windows.
  const itemCommand = item.relaunch?.command?.toLowerCase() ?? "";
  const itemPath = item.path.toLowerCase();
  const itemPwaKey = naiRegistry.pwaKeyForItem(item);
  const itemCodeGroup = vscodeGroupKey(item.umid, item.path) ?? vscodeGroupKey(item.umid, itemCommand);
  const seen = new Set<number>();

  return windows.filter((w) => {
    // Installed PWAs are their own application even though the hosting browser
    // owns the process/AUMID. Never let a PWA window fall through to the
    // browser item's path/AUMID match (that is what collapsed it into
    // "NAI Browser" in the dock).
    const windowPwaKey = naiRegistry.pwaKeyForWindow(w);
    if (windowPwaKey) {
      if (itemPwaKey === windowPwaKey) return true;
      // Exact AUMID is the physical PWA identity; it survives provider
      // outages where the launcher key and the dock's fallback key differ,
      // and a pinned PWA shortcut can own its window without a duplicate.
      return !!w.umid && item.umid === w.umid;
    }
    if (itemPwaKey) {
      return false;
    }
    const windowCodeGroup = vscodeGroupKey(w.umid, w.process.path);
    if (itemCodeGroup || windowCodeGroup) {
      return itemCodeGroup === windowCodeGroup;
    }
    const winPath = w.process.path?.toLowerCase() ?? "";
    // The executable path is the authoritative identity for a desktop app. A
    // window's AUMID and the dock item's AUMID can legitimately diverge for the
    // same app (e.g. a Total Commander window reports the `Lister{...}` AUMID
    // while its pinned shortcut carries none), so a path match must win over a
    // one-sided AUMID mismatch — otherwise a single running app renders as two
    // dock icons and its shortcut can no longer focus it.
    if (winPath !== "" && (itemCommand === winPath || itemPath === winPath)) {
      return true;
    }
    // AUMID equality is used only when path matching cannot confirm identity
    // and BOTH sides carry an AUMID (Store/UWP leftovers where the path may be
    // a per-version WindowsApps folder that drifts between updates).
    if (w.umid && item.umid) {
      return item.umid === w.umid;
    }
    // Last resort for a window with no resolvable path drive (broken process
    // table): keep the original lexical fallback.
    if (!w.umid) {
      return winPath !== "" && (itemCommand === winPath || itemPath === winPath);
    }
    return false;
  }).filter((w) => {
    if (seen.has(w.hwnd)) return false;
    seen.add(w.hwnd);
    return true;
  });
}

$effect.root(() => {
  $effect(() => {
    if (_delayedFocused === null && focused.isInitialized() && focused.value) {
      _delayedFocused = focused.value;
    }
  });

  $effect(() => {
    const colors = _currentMonitorMaximizedColors;
    const root = document.documentElement;

    root.dataset.thereIsMaximizedOnBg = `${!!colors}`;

    if (!colors) {
      root.style.removeProperty("--window-gradient");
      return;
    }

    const toRgba = ({ r, g, b, a }: { r: number; g: number; b: number; a: number }) =>
      `rgba(${r},${g},${b},${(a / 255).toFixed(3)})`;

    const toHGradient = (stops: typeof colors.top) =>
      `linear-gradient(to right,${
        stops
          .map((c, i) => `${toRgba(c)} ${((i / (stops.length - 1)) * 100).toFixed(1)}%`)
          .join(",")
      })`;

    const toVGradient = (stops: typeof colors.left) =>
      `linear-gradient(to bottom,${
        stops
          .map((c, i) => `${toRgba(c)} ${((i / (stops.length - 1)) * 100).toFixed(1)}%`)
          .join(",")
      })`;

    const pos = settingsState.position;
    if (pos === SeelenWegSide.Top) {
      root.style.setProperty("--window-gradient", toHGradient(colors.top));
    } else if (pos === SeelenWegSide.Bottom) {
      root.style.setProperty("--window-gradient", toHGradient(colors.bottom));
    } else if (pos === SeelenWegSide.Left) {
      root.style.setProperty("--window-gradient", toVGradient(colors.left));
    } else {
      root.style.setProperty("--window-gradient", toVGradient(colors.right));
    }
  });
});
