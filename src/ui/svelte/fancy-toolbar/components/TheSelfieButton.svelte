<script lang="ts">
  import { onMount } from "svelte";
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import {
    Alignment,
    FancyToolbarSide,
    type ContextMenu,
    type ContextMenuItem,
  } from "@seelen-ui/lib/types";
  import { t } from "../i18n/index.ts";
  import { settingsState } from "../state/settings.svelte.ts";
  import { theselfieState } from "../state/theselfie.svelte.ts";
  import {
    type TheSelfieAction,
    theselfieStatusKind,
    theselfieTooltip,
  } from "../domain/theselfie.ts";
  import { THESELFIE_ICON_DATA_URI } from "../domain/theselfie-icon.ts";

  onMount(() => {
    void theselfieState.init();
  });

  const menuEvent = `theselfie-menu::${crypto.randomUUID()}`;
  const menuIdentifier = crypto.randomUUID();

  $effect(() => {
    let unlisten: (() => void) | undefined;
    Widget.self.webview
      .listen(menuEvent, ({ payload }) => {
        const { key } = (payload ?? {}) as { key?: string };
        if (!key?.startsWith("action:")) return;
        const action = key.slice("action:".length) as TheSelfieAction;
        void theselfieState.trigger(action);
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => unlisten?.();
  });

  const statusKind = $derived(theselfieStatusKind(theselfieState.state));
  const tooltip = $derived(
    theselfieState.lastError
      ? `${theselfieTooltip(theselfieState.state)} (${theselfieState.lastError})`
      : theselfieTooltip(theselfieState.state),
  );

  function openPrimaryUi(e: MouseEvent) {
    e.stopPropagation();
    void theselfieState.trigger("open");
  }

  function openMenu(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    void theselfieState.refresh();
    const s = theselfieState.state;
    const alignY =
      settingsState.position === FancyToolbarSide.Bottom ? Alignment.End : Alignment.Start;

    const items: ContextMenuItem[] = [
      {
        type: "Item",
        key: "action:capture-rect",
        label: $t("theselfie.capture_rect"),
        icon: "TbFocus2",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "action:take-selfie",
        label: $t("theselfie.take_selfie"),
        icon: "TbCamera",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "action:save-viral",
        label: $t("theselfie.save_viral"),
        icon: "TbMovie",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "action:toggle-viral",
        label: s.rollingBufferActive
          ? $t("theselfie.stop_viral")
          : $t("theselfie.toggle_viral"),
        icon: "TbPlayerRecord",
        checked: s.rollingBufferActive,
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "action:controller",
        label: $t("theselfie.controller"),
        icon: "TbKeyboard",
        callbackEvent: menuEvent,
      },
      { type: "Separator" },
    ];

    if (s.lastFileExists && s.lastFileName) {
      items.push({
        type: "Item",
        key: "action:open-last",
        label: `${$t("theselfie.open_last")}: ${s.lastFileName}`,
        icon: "TbPhoto",
        callbackEvent: menuEvent,
      });
    }

    items.push({
      type: "Item",
      key: "action:open",
      label: $t("theselfie.open_app"),
      icon: "TbSettings",
      callbackEvent: menuEvent,
    });

    if (s.installed && !s.running) {
      items.push({
        type: "Item",
        key: "action:start-tray",
        label: $t("theselfie.start_tray"),
        icon: "TbPlayerPlay",
        callbackEvent: menuEvent,
      });
    }

    const menu: ContextMenu = { identifier: menuIdentifier, items };
    invoke(SeelenCommand.TriggerContextMenu, {
      menu: { ...menu, alignX: Alignment.Center, alignY },
      forwardTo: null,
    });
  }
</script>

{#if theselfieState.state.installed}
  <button
    type="button"
    class="ft-item-button ts-btn"
    data-status={statusKind}
    title={tooltip}
    aria-label={$t("theselfie.title")}
    onclick={openPrimaryUi}
    oncontextmenu={openMenu}
  >
    <img
      class="ts-icon"
      src={THESELFIE_ICON_DATA_URI}
      alt=""
      draggable="false"
    />
    {#if statusKind === "recording"}
      <span class="ts-rec">{$t("theselfie.rec")}</span>
    {/if}
    <span class="ts-dot" aria-hidden="true"></span>
  </button>
{/if}

<style>
  .ts-btn {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    padding: 0 2px;
    min-width: var(--config-item-size, 24px);
    height: var(--config-item-size, 24px);
  }

  .ts-icon {
    width: var(--config-item-size, 24px);
    height: var(--config-item-size, 24px);
    border-radius: 5px;
    object-fit: contain;
    flex: 0 0 auto;
  }

  .ts-rec {
    font-size: 9.5px;
    font-weight: 700;
    letter-spacing: 0.04em;
    color: #ff6b72;
    line-height: 1;
  }

  .ts-dot {
    position: absolute;
    right: 1px;
    bottom: 1px;
    width: 6px;
    height: 6px;
    border-radius: 999px;
    border: 1px solid rgba(12, 14, 18, 0.85);
    background: rgba(154, 164, 181, 0.55);
  }

  .ts-btn[data-status="ready"] .ts-dot {
    background: #3cd070;
  }

  .ts-btn[data-status="recording"] .ts-dot {
    background: #ff4d57;
    box-shadow: 0 0 6px rgba(255, 77, 87, 0.85);
    animation: ts-pulse 1.2s ease-in-out infinite;
  }

  .ts-btn[data-status="stopped"] .ts-dot {
    background: #e6a23c;
  }

  @keyframes ts-pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.45;
    }
  }
</style>
