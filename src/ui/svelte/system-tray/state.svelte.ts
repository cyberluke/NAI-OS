import { invoke, SeelenCommand, SeelenEvent, Settings, subscribe } from "@seelen-ui/lib";
import { TrayOfflineMode } from "@seelen-ui/lib/types";
import type { FancyToolbarSettings, SysTrayIcon, SystrayIconAction, TrayPinState } from "@seelen-ui/lib/types";
import { persistentRune } from "libs/ui/svelte/utils";

export interface ResolvedTrayIcon {
  raw: SysTrayIcon;
  logicalId: string;
  pinnedOrder: number;
  tooltip: string;
}

interface TrayStore {
  icons: SysTrayIcon[];
  pinned: string[];
  settings: FancyToolbarSettings | null;
  ready: boolean;
}

const store = $state<TrayStore>({
  icons: [],
  pinned: [],
  settings: null,
  ready: false,
});

function applySettings(s: FancyToolbarSettings | undefined | null): void {
  store.settings = s ?? null;
  store.pinned = s?.tray?.pinned ? [...s.tray.pinned] : [];
}

async function seed(): Promise<void> {
  const [icons, settings] = await Promise.all([
    invoke(SeelenCommand.GetSystemTrayIcons),
    Settings.getAsync(),
  ]);
  store.icons = icons;
  applySettings(settings.byWidget["@seelen/fancy-toolbar"]);
  store.ready = true;
}

// Register event listeners BEFORE initial fetch so updates during startup are never dropped.
subscribe(SeelenEvent.SystemTrayChanged, (e) => {
  store.icons = e.payload;
});
Settings.onChange((s) => applySettings(s.byWidget?.["@seelen/fancy-toolbar"]));

await seed();

// ── Drag order (persisted across restarts) ──────────────────────────────────

const GUIDS_TO_IGNORE = [
  "7820ae73-23e3-4229-82c1-e41cb67d5b9c", // speaker volume icon
  "7820ae74-23e3-4229-82c1-e41cb67d5b9c", // network icon
  "7820ae75-23e3-4229-82c1-e41cb67d5b9c", // battery icon
];

// The user-chosen order, as a list of icon keys. Icons not in the list keep
// the order given by the system and go after the sorted ones.
const iconsOrder = await persistentRune<string[]>("icons_order", []);

export interface KeyedTrayIcon {
  key: string;
  icon: SysTrayIcon;
}

// `logical_id` is stable across restarts (guid > exe|uid > exe|tooltip >
// fallback, never the window handle), so it is the natural drag-order key.
// A uid only has to be unique per window, so two instances of the same app
// can produce the same key; repeated keys get a counter, in system order.
function keyedIcons(icons: SysTrayIcon[]): KeyedTrayIcon[] {
  const seen = new Map<string, number>();
  return icons.map((icon) => {
    const base = icon.logicalId;
    const count = (seen.get(base) ?? 0) + 1;
    seen.set(base, count);
    return { key: count === 1 ? base : `${base}#${count}`, icon };
  });
}

export function sortIcons(icons: KeyedTrayIcon[], order: string[]): KeyedTrayIcon[] {
  const position = new Map(order.map((key, idx) => [key, idx]));
  return icons
    .map((item, idx) => ({ item, idx, pos: position.get(item.key) }))
    .sort((a, b) => (a.pos ?? Infinity) - (b.pos ?? Infinity) || a.idx - b.idx)
    .map(({ item }) => item);
}

// Writes the new order of the visible icons into the slots they already had in
// the saved order, so icons of apps that are not running keep their position.
// Visible icons that were never saved go at the end.
export function mergeOrder(saved: string[], visible: string[]): string[] {
  const visibleSet = new Set(visible);
  const pending = [...visible];
  const merged = saved.map((key) => (visibleSet.has(key) ? pending.shift()! : key));
  return [...merged, ...pending];
}

// ── Derived helpers ─────────────────────────────────────────────────────────

function _resolveOne(icon: SysTrayIcon, order: number): ResolvedTrayIcon {
  return {
    raw: icon,
    logicalId: icon.logicalId,
    pinnedOrder: order,
    tooltip: icon.tooltip?.trim() ||
      icon.applicationDisplayName ||
      icon.processName ||
      "",
  };
}

const _resolvedPinned = $derived.by((): ResolvedTrayIcon[] => {
  const byLogical = new Map<string, SysTrayIcon>();
  for (const icon of store.icons) {
    if (icon.isVisible) byLogical.set(icon.logicalId, icon);
  }
  const offlineMode = store.settings?.tray?.offlinePinned;
  const result: ResolvedTrayIcon[] = [];
  for (let i = 0; i < store.pinned.length; i++) {
    const key = store.pinned[i]!;
    const hit = byLogical.get(key);
    if (hit) {
      result.push(_resolveOne(hit, i));
      continue;
    }
    if (offlineMode === TrayOfflineMode.Disabled) {
      const now = Date.now();
      result.push({
        raw: {
          stableId: { HandleUid: [0, now] },
          logicalId: key,
          uid: null,
          windowHandle: null,
          guid: null,
          tooltip: key,
          iconHandle: null,
          iconPath: null,
          iconImageHash: null,
          callbackMessage: null,
          version: null,
          isVisible: false,
          processId: null,
          processPath: null,
          processName: null,
          appUserModelId: null,
          applicationDisplayName: null,
        } as unknown as SysTrayIcon,
        logicalId: key,
        pinnedOrder: i,
        tooltip: key,
      });
    }
  }
  return result;
});

const _overflowIcons = $derived.by((): SysTrayIcon[] => store.icons.filter((i) => i.isVisible));

const _pinnedSet = $derived.by(() => new Set(store.pinned));

const _trayItems = $derived.by((): KeyedTrayIcon[] => {
  const visible = store.icons.filter(
    (i) => i.isVisible && (!i.guid || !GUIDS_TO_IGNORE.includes(i.guid)),
  );
  return sortIcons(keyedIcons(visible), iconsOrder.value);
});

/// Function-return exports are stable for module-level use with Svelte runes.
export function resolvedPinned(): ResolvedTrayIcon[] {
  return _resolvedPinned;
}

export function overflowIcons(): SysTrayIcon[] {
  return _overflowIcons;
}

export function pinnedSet(): Set<string> {
  return _pinnedSet;
}

export function trayItems(): KeyedTrayIcon[] {
  return _trayItems;
}

// ── Actions ────────────────────────────────────────────────────────────────

export async function togglePin(logicalId: string): Promise<void> {
  if (!logicalId) return;
  if (store.pinned.includes(logicalId)) {
    await invoke(SeelenCommand.UnpinTrayIcon, { logicalId });
  } else {
    await invoke(SeelenCommand.PinTrayIcon, { logicalId });
  }
}

export async function setPinnedOrder(order: string[]): Promise<void> {
  await invoke(SeelenCommand.SetTrayPinOrder, { order });
}

export async function sendAction(
  logicalId: string,
  action: SystrayIconAction,
): Promise<void> {
  await invoke(SeelenCommand.SendTrayAction, { logicalId, action });
}

export function moveTrayItem(sourceKey: string, targetKey: string): void {
  const keys = _trayItems.map((item) => item.key);
  const from = keys.indexOf(sourceKey);
  const to = keys.indexOf(targetKey);
  if (from === -1 || to === -1) {
    return;
  }
  keys.splice(to, 0, keys.splice(from, 1)[0]!);
  iconsOrder.value = mergeOrder(iconsOrder.value, keys);
}

export { store as trayStore };
export type { TrayPinState };
