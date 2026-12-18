// @ts-nocheck — Deno test file (uses Deno.test and @std/assert)
import { assertEquals } from "@std/assert";
import type { PluginId, WegItem, WegItems } from "@seelen-ui/lib/types";
import {
  ensureCoreDockPlugins,
  pruneUninstalledDockPlugins,
  SHOW_DESKTOP_PLUGIN_ID,
  START_MENU_PLUGIN_ID,
  TRASH_BIN_PLUGIN_ID,
} from "./dockPlugins.ts";

Deno.test("pruneUninstalledDockPlugins: never prunes when plugin registry is empty during hot-reload", () => {
  const items: WegItem[] = [
    { id: "1", type: "Plugin", plugin: START_MENU_PLUGIN_ID },
    { id: "2", type: "Plugin", plugin: SHOW_DESKTOP_PLUGIN_ID },
    { id: "3", type: "Plugin", plugin: "@custom/foo" as PluginId },
  ];
  const res = pruneUninstalledDockPlugins(items, new Set());
  assertEquals(res.changed, false);
  assertEquals(res.items.length, 3);
});

Deno.test("pruneUninstalledDockPlugins: preserves core Dock plugins even if transiently missing from registry", () => {
  const items: WegItem[] = [
    { id: "1", type: "Plugin", plugin: START_MENU_PLUGIN_ID },
    { id: "2", type: "Plugin", plugin: TRASH_BIN_PLUGIN_ID },
    { id: "3", type: "Plugin", plugin: "@custom/removed" as PluginId },
  ];
  const res = pruneUninstalledDockPlugins(items, new Set(["@custom/other"]));
  assertEquals(res.changed, true);
  assertEquals(
    res.items.map((i) => (i.type === "Plugin" ? i.plugin : i.type)),
    [START_MENU_PLUGIN_ID, TRASH_BIN_PLUGIN_ID],
  );
});

Deno.test("ensureCoreDockPlugins: self-heals wiped left: [] and restores NAI launcher logo & plugins", () => {
  const wiped: WegItems = {
    isReorderDisabled: false,
    left: [],
    center: [],
    right: [{ id: "m1", type: "Media" }],
  };
  let seq = 0;
  const { state, healed } = ensureCoreDockPlugins(wiped, () => `id-${++seq}`);
  assertEquals(healed, true);
  assertEquals(
    state.left.map((i) => (i.type === "Plugin" ? i.plugin : i.type)),
    [START_MENU_PLUGIN_ID, SHOW_DESKTOP_PLUGIN_ID],
  );
  assertEquals(
    state.right.map((i) => (i.type === "Plugin" ? i.plugin : i.type)),
    [TRASH_BIN_PLUGIN_ID, "Media"],
  );
});

Deno.test("ensureCoreDockPlugins: leaves healthy state untouched", () => {
  const ok: WegItems = {
    isReorderDisabled: false,
    left: [{ id: "s1", type: "Plugin", plugin: START_MENU_PLUGIN_ID }],
    center: [],
    right: [{ id: "m1", type: "Media" }],
  };
  const { state, healed } = ensureCoreDockPlugins(ok);
  assertEquals(healed, false);
  assertEquals(state, ok);
});
