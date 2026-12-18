import type { PluginId, WegItem, WegItems } from "@seelen-ui/lib/types";

export const START_MENU_PLUGIN_ID = "@default/weg-start-menu" as PluginId;
export const SHOW_DESKTOP_PLUGIN_ID = "@default/weg-show-desktop" as PluginId;
export const TRASH_BIN_PLUGIN_ID = "@default/weg-trash-bin" as PluginId;

/**
 * Built-in Dock plugins shipped with the shell itself. Transient reloads of
 * ResourceManager (e.g. during split-package hot-updates) briefly empty or
 * refresh the plugin registry; these core triggers must NEVER be pruned from
 * persisted Dock state by a transient reload event.
 */
export const CORE_DOCK_PLUGINS: ReadonlySet<string> = new Set([
  START_MENU_PLUGIN_ID,
  SHOW_DESKTOP_PLUGIN_ID,
  TRASH_BIN_PLUGIN_ID,
  "@default/weg-power",
]);

/**
 * Self-heals Dock state if a prior hot-reload race wiped out `left` and
 * stripped the NAI Start/Launcher button (`@default/weg-start-menu`).
 * Returns `{ state, healed }` so callers can persist the recovery once.
 */
export function ensureCoreDockPlugins(
  state: WegItems,
  makeId: () => string = () => crypto.randomUUID(),
): { state: WegItems; healed: boolean } {
  const all = [...state.left, ...state.center, ...state.right];
  const hasStartMenu = all.some(
    (item) => item.type === "Plugin" && item.plugin === START_MENU_PLUGIN_ID,
  );
  if (hasStartMenu) {
    return { state, healed: false };
  }

  // Only self-heal when the left slot itself was emptied (signature of the
  // hot-reload plugin-pruning bug), or when NO plugin items remain anywhere
  // in left/right.
  const hasAnyPlugin = all.some((item) => item.type === "Plugin");
  if (state.left.length > 0 && hasAnyPlugin) {
    return { state, healed: false };
  }

  const nextLeft: WegItem[] = [
    { id: makeId(), type: "Plugin", plugin: START_MENU_PLUGIN_ID },
    ...(all.some((item) => item.type === "Plugin" && item.plugin === SHOW_DESKTOP_PLUGIN_ID)
      ? []
      : [{ id: makeId(), type: "Plugin" as const, plugin: SHOW_DESKTOP_PLUGIN_ID }]),
    ...state.left,
  ];

  const hasTrash = all.some(
    (item) => item.type === "Plugin" && item.plugin === TRASH_BIN_PLUGIN_ID,
  );
  const nextRight: WegItem[] = hasTrash
    ? state.right
    : [{ id: makeId(), type: "Plugin", plugin: TRASH_BIN_PLUGIN_ID }, ...state.right];

  return {
    healed: true,
    state: {
      ...state,
      left: nextLeft,
      right: nextRight,
    },
  };
}

/**
 * Filters genuinely uninstalled third-party plugins out of Dock items while
 * NEVER pruning when the registry is empty (startup / hot-reload race) and
 * NEVER pruning core built-in Dock plugins.
 */
export function pruneUninstalledDockPlugins(
  items: WegItem[],
  availablePluginIds: ReadonlySet<string>,
): { items: WegItem[]; changed: boolean } {
  if (availablePluginIds.size === 0) {
    return { items, changed: false };
  }
  const hasStale = items.some(
    (item) =>
      item.type === "Plugin" &&
      !CORE_DOCK_PLUGINS.has(item.plugin) &&
      !availablePluginIds.has(item.plugin),
  );
  if (!hasStale) {
    return { items, changed: false };
  }
  return {
    changed: true,
    items: items.filter(
      (item) =>
        !(
          item.type === "Plugin" &&
          !CORE_DOCK_PLUGINS.has(item.plugin) &&
          !availablePluginIds.has(item.plugin)
        ),
    ),
  };
}
