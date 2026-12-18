import { invoke, SeelenCommand, SeelenEvent, subscribe, Widget } from "@seelen-ui/lib";
import type { Wallpaper } from "@seelen-ui/lib/types";
import { locale } from "./i18n/index.ts";
import { debounce } from "lodash";
import { untrack } from "svelte";
import { calculateMonitorCoverage } from "./utils/monitorCoverage.ts";
import {
  focused,
  interactables,
  monitors,
  performanceMode,
  players,
  settings as _settings,
  virtualDesktops,
  wallpapers,
} from "./getters.svelte.ts";
import WallpaperState from "libs/ui/svelte/components/Wallpaper/state.svelte.ts";
import { rootEffectAsync } from "libs/ui/svelte/utils/RootEffect.svelte.ts";
import { computeAmbientAllowed } from "./state/ambientPolicy.ts";

const settings = $derived.by(() => ({
  ..._settings.value.byWidget["@seelen/wallpaper-manager"],
  byWallpaper: _settings.value.byWallpaper,
  byMonitor: _settings.value.monitorsV3,
}));

$effect.root(() => {
  $effect(() => {
    locale.set(_settings.value.language);
  });

  $effect(() => {
    WallpaperState.player = players.value.find((p) => p.default) || null;
  });
});

let idle = $state(false);
const setAsIdle = debounce(
  () => {
    idle = true;
  },
  1000 * 60 * 3,
); // 3 min
subscribe(SeelenEvent.GlobalMouseMove, () => {
  if (idle) idle = false;
  setAsIdle();
});

/// NAI Ambient Light guards (spec §3). Consolidated, pure, derived — no
/// duplicate independent flag paths. Missing/unknown runtime state fails closed
/// to ambient-static.
const reducedMotion = $derived(window.matchMedia("(prefers-reduced-motion: reduce)").matches);
let documentVisible = $state(!document.hidden);
document.addEventListener("visibilitychange", () => {
  documentVisible = !document.hidden;
});
/// Heuristic in the absence of a native GPU-loss probe: the wallpaper widget is
/// force-HW-accelerated by metadata, so we default to accelerated and let a
/// failure degrade via wired signals when a native probe becomes available.
const hardwareAccelerated = $state(true);
const foregroundIsFullscreen = $derived(
  // The native performance detector maps GameMode / MixedReality / fullscreen
  // to `Extreme`; treat that as the fullscreen/fullscreen-game hard stop.
  performanceMode.value === "Extreme",
);
void foregroundIsFullscreen;

/// Single consolidated ambient-allowed policy per monitor (spec §3). Paused
/// reasons are explicit; any unknown state fails closed to static. Pure policy
/// lives in ambientPolicy.ts (unit-tested); this maps live reactive state to it.
function ambientAllowedFor(monitorId: string, isCovered: boolean): {
  allowed: boolean;
  reason: string | null;
} {
  return computeAmbientAllowed({
    enabled: getAmbientEnabledFor(monitorId),
    wallpaperIsStillImage: true, // AmbientLight only renders for still images
    imageLoaded: true, // the Wallpaper component only mounts it after load
    performanceMode: String(performanceMode.value),
    monitorIsCovered: isCovered,
    idleFor3Minutes: idle,
    documentVisible,
    reducedMotion,
    hardwareAccelerated,
    transitioningOut: false, // handled via slot `out` in Monitor, not the policy
  });
}

/// Whether the per-monitor active wallpaper has ambient light enabled. Resolves
/// via the wallpaper assigned to the monitor's active workspace.
function getAmbientEnabledFor(monitorId: string): boolean {
  const monitorData = virtualDesktops.value.monitors?.[monitorId];
  const activeWorkspace = monitorData?.workspaces?.flat()?.find(
    (ws: { id: string }) => ws.id === monitorData.active_workspace,
  );
  const wallpaperId = activeWorkspace?.wallpaper as import("@seelen-ui/lib/types").WallpaperId | null | undefined;
  if (!wallpaperId) return false;
  const wallpaper = wallpapers.value.find((w) => w.id === wallpaperId);
  if (!wallpaper) return false;
  const cfg = settings.byWallpaper[wallpaperId];
  return Boolean(cfg?.ambientLight?.enabled);
}

function coveredMonitorIds(): Set<string> {
  const paused = new Set<string>();
  if (performanceMode.value !== "Disabled" || idle) {
    return new Set(monitors.value.map((m) => m.id));
  }
  const visibleWindows = interactables.value.filter((w) => !w.isIconic && w.rect != null);
  for (const monitor of monitors.value) {
    const windowRects = visibleWindows
      .filter((w) => w.monitor === monitor.id)
      .map((w) => w.rect!);
    if (calculateMonitorCoverage(monitor.rect, windowRects) > settings.coveragePauseThreshold) {
      paused.add(monitor.id);
    }
  }
  return paused;
}

const muted = $derived(!["Progman", "SysListView32"].includes(focused.value.class));

// how long a monitor must stay uncovered before actually unpausing, to avoid
// pause/unpause flicker during fast window rearrangements (e.g. workspace switch)
const UNPAUSE_DEBOUNCE_MS = 400;

const desiredPausedMonitors = $derived.by(() => coveredMonitorIds());

let pausedMonitors = $state<Set<string>>(new Set());
const unpauseTimers = new Map<string, ReturnType<typeof setTimeout>>();

$effect.root(() => {
  $effect(() => {
    const desired = desiredPausedMonitors;

    untrack(() => {
      // covered monitors pause immediately, and cancel any pending unpause
      for (const monitorId of desired) {
        const timer = unpauseTimers.get(monitorId);
        if (timer) {
          clearTimeout(timer);
          unpauseTimers.delete(monitorId);
        }
        if (!pausedMonitors.has(monitorId)) {
          pausedMonitors = new Set(pausedMonitors).add(monitorId);
        }
      }

      // monitors no longer covered wait a bit before actually unpausing
      for (const monitorId of pausedMonitors) {
        if (desired.has(monitorId) || unpauseTimers.has(monitorId)) continue;
        unpauseTimers.set(
          monitorId,
          setTimeout(() => {
            unpauseTimers.delete(monitorId);
            pausedMonitors = new Set([...pausedMonitors].filter((id) => id !== monitorId));
          }, UNPAUSE_DEBOUNCE_MS),
        );
      }
    });
  });
});

const desktopRect = $derived.by(() => {
  let rect = { top: 0, left: 0, right: 0, bottom: 0 };
  for (const monitor of monitors.value) {
    rect.left = Math.min(rect.left, monitor.rect.left);
    rect.top = Math.min(rect.top, monitor.rect.top);
    rect.right = Math.max(rect.right, monitor.rect.right);
    rect.bottom = Math.max(rect.bottom, monitor.rect.bottom);
  }
  return rect;
});

const relativeMonitors = $derived.by(() => {
  return monitors.value.map((monitor) => ({
    ...monitor,
    rect: {
      ...monitor.rect,
      left: monitor.rect.left - desktopRect.left,
      top: monitor.rect.top - desktopRect.top,
      right: monitor.rect.right - desktopRect.left,
      bottom: monitor.rect.bottom - desktopRect.top,
    },
  }));
});

class State {
  get settings() {
    return settings;
  }
  get relativeMonitors() {
    return relativeMonitors;
  }
  get virtualDesktops() {
    return virtualDesktops.value;
  }
  get wallpapers() {
    return wallpapers.value;
  }
  get performanceMode() {
    return performanceMode.value;
  }
  get muted() {
    return muted;
  }
  isPaused(monitorId: string): boolean {
    return pausedMonitors.has(monitorId);
  }
  /** Consolidated NAI Ambient Light permission for a monitor (spec §3). Fails
   *  closed to static when authoritative runtime state is unknown. */
  ambientAllowed(monitorId: string): { allowed: boolean; reason: string | null } {
    const covered = pausedMonitors.has(monitorId);
    return ambientAllowedFor(monitorId, covered);
  }
  /** Reduced-motion + HW-accel guards, threaded to the Wallpaper component. */
  get ambientReducedMotion() {
    return reducedMotion;
  }
  get ambientHardwareAccelerated() {
    return hardwareAccelerated;
  }
  get players() {
    return players.value;
  }

  findWallpaper(wallpaperId: string | null | undefined): Wallpaper | undefined {
    if (!wallpaperId) return undefined;
    return this.wallpapers.find((w) => w.id === wallpaperId);
  }
}

// wait for initial positioning before ready;
Widget.self.preReadyTasks.push(
  rootEffectAsync(() => {
    desktopRect;
    return invoke(SeelenCommand.SetAsWallpaper);
  }),
);

export const gState = new State();
