import { invoke, SeelenCommand, SeelenEvent, subscribe } from "@seelen-ui/lib";
import type { PluginId, WegItem, WegItems } from "@seelen-ui/lib/types";
import { debounce } from "lodash";
import { emit, listen } from "@tauri-apps/api/event";
import type { AppOrFileWegItem, SeparatorWegItem } from "../types.ts";
import { getWindowsForItem, interactables } from "./windows.svelte.ts";
import { vscodeGroupKey } from "./preview.svelte.ts";
import { plugins, wegItems } from "./getters.svelte.ts";
import { isHorizontalDock } from "./settings.svelte.ts";
import { stableUUID } from "libs/ui/utils.ts";
// ---- NAI app registry enrichment -----------------------------------------
// A LibreOffice-family window reports its WORKER process ("soffice.bin") as the
// dock identity, which yields a bare exe label and no usable icon. The NAI app
// registry (the same table the launcher surfaces "NAI Office" from) knows the
// friendly name + icon for that executable. Installed PWAs use the same table,
// but resolve by their own app key instead of the hosting browser's exe.
import { naiRegistry } from "./naiRegistry.svelte.ts";
import { pwaFallbackName } from "./pwaIdentity.ts";
import { isSameAppOrFile, syncItemWithWindows } from "./itemSync.ts";
import { ensureCoreDockPlugins, pruneUninstalledDockPlugins } from "./dockPlugins.ts";

interface OptimisticDockState {
  isReorderDisabled: boolean;
  items: WegItem[];
}

interface SyncPayload {
  source: string;
  state: OptimisticDockState;
}

const CLIENT_ID = crypto.randomUUID();

export const HARDCODED_SEPARATOR_LEFT: SeparatorWegItem = {
  id: "hardcoded-separator-1",
  type: "Separator",
};

export const HARDCODED_SEPARATOR_RIGHT: SeparatorWegItem = {
  id: "hardcoded-separator-2",
  type: "Separator",
};

function getStateFromStored(state: WegItems): OptimisticDockState {
  // check used for duplicate ids
  const seen = new Set<string>([HARDCODED_SEPARATOR_LEFT.id, HARDCODED_SEPARATOR_RIGHT.id]);
  const sanitize = (items: WegItem[]) =>
    items.filter((item) => {
      if (seen.has(item.id)) return false;
      seen.add(item.id);
      return true;
    });

  return {
    isReorderDisabled: state.isReorderDisabled,
    items: [
      ...sanitize(state.left),
      HARDCODED_SEPARATOR_LEFT,
      ...sanitize(state.center),
      HARDCODED_SEPARATOR_RIGHT,
      ...sanitize(state.right),
    ],
  };
}

const _initialStored = ensureCoreDockPlugins(wegItems.value);
let _dockState = $state(getStateFromStored(_initialStored.state));

export const dockState = {
  get isReorderDisabled() {
    return _dockState.isReorderDisabled;
  },
  get items() {
    return _dockState.items;
  },
  get state() {
    return _dockState;
  },
  set state(value: OptimisticDockState) {
    _dockState = value;
  },
  set items(value: WegItem[]) {
    _dockState = { ..._dockState, items: value };
  },
};

subscribe(SeelenEvent.WegAddItem, (e) => {
  const item: AppOrFileWegItem = {
    ...e.payload,
    id: crypto.randomUUID(),
    type: "AppOrFile",
  };

  // The app could already be on the dock (pinned or only open), so pin the
  // existing entry instead of adding a duplicate. Never conflate an installed
  // PWA with its hosting browser.
  const existing = _dockState.items.find(
    (i): i is AppOrFileWegItem =>
      i.type === "AppOrFile" &&
      isSameAppOrFile(i, item) &&
      naiRegistry.pwaKeyForItem(i) === naiRegistry.pwaKeyForItem(item),
  );
  if (existing) {
    if (!existing.pinned && item.pinned) {
      dockStateActions.pinApp(existing.id);
    }
    return;
  }

  const items = [..._dockState.items];
  const separatorIdx = items.findIndex((i) => i.id === HARDCODED_SEPARATOR_RIGHT.id);
  items.splice(separatorIdx >= 0 ? separatorIdx : items.length, 0, item);
  _dockState = { ..._dockState, items };
});

subscribe(SeelenEvent.PluginEnabled, (e) => {
  dockStateActions.addPlugin(e.payload);
});

subscribe(SeelenEvent.WegItemsChanged, (e) => {
  // Reload the entire dock state from the backend (self-healing wiped core plugins)
  const healed = ensureCoreDockPlugins(e.payload);
  _dockState = getStateFromStored(healed.state);
  if (healed.healed) {
    saveDockState(_dockState);
  }
});

let isRemoteUpdate = false;
listen<SyncPayload>("hidden::sync-dock-items", ({ payload }) => {
  if (payload.source === CLIENT_ID) return;
  if (JSON.stringify(payload.state) !== JSON.stringify(_dockState)) {
    isRemoteUpdate = true;
    _dockState = payload.state;
  }
});

const emitSyncEvent = debounce((state: OptimisticDockState) => {
  emit<SyncPayload>("hidden::sync-dock-items", { source: CLIENT_ID, state });
}, 300);

export function listToGroups(items: WegItem[], includeSeparator = false) {
  let idx1 = items.findIndex((i) => typeof i !== "string" && i.id === HARDCODED_SEPARATOR_LEFT.id);
  let idx2 = items.findIndex((i) => typeof i !== "string" && i.id === HARDCODED_SEPARATOR_RIGHT.id);
  if (idx1 > idx2) {
    [idx1, idx2] = [idx2, idx1];
  }
  return {
    left: items.slice(0, idx1),
    center: includeSeparator ? items.slice(idx1, idx2 + 1) : items.slice(idx1 + 1, idx2),
    right: items.slice(idx2 + 1),
  };
}

const saveDockState = debounce(async (state: OptimisticDockState) => {
  // Debug-level: a full stack trace on every debounced write turned one dock
  // interaction into console noise that looked like a state storm.
  console.debug("[weg] saving dock state", { items: state.items.length });
  await invoke(SeelenCommand.StateWriteWegItems, {
    items: {
      isReorderDisabled: state.isReorderDisabled,
      ...listToGroups(state.items),
    },
  });
}, 1000);

let mounted = false;
$effect.root(() => {
  $effect(() => {
    const state = _dockState;

    if (!mounted) {
      mounted = true;
      if (_initialStored.healed) {
        emitSyncEvent(state);
        saveDockState(state);
      }
      return;
    }

    if (isRemoteUpdate) {
      isRemoteUpdate = false;
      return;
    }

    emitSyncEvent(state);
    saveDockState(state);
  });
});

export const dockStateActions = {
  remove(idToRemove: string) {
    _dockState = {
      ..._dockState,
      items: _dockState.items.filter((item) => item.id !== idToRemove),
    };
  },
  pinApp(id: string) {
    _dockState = {
      ..._dockState,
      items: _dockState.items.map((item) => (item.id === id ? { ...item, pinned: true } : item)),
    };
  },
  unpinApp(id: string) {
    _dockState = {
      ..._dockState,
      items: _dockState.items.map((item) => (item.id === id ? { ...item, pinned: false } : item)),
    };
  },
  addMediaModule() {
    if (!_dockState.items.some((i) => i.type === "Media")) {
      _dockState = {
        ..._dockState,
        items: [..._dockState.items, { id: crypto.randomUUID(), type: "Media" }],
      };
    }
  },
  removeMediaModule() {
    _dockState = {
      ..._dockState,
      items: _dockState.items.filter((i) => i.type !== "Media"),
    };
  },
  addPlugin(plugin: PluginId) {
    if (!plugins.value.some((p) => p.id === plugin)) return;
    if (_dockState.items.some((i) => i.type === "Plugin" && i.plugin === plugin)) return;
    _dockState = {
      ..._dockState,
      items: [..._dockState.items, { id: crypto.randomUUID(), type: "Plugin", plugin }],
    };
  },
  removePlugin(plugin: PluginId) {
    _dockState = {
      ..._dockState,
      items: _dockState.items.filter((i) => !(i.type === "Plugin" && i.plugin === plugin)),
    };
  },
  /** Inserts a new separator next to whichever rendered item is closest to the given cursor position. */
  addSeparatorNear(cursor: { x: number; y: number }) {
    const newSeparator: SeparatorWegItem = { id: crypto.randomUUID(), type: "Separator" };
    const items = [..._dockState.items];

    const containers = Array.from(
      document.querySelectorAll<HTMLElement>(".weg-item-drag-container"),
    );

    let insertIdx = items.findIndex((i) => i.id === HARDCODED_SEPARATOR_RIGHT.id);

    if (containers.length > 0) {
      const horizontal = isHorizontalDock();
      let nearestId: string | undefined;
      let nearestDist = Infinity;
      let insertAfter = false;

      for (const el of containers) {
        const rect = el.getBoundingClientRect();
        const cx = rect.left + rect.width / 2;
        const cy = rect.top + rect.height / 2;
        const dist = Math.hypot(cursor.x - cx, cursor.y - cy);
        if (dist < nearestDist) {
          nearestDist = dist;
          nearestId = el.dataset.itemId;
          insertAfter = horizontal ? cursor.x > cx : cursor.y > cy;
        }
      }

      const nearestIdx = items.findIndex((i) => i.id === nearestId);
      if (nearestIdx !== -1) {
        insertIdx = insertAfter ? nearestIdx + 1 : nearestIdx;
      }
    }

    items.splice(insertIdx, 0, newSeparator);
    _dockState = { ..._dockState, items };
  },
};

$effect.root(() => {
  $effect(() => {
    const pluginIds = new Set(plugins.value.map((p) => p.id));
    const pruned = pruneUninstalledDockPlugins(_dockState.items, pluginIds);
    if (!pruned.changed) return;

    _dockState = {
      ..._dockState,
      items: pruned.items,
    };
  });
});

$effect.root(() => {
  $effect(() => {
    const windows = interactables.value ?? [];
    const state = _dockState;
    // Re-run when the NAI registry arrives or changes so already-rendered
    // runtime items (e.g. a LibreOffice worker labeled "soffice.bin") get
    // relabeled to the launcher identity, and installed PWAs gain their own
    // name/icon instead of the hosting browser's.
    const _ = naiRegistry.version;

    const appOrFileItems = state.items.filter(
      (item): item is AppOrFileWegItem => item.type === "AppOrFile",
    );

    const itemsToRemove = new Set<AppOrFileWegItem>();
    const codeGroups = new Set<string>();
    // Executable identity of an item: the exe path it launches OR its AUMID.
    // Deduplicates a pinned shortcut and a runtime icon that point at the SAME
    // application but disagree on AUMID (e.g. a pinned "Total Commander 64 bit"
    // shortcut with umid=null next to a runtime window carrying a different
    // AUMID) — without this, one running app briefly shows two dock icons.
    const seenExe = new Set<string>();
    const seenPwa = new Set<string>();
    const exeOfItem = (i: AppOrFileWegItem): string => {
      const cmd = i.relaunch?.command || i.path || "";
      const lower = cmd.toLowerCase();
      const stem = lower.split(/[\\/]/).pop()?.replace(/\.lnk$/, "").replace(/\.exe$/, "") ?? "";
      // Prefer the launched executable name as the group identity for desktop
      // apps: a pinned shortcut whose AUMID disagrees with the runtime window's
      // AUMID (Total Commander's `Lister{...}`) must still dedupe to one icon by
      // exe. Only AUMID-only items (Store apps with no sane exe path) use it.
      if (lower.includes(".exe") || lower.includes(".lnk")) return `exe:${stem || lower}`;
      if (i.umid) return `umid:${i.umid.toLowerCase()}`;
      return `exe:${stem || lower}`;
    };
    // Keep the pinned owner (and its position/relaunch data), not a second
    // runtime icon created from a different or missing Electron AUMID.
    for (const item of appOrFileItems.toSorted((a, b) => Number(b.pinned) - Number(a.pinned))) {
      // PWA identity is an app key, not the browser executable that hosts it.
      // Deduplicate one slot per PWA (pinned owner first) before the exe rules.
      const pwaKey = naiRegistry.pwaKeyForItem(item);
      if (pwaKey) {
        if (seenPwa.has(pwaKey)) {
          itemsToRemove.add(item);
          continue;
        }
        seenPwa.add(pwaKey);
      } else {
        const codeGroup = vscodeGroupKey(item.umid, item.path) ?? vscodeGroupKey(item.umid, item.relaunch?.command);
        if (codeGroup && codeGroups.has(codeGroup)) {
          itemsToRemove.add(item);
          continue;
        }
        if (codeGroup) codeGroups.add(codeGroup);
        const exe = exeOfItem(item);
        if (!exe.startsWith("exe:") || exe === "exe:") {
          // AUMID-only or unusable item: keep it (a UWP AppOrFile has no sane exe
          // for identity, but still needs its own runtime slot).
        } else if (seenExe.has(exe)) {
          itemsToRemove.add(item);
          continue;
        } else {
          seenExe.add(exe);
        }
      }
      if (!item.pinned && getWindowsForItem(item, windows).length === 0) {
        itemsToRemove.add(item);
        continue;
      }
    }

    const remainingItems = appOrFileItems.filter((item) => !itemsToRemove.has(item));

    // Relabel runtime items to the NAI registry identity now that it's loaded.
    // A window's raw worker exe (LibreOffice -> soffice.bin) must not surface
    // as the dock label; the launcher shows "NAI Office" from the same table.
    let relabeled = false;
    for (const item of remainingItems) {
      const pwaKey = naiRegistry.pwaKeyForItem(item);
      if (pwaKey) {
        // A PWA must never be relabeled by the hosting browser's exe (that is
        // the NAI Browser entry). Only its own registry row may rename it.
        const pwaApp = naiRegistry.byId(pwaKey);
        if (!pwaApp) continue;
        const newIcon = naiRegistry.iconOf(pwaApp);
        if (item.displayName !== pwaApp.name || item.appKey !== pwaApp.id || newIcon !== item.relaunch?.icon) {
          item.displayName = pwaApp.name;
          // Upgrade the AUMID fallback to the launcher key so
          // relaunch goes through the provider once its registry is available.
          item.appKey = pwaApp.id;
          item.relaunch = {
            command: item.relaunch?.command ?? item.path,
            args: item.relaunch?.args ?? null,
            workingDir: item.relaunch?.workingDir ?? null,
            icon: newIcon,
          };
          relabeled = true;
        }
        continue;
      }
      if (item.pinned) continue;
      const matchedWindow = getWindowsForItem(item, windows)[0];
      if (!matchedWindow) continue;
      const naiApp = naiRegistry.forWindow(matchedWindow);
      if (!naiApp) continue;
      const regIcon = naiRegistry.iconOf(naiApp);
      const newName = naiApp.name;
      const newIcon = regIcon ?? item.relaunch?.icon ?? null;
      const newCommand = naiApp.path ?? item.relaunch?.command ?? item.path;
      if (item.displayName !== newName || newIcon !== item.relaunch?.icon) {
        item.displayName = newName;
        item.relaunch = {
          command: newCommand,
          args: item.relaunch?.args ?? null,
          workingDir: item.relaunch?.workingDir ?? null,
          icon: newIcon,
        };
        relabeled = true;
      }
    }

    const syncedItems = new Map<string, AppOrFileWegItem>();
    for (const item of remainingItems) {
      const synced = syncItemWithWindows(
        item,
        getWindowsForItem(item, windows),
        (it, win) => !!(naiRegistry.pwaKeyForItem(it) || naiRegistry.forWindow(win)),
      );
      if (synced) syncedItems.set(item.id, synced);
    }

    const uncoveredWindows = windows.filter(
      (w) => !remainingItems.some((item) => getWindowsForItem(item, [w]).length > 0),
    );

    const seen = new Set<string>();
    const newItems: AppOrFileWegItem[] = [];

    for (const w of uncoveredWindows) {
      // Installed PWAs get their own slot keyed by the provider app key: the
      // hosting browser exe is shared with every other PWA and the browser,
      // so exe grouping would collapse them all into one icon.
      const pwaKey = naiRegistry.pwaKeyForWindow(w);
      // Group the remaining runtime items by EXECUTABLE, not by AUMID alone, so
      // two instances of the same app (same exe, possibly different/missing
      // AUMIDs such as Total Commander's `Lister{...}`) collapse into ONE dock
      // icon, matching the path-first identity in `getWindowsForItem`.
      // UWP/Store apps keep their AUMID key when no sane exe is present.
      const exeBase = (w.process.path?.toLowerCase().split(/[\\/]/).pop() ?? "")
        .replace(/\.(exe|bin|lnk)$/, "");
      const key = pwaKey ? `pwa:${pwaKey}` : vscodeGroupKey(w.umid, w.process.path) ??
        (exeBase ? `exe:${exeBase}` : (w.umid ?? undefined)) ??
        w.process.path?.toLowerCase();
      if (!key) continue;
      if (seen.has(key)) continue;
      seen.add(key);

      // Never relabel a PWA with the browser's registry row: its own app key
      // resolves the launcher name/artwork (or the browser icon until the
      // registry responds).
      const pwaApp = pwaKey ? naiRegistry.byId(pwaKey) : null;
      const naiApp = pwaKey ? null : naiRegistry.forWindow(w);
      const regIcon = pwaApp ? naiRegistry.iconOf(pwaApp) : naiRegistry.iconOf(naiApp);
      newItems.push({
        id: stableUUID(key),
        type: "AppOrFile",
        displayName: pwaApp?.name ?? (pwaKey ? pwaFallbackName(w) : null) ?? naiApp?.name ?? w.appName ??
          stableUUID(key),
        umid: w.umid ?? null,
        path: w.process.path?.toString() ?? "",
        pinned: false,
        preventPinning: w.preventPinning,
        appKey: pwaKey,
        relaunch: pwaApp
          ? {
            // The browser exe is only a fallback; activation and relaunch use
            // `appKey` through the provider (see launchItem).
            command: w.process.path?.toString() ?? "",
            args: null,
            workingDir: null,
            icon: regIcon ?? w.relaunch?.icon ?? null,
          }
          : naiApp?.path
          ? {
            command: naiApp!.path!,
            args: null,
            workingDir: null,
            // the registry icon gives a valid tile for exotic workers like
            // soffice.bin whose own exe carries no usable icon
            icon: regIcon ?? w.relaunch?.icon ?? null,
          }
          : w.relaunch ?? null,
      });
    }

    if (itemsToRemove.size === 0 && newItems.length === 0 && !relabeled && syncedItems.size === 0) return;

    const filteredItems = state.items
      .filter((item) => item.type !== "AppOrFile" || !itemsToRemove.has(item))
      .map((item) => (item.type === "AppOrFile" ? (syncedItems.get(item.id) ?? item) : item));
    const separatorRightIdx = filteredItems.findIndex((i) => i.id === HARDCODED_SEPARATOR_RIGHT.id);
    // Id-dedup on the write path: the same app/window can transiently yield two
    // slots with an equal `stableUUID` id across reconciliation runs. A duplicate
    // id in the store reaches the dock render and throws Svelte's
    // `each_key_duplicate`, stalling the dock while switching windows. Keep the
    // first occurrence of each id (order preserved) so the store stays clean.
    const merged = [
      ...filteredItems.slice(0, separatorRightIdx),
      ...newItems,
      ...filteredItems.slice(separatorRightIdx),
    ];
    const uniqueIds = new Set<string>();
    const uniqueMerged: typeof merged = [];
    for (const item of merged) {
      if (uniqueIds.has(item.id)) continue;
      uniqueIds.add(item.id);
      uniqueMerged.push(item);
    }
    _dockState = {
      ...state,
      items: uniqueMerged,
    };
  });
});
