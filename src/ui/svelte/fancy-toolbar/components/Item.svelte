<script lang="ts">
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import {
    Alignment,
    FancyToolbarSide,
    type ContextMenu,
    type ContextMenuItem,
    type ToolbarItem,
    type WidgetId,
  } from "@seelen-ui/lib/types";
  import type { createSortable } from "@dnd-kit/svelte/sortable";
  import { t } from "../i18n/index.ts";
  import { evalActionSanboxed, triggerWidget } from "../actionEvaluator.ts";
  import { evalComponentSandboxed } from "../evaluatedComponents.ts";
  import { isCuratedPluginId, isCuratedToolbarItem, toolbarActions } from "../state/items.svelte.ts";
  import { settingsState } from "../state/settings.svelte.ts";
  import { styleToString } from "../utils.ts";
  import EvaluatedComponents from "../EvaluatedComponents.svelte";
import { createRemoteDataResolver } from "../remoteData.svelte.ts";
import { resolveScopes } from "libs/ui/svelte/utils/scopes.svelte.ts";
import {
  compileSandboxed,
  createCanvasSandbox,
  evalSanboxed,
  evalToStr,
  getSystemTokens,
  getThemeTokens,
} from "libs/ui/svelte/utils/sandbox.ts";
import { prefersDarkColorScheme } from "libs/ui/svelte/runes/DarkMode.svelte.ts";
import { CssHandled } from "libs/ui/svelte/utils/animations.ts";
  import SystemTrayToolbarItem from "./SystemTrayToolbarItem.svelte";
  import SeelenLauncherToolbarItem from "./SeelenLauncherToolbarItem.svelte";
  import KeyboardSelectorButton from "./KeyboardSelectorButton.svelte";
  import LatticeWidgetHost from "./LatticeWidgetHost.svelte";
  import TheSelfieButton from "./TheSelfieButton.svelte";
  import { toolbarTicker } from "../state/toolbarTicker.ts";

interface Props {
    module: ToolbarItem;
    sortable?: ReturnType<typeof createSortable> | null;
    pluginId?: string;
    placement: string;
  }

  let { module: self, sortable = null, pluginId, placement }: Props = $props();

  const noopAttach = () => {};
  const isSystemTrayCluster = $derived(pluginId === "@seelen/tb-system-tray");
  const isSeelenLauncher = $derived(pluginId === "@seelen/tb-seelen-launcher");
  const isTickerTextItem = $derived(
    pluginId === "@default/focused-app-title" || pluginId === "@default/focused-app",
  );

  function registerItemTicker(node: HTMLElement) {
    const contentEl = node.querySelector<HTMLElement>(".ft-item-ticker-content");
    if (!contentEl) return;
    const handle = toolbarTicker.register(node, contentEl);
    const pause = () => handle.setPaused(true);
    const resume = () => handle.setPaused(false);
    node.addEventListener("pointerenter", pause);
    node.addEventListener("pointerleave", resume);
    node.addEventListener("focusin", pause);
    node.addEventListener("focusout", resume);
    return () => {
      node.removeEventListener("pointerenter", pause);
      node.removeEventListener("pointerleave", resume);
      node.removeEventListener("focusin", pause);
      node.removeEventListener("focusout", resume);
      handle.unregister();
    };
  }
  // Built-in toolbar components are whitelisted by plugin id (a plugin payload
  // cannot describe native Svelte components).
  const isKeyboardSelector = $derived(pluginId === "@seelen/tb-keyboard-selector");
  const isTheSelfie = $derived(pluginId === "@seelen/tb-theselfie");
  // The NAI Lattice toolbar item is a native composable widget host: the icon
  // anchor stays, and the chips are driven by the shared Lattice data plane.
  // A plugin payload still cannot describe a native component.
  const isLatticeWidgetHost = $derived(pluginId === "@default/nai-lattice");

  // ── Context menu listener ────────────────────────────────────────────────

  const menuIdentifier = crypto.randomUUID();
  const callbackEvent = $derived(`context-menu::${self.id.replace("@", "")}`);

  $effect(() => {
    let unlistenContextMenu: (() => void) | undefined;

    Widget.self.webview
      .listen(callbackEvent, ({ payload }) => {
        const { key } = (payload ?? {}) as { key?: string };
        if (!key) return;
        if (key === "activate") {
          handleClick();
        } else if (key === "nai-settings") {
          void invoke(SeelenCommand.TriggerWidget, {
            payload: { id: "@seelen/settings" as WidgetId },
          });
        } else if (key === "notifications-clear") {
          void invoke(SeelenCommand.NotificationsCloseAll);
        } else if (key.startsWith("ms-settings:")) {
          void invoke(SeelenCommand.OpenFile, { path: key });
        } else if (key === "remove") {
          if (!isCuratedPluginId(pluginId) && !isCuratedToolbarItem(self as any)) {
            toolbarActions.removeItem(self.id);
          }
        }
      })
      .then((fn) => {
        unlistenContextMenu = fn;
      });

    return () => {
      unlistenContextMenu?.();
    };
  });

  // ── Scope computation ────────────────────────────────────────────────────

  let userSourceName = $derived.by(() => {
    const allByWidget = settingsState.allByWidget;
    const userMenuConfig = allByWidget["@seelen/user-menu" as WidgetId];
    return userMenuConfig?.displayNameSource as string;
  });

  let fetchedData = createRemoteDataResolver(() => self.remoteData ?? {});

  const _scopeResult = $derived(resolveScopes(self.scopes, { userSourceName }));
  const fetching = $derived(_scopeResult.fetching);
  const scope = $derived.by(() => ({
    ..._scopeResult.data,
    ...fetchedData,
    self: { placement },
    position: settingsState.position,
    toolbar: { position: settingsState.position },
    t: (...args: [string, Record<string, string>]) => $t(...args),
  }));

  // ── Sandboxed code evaluation ────────────────────────────────────────────

  const sandbox = createCanvasSandbox();
  let canvas = $state<HTMLCanvasElement | null>(null);

  const contentExec = $derived(compileSandboxed(sandbox, self.template));
  const renderExec = $derived(compileSandboxed(sandbox, self.render));
  const tooltipExec = $derived(compileSandboxed(sandbox, self.tooltip));
  const badgeExec = $derived(compileSandboxed(sandbox, self.badge));

  const onClickExec = $derived(compileSandboxed(sandbox, self.onClick));
  const onWheelUpExec = $derived(compileSandboxed(sandbox, self.onWheelUp));
  const onWheelDownExec = $derived(compileSandboxed(sandbox, self.onWheelDown));

  const content = $derived(self.render ? null : evalComponentSandboxed(contentExec, scope));
  const tooltip = $derived(evalToStr(evalComponentSandboxed(tooltipExec, scope)));
  const badge = $derived(evalToStr(evalComponentSandboxed(badgeExec, scope)));

  const canvasWidth = $derived(
    self.canvasSize ? `${self.canvasSize}px` : "var(--config-item-size)",
  );

  // ── Others derives ───────────────────────────────────────────────────────

  const alignY = $derived(
    settingsState.position === FancyToolbarSide.Bottom ? Alignment.End : Alignment.Start,
  );

  const itemStyle = $derived(
    styleToString({
      ...self.style,
      ...(sortable?.isDragging ? { opacity: 0.2 } : {}),
    }),
  );

  // ── Event handlers ───────────────────────────────────────────────────────

  function handleClick() {
    evalActionSanboxed(onClickExec, {
      ...scope,
      trigger: (widgetId: WidgetId) => triggerWidget(widgetId, self.id),
    });
  }

  function handleContextMenu(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();

    const curated = isCuratedPluginId(pluginId) || isCuratedToolbarItem(self as any);
    const items: ContextMenuItem[] = [];

    if (pluginId === "@seelen/tb-network-popup") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_network"), icon: "TbWifi", callbackEvent },
        { type: "Item", key: "ms-settings:network", label: $t("toolbar_menus.win_network_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (pluginId === "@seelen/tb-bluetooth-popup") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_bluetooth"), icon: "TbBluetooth", callbackEvent },
        { type: "Item", key: "ms-settings:bluetooth", label: $t("toolbar_menus.win_bluetooth_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (pluginId === "@seelen/tb-media-popup") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_media"), icon: "TbVolume", callbackEvent },
        { type: "Item", key: "ms-settings:sound", label: $t("toolbar_menus.win_sound_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (pluginId === "@seelen/tb-notifications") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_notifications"), icon: "TbBell", callbackEvent },
        { type: "Item", key: "notifications-clear", label: $t("toolbar_menus.clear_notifications"), icon: "TbBellOff", callbackEvent },
        { type: "Separator" },
        { type: "Item", key: "ms-settings:notifications", label: $t("toolbar_menus.win_notification_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (pluginId === "@seelen/tb-calendar-popup") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_calendar"), icon: "TbCalendar", callbackEvent },
        { type: "Item", key: "ms-settings:dateandtime", label: $t("toolbar_menus.win_datetime_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (pluginId === "@seelen/tb-quick-settings") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_quick_settings"), icon: "TbAdjustments", callbackEvent },
        { type: "Item", key: "nai-settings", label: $t("toolbar_menus.open_settings"), icon: "TbSettings", callbackEvent },
        { type: "Item", key: "ms-settings:", label: $t("toolbar_menus.win_settings"), icon: "TbExternalLink", callbackEvent },
      );
    } else if (pluginId === "@default/power") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_power"), icon: "TbPower", callbackEvent },
        { type: "Item", key: "ms-settings:powersleep", label: $t("toolbar_menus.win_power_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (pluginId === "@seelen/tb-user-menu") {
      items.push(
        { type: "Item", key: "activate", label: $t("toolbar_menus.open_user_menu"), icon: "TbUser", callbackEvent },
        { type: "Item", key: "nai-settings", label: $t("toolbar_menus.open_settings"), icon: "TbSettings", callbackEvent },
      );
    } else if (curated) {
      if (self.onClick) {
        items.push({
          type: "Item",
          key: "activate",
          label: $t("toolbar_menus.open_module"),
          callbackEvent,
        });
      }
      items.push({
        type: "Item",
        key: "nai-settings",
        label: $t("toolbar_menus.open_settings"),
        icon: "TbSettings",
        callbackEvent,
      });
    } else {
      if (self.onClick) {
        items.push(
          { type: "Item", key: "activate", label: $t("toolbar_menus.open_module"), callbackEvent },
          { type: "Separator" },
        );
      }
      items.push({
        type: "Item",
        key: "remove",
        label: $t("context_menu.remove"),
        icon: "CgExtensionRemove",
        callbackEvent,
      });
    }

    if (items.length === 0) return;

    const menu: ContextMenu = {
      identifier: menuIdentifier,
      items,
    };
    invoke(SeelenCommand.TriggerContextMenu, {
      menu: { ...menu, alignX: Alignment.Center, alignY: alignY },
      forwardTo: null,
    });
  }

  function handleWheel(e: WheelEvent) {
    evalActionSanboxed(e.deltaY < 0 ? onWheelUpExec : onWheelDownExec, {
      ...scope,
      trigger: (widgetId: WidgetId) => triggerWidget(widgetId, self.id),
    });
  }

  $effect(() => {
    if (!self.render || !renderExec || !canvas) return;

    canvas.width = canvas.clientWidth * window.devicePixelRatio;
    canvas.height = canvas.clientHeight * window.devicePixelRatio;

    const computed = getComputedStyle(canvas);
    evalSanboxed(renderExec, {
      ...scope,
      isDarkMode: prefersDarkColorScheme.value,
      systemTokens: getSystemTokens(computed),
      themeTokens: getThemeTokens(computed),
      canvas: {
        getContext: (contextId: string) => canvas!.getContext(contextId),
        width: canvas.width,
        height: canvas.height,
      },
    });
  });
</script>

{#if isSystemTrayCluster}
  <div
    id={self.id}
    {@attach sortable?.attach ?? noopAttach}
    data-plugin-id={pluginId}
    data-dragging={sortable?.isDragging}
    style={itemStyle}
    class="ft-bar-item ft-bar-item-tray"
    transition:CssHandled|global={{
      enabled() {
        return !!sortable && !sortable.isDragging;
      },
    }}
  >
    <SystemTrayToolbarItem />
  </div>
{:else if isSeelenLauncher}
  <div
    id={self.id}
    {@attach sortable?.attach ?? noopAttach}
    data-plugin-id={pluginId}
    data-dragging={sortable?.isDragging}
    style={itemStyle}
    class="ft-bar-item ft-bar-item-tray"
    transition:CssHandled|global={{
      enabled() {
        return !!sortable && !sortable.isDragging;
      },
    }}
  >
    <SeelenLauncherToolbarItem />
  </div>
{:else if isLatticeWidgetHost}
  <div
    id={self.id}
    {@attach sortable?.attach ?? noopAttach}
    data-plugin-id={pluginId}
    data-dragging={sortable?.isDragging}
    style={itemStyle}
    class="ft-bar-item ft-bar-item-lattice"
    transition:CssHandled|global={{
      enabled() {
        return !!sortable && !sortable.isDragging;
      },
    }}
  >
    <LatticeWidgetHost />
  </div>
{:else if isTheSelfie}
  <div
    id={self.id}
    {@attach sortable?.attach ?? noopAttach}
    data-plugin-id={pluginId}
    data-dragging={sortable?.isDragging}
    style={itemStyle}
    class="ft-bar-item ft-bar-item-theselfie"
    transition:CssHandled|global={{
      enabled() {
        return !!sortable && !sortable.isDragging;
      },
    }}
  >
    <TheSelfieButton />
  </div>
{:else if isKeyboardSelector}
  <div
    id={self.id}
    role="group"
    {@attach sortable?.attach ?? noopAttach}
    data-plugin-id={pluginId}
    data-dragging={sortable?.isDragging}
    style={itemStyle}
    class="ft-bar-item ft-bar-item-clickable"
    transition:CssHandled|global={{
      enabled() {
        return !!sortable && !sortable.isDragging;
      },
    }}
  >
    <KeyboardSelectorButton itemId={self.id} scopeData={_scopeResult.data} />
  </div>
{:else if !fetching && (content || self.render)}
  {#if self.id.startsWith("hardcoded-separator")}
    <div {@attach sortable?.attach ?? noopAttach} class="ft-bar-separator"></div>
  {:else}
    <div
      id={self.id}
      {@attach sortable?.attach ?? noopAttach}
      role="button"
      tabindex="0"
      data-plugin-id={pluginId}
      data-dragging={sortable?.isDragging}
      data-tooltip={tooltip}
      data-tooltip-align-x="Center"
      data-tooltip-align-y={alignY}
      style={itemStyle}
      class="ft-bar-item"
      class:ft-bar-item-clickable={!!self.onClick}
      onclick={handleClick}
      onwheel={self.onWheelUp || self.onWheelDown ? handleWheel : undefined}
      oncontextmenu={handleContextMenu}
      onkeypress={() => {}}
      transition:CssHandled|global={{
        enabled() {
          return !!sortable && !sortable.isDragging;
        },
      }}
    >
      <div class="ft-bar-item-content">
        {#if self.render}
          <canvas bind:this={canvas} class="ft-bar-item-canvas" style:width={canvasWidth}></canvas>
        {:else if isTickerTextItem}
          <div class="ft-item-ticker-viewport" {@attach registerItemTicker}>
            <div class="ft-item-ticker-content">
              <EvaluatedComponents {content} />
            </div>
          </div>
        {:else}
          <EvaluatedComponents {content} />
        {/if}
      </div>

      {#if badge}
        <div class="ft-bar-item-badge" transition:CssHandled>{badge}</div>
      {/if}
    </div>
  {/if}
{/if}

<style>
  .ft-bar-item-canvas {
    display: block;
    height: var(--config-item-size);
  }
</style>
