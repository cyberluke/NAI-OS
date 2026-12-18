import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";
import { pwaAppByKey, pwaKeyOfItem, pwaKeyOfWindow, type PwaRegistryApp } from "./pwaIdentity.ts";

/** One row of the launcher's NAI app inventory (static apps + installed PWAs). */
export interface NaiAppDescriptor extends PwaRegistryApp {
  kind?: string | null;
  path?: string | null;
  iconPath?: string | null;
  icon_path?: string | null;
  executablePath?: string | null;
}

let _apps: NaiAppDescriptor[] | null = null;
let _promise: Promise<NaiAppDescriptor[]> | null = null;
// Reactive latch so the dock-items effect re-runs (and re-labels runtime
// items) the moment the registry arrives or an install/uninstall changes it.
let _version = $state(0);

function requestApps(): Promise<NaiAppDescriptor[]> {
  _promise ??= terminalBus
    .invoke(TerminalCommand.NaiApps)
    .then((apps) => {
      _apps = apps as unknown as NaiAppDescriptor[];
      _version++;
      return _apps!;
    })
    .catch((error) => {
      // Allow a later call/event to retry after a transient provider failure.
      _promise = null;
      throw error;
    }) as Promise<NaiAppDescriptor[]>;
  return _promise;
}

// The first provider probe runs off-thread (the browser may still be
// starting), so the installed-PWA inventory can arrive after the dock has
// already rendered windows. Refresh the table instead of keeping a stale list.
void terminalBus
  .subscribe(TerminalEvent.NaiPwaChanged, () => {
    _promise = null;
    void requestApps().catch(() => {
      // Keep the last known table; the next event retries.
    });
  })
  .catch(() => {});

class NaiRegistry {
  /** Bumps when a fresh NAI app table has been applied. */
  get version() {
    return _version;
  }

  get apps(): NaiAppDescriptor[] {
    return _apps ?? [];
  }

  ensureLoaded(): Promise<NaiAppDescriptor[]> {
    return requestApps();
  }

  byId(id: string | null | undefined): NaiAppDescriptor | null {
    if (!id) return null;
    const lower = id.toLowerCase();
    return this.apps.find((app) => app.id.toLowerCase() === lower) ?? null;
  }

  /** Resolve a NAI registry app whose executable matches a window's worker exe.
   *  Matches on the exe base so `soffice.bin` maps to the `soffice.exe` entry. */
  forWindow(app: UserAppWindow): NaiAppDescriptor | null {
    const exe = (app.process?.path ?? "").toLowerCase().split(/[\\/]/).pop() ?? "";
    if (!exe) return null;
    const base = exe.replace(/\.(exe|bin)$/, "");
    return (
      this.apps.find((a) => {
        const target = (a.executablePath || a.path || "").split(/[\\/]/).pop()?.toLowerCase() ?? "";
        if (!target) return false;
        return (
          target === exe ||
          target.replace(/\.(exe|bin)$/, "") === base ||
          // WindowsApps per-version folders drift; compare the exe base too
          (target.includes("winget") && target.endsWith(".exe") && target.replace(/\.exe$/, "") === base)
        );
      }) ?? null
    );
  }

  /** Icon for a registry row; PWAs carry their artwork in `path`. */
  iconOf(app: NaiAppDescriptor | null): string | null {
    return app?.iconPath ?? app?.icon_path ?? app?.path ?? null;
  }

  pwaKeyForWindow(window: UserAppWindow): string | null {
    return pwaKeyOfWindow(this.apps, window);
  }

  pwaForWindow(window: UserAppWindow): NaiAppDescriptor | null {
    return this.byId(this.pwaKeyForWindow(window));
  }

  pwaKeyForItem(item: AppOrFileWegItem): string | null {
    return pwaKeyOfItem(this.apps, item);
  }

  pwaForItem(item: AppOrFileWegItem): NaiAppDescriptor | null {
    return pwaAppByKey(this.apps, this.pwaKeyForItem(item)) as NaiAppDescriptor | null;
  }
}

export const naiRegistry = new NaiRegistry();
void naiRegistry.ensureLoaded().catch(() => {
  // Provider offline: dock PWA identity falls back to the window AUMID.
});
