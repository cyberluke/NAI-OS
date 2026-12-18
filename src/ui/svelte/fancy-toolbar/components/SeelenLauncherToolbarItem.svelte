<script lang="ts">
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import {
    Alignment,
    FancyToolbarSide,
    type ContextMenu,
    type ContextMenuItem,
    type WidgetId,
  } from "@seelen-ui/lib/types";
  import { settingsState } from "../state/settings.svelte.ts";
  import { t } from "../i18n/index.ts";

  const menuEvent = `launcher-menu::${crypto.randomUUID()}`;
  const menuIdentifier = `launcher::${crypto.randomUUID()}`;

  $effect(() => {
    let unlisten: (() => void) | undefined;
    Widget.self.webview
      .listen(menuEvent, ({ payload }) => {
        const { key } = (payload ?? {}) as { key?: string };
        if (key === "launcher") {
          void invoke(SeelenCommand.ShowStartMenu);
        } else if (key === "store") {
          void invoke(SeelenCommand.TriggerWidget, {
            payload: {
              id: "@seelen/settings" as WidgetId,
              customArgs: { route: "/store" },
            },
          });
        } else if (key === "agent") {
          void invoke(SeelenCommand.TriggerWidget, {
            payload: {
              id: "@seelen/settings" as WidgetId,
              customArgs: { route: "/agent" },
            },
          });
        } else if (key === "updates") {
          void invoke(SeelenCommand.CheckForUpdates);
        } else if (key === "settings") {
          void invoke(SeelenCommand.TriggerWidget, {
            payload: { id: "@seelen/settings" as WidgetId },
          });
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => unlisten?.();
  });

  function launchPrimaryUi(e: Event): void {
    e.stopPropagation();
    void invoke(SeelenCommand.TriggerWidget, {
      payload: { id: "@seelen/settings" as WidgetId },
    });
  }

  function openMenu(e: MouseEvent): void {
    e.preventDefault();
    e.stopPropagation();
    const alignY =
      settingsState.position === FancyToolbarSide.Bottom ? Alignment.End : Alignment.Start;
    const items: ContextMenuItem[] = [
      {
        type: "Item",
        key: "launcher",
        label: $t("toolbar_menus.open_launcher"),
        icon: "PiRocketLaunch",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "store",
        label: $t("toolbar_menus.open_store"),
        icon: "PiShoppingBag",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "agent",
        label: $t("lattice.open_lusi_studio"),
        icon: "PiCpuBold",
        callbackEvent: menuEvent,
      },
      { type: "Separator" },
      {
        type: "Item",
        key: "updates",
        label: $t("updates.check_now"),
        icon: "TbRefresh",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "settings",
        label: $t("toolbar_menus.open_settings"),
        icon: "TbSettings",
        callbackEvent: menuEvent,
      },
    ];
    const menu: ContextMenu = { identifier: menuIdentifier, items };
    void invoke(SeelenCommand.TriggerContextMenu, {
      menu: { ...menu, alignX: Alignment.Center, alignY },
      forwardTo: null,
    });
  }
</script>

<div
  class="ft-bar-tray-overflow"
  id="@seelen/tb-seelen-launcher"
  role="button"
  tabindex="0"
  data-plugin-id="@seelen/tb-seelen-launcher"
  data-tooltip={$t("toolbar_menus.open_settings")}
  data-tooltip-align-x="Center"
  data-tooltip-align-y={settingsState.tooltipAlignY}
  onclick={launchPrimaryUi}
  oncontextmenu={openMenu}
  onkeypress={(e) => {
    if (e.key === "Enter" || e.key === " ") launchPrimaryUi(e);
  }}
>
  <img
    class="ft-candy-icon sl-candy-launcher"
    src="/svelte/fancy-toolbar/candy/applications-all.svg"
    alt="NAI OS"
    draggable="false"
  />
</div>

<style>
  .sl-candy-launcher {
    width: calc(var(--config-item-size) * 0.88);
    height: calc(var(--config-item-size) * 0.88);
  }
</style>
