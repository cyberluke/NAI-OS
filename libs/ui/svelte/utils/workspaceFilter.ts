import type { VirtualDesktops } from "@seelen-ui/lib/types";

/**
 * Window HWNDs that are on the active workspace of the given monitors (or any monitor if omitted),
 * plus pinned windows which live on every workspace.
 *
 * Returns `null` when workspace information is not available yet for the requested monitors so
 * callers avoid hiding all windows during startup.
 */
export function windowsOnActiveWorkspaces(
  virtualDesktops: VirtualDesktops | null | undefined,
  monitorIds?: string[],
): Set<number> | null {
  if (!virtualDesktops) {
    return null;
  }

  const keys = monitorIds && monitorIds.length > 0 ? monitorIds : Object.keys(virtualDesktops.monitors);
  let foundMonitor = false;
  const hwnds = new Set<number>(virtualDesktops.pinned ?? []);

  for (const id of keys) {
    const monitor = virtualDesktops.monitors[id];
    if (!monitor) {
      continue;
    }
    foundMonitor = true;
    for (const row of monitor.workspaces ?? []) {
      const active = row.find((ws) => ws.id === monitor.active_workspace);
      if (active) {
        for (const hwnd of active.windows ?? []) {
          hwnds.add(hwnd);
        }
        break;
      }
    }
  }

  return foundMonitor ? hwnds : null;
}
