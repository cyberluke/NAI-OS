<script lang="ts">
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import {
    Alignment,
    FancyToolbarSide,
    type ContextMenu,
    type ContextMenuItem,
    type WidgetId,
  } from "@seelen-ui/lib/types";
  import { triggerWidget } from "../actionEvaluator.ts";
  import { settingsState } from "../state/settings.svelte.ts";
  import { t } from "../i18n/index.ts";

  interface Props {
    itemId: string;
    scopeData: Record<string, unknown>;
  }

  let { itemId, scopeData }: Props = $props();

  const activeLang = $derived(
    (scopeData.activeLang as { name?: string; nativeName?: string; code?: string } | null | undefined) ?? null,
  );
  const activeKeyboard = $derived(
    (scopeData.activeKeyboard as { displayName?: string } | null | undefined) ?? null,
  );
  const activeLangPrefix = $derived(
    typeof scopeData.activeLangPrefix === "string" ? scopeData.activeLangPrefix : null,
  );
  const imeState = $derived(
    (scopeData.imeState as {
      open?: boolean;
      native?: boolean;
      fullShape?: boolean;
      katakana?: boolean;
      hanja?: boolean;
    } | null | undefined) ?? null,
  );

  const badgeLabel = $derived.by(() => {
    if (!activeLang) return "!?";
    const lang = activeLang.code || "";
    let imeChar: string | null = null;
    if (imeState) {
      if (lang.startsWith("ja")) {
        if (!imeState.open || (!imeState.native && !imeState.fullShape)) imeChar = "A";
        else if (!imeState.native && imeState.fullShape) imeChar = "Ａ";
        else if (imeState.native && !imeState.katakana) imeChar = "あ";
        else if (imeState.native && imeState.katakana && imeState.fullShape) imeChar = "ア";
        else if (imeState.native && imeState.katakana && !imeState.fullShape) imeChar = "ｱ";
      } else if (lang.startsWith("zh")) {
        imeChar = !imeState.open || !imeState.native ? "英" : "中";
      } else if (lang.startsWith("ko")) {
        if (!imeState.open || !imeState.native) imeChar = "A";
        else if (imeState.hanja) imeChar = "漢";
        else imeChar = "한";
      }
    }
    const prefix = (activeLangPrefix || lang.slice(0, 3) || "!?").toUpperCase();
    return imeChar ? `${imeChar}·${prefix}` : prefix;
  });

  const tooltip = $derived(
    `${activeLang?.name || "!?"} - ${activeKeyboard?.displayName || "!?"}`,
  );

  const menuEvent = `kbd-menu::${crypto.randomUUID()}`;
  const menuIdentifier = `kbd::${crypto.randomUUID()}`;

  $effect(() => {
    let unlisten: (() => void) | undefined;
    Widget.self.webview
      .listen(menuEvent, ({ payload }) => {
        const { key } = (payload ?? {}) as { key?: string };
        if (key === "popup") {
          triggerWidget("@seelen/keyboard-selector" as WidgetId, itemId);
        } else if (key === "win-settings") {
          void invoke(SeelenCommand.OpenFile, { path: "ms-settings:typing" });
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => unlisten?.();
  });

  function openMenu(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    const alignY =
      settingsState.position === FancyToolbarSide.Bottom ? Alignment.End : Alignment.Start;
    const items: ContextMenuItem[] = [
      {
        type: "Item",
        key: "popup",
        label: $t("toolbar_menus.open_keyboard"),
        icon: "TbKeyboard",
        callbackEvent: menuEvent,
      },
      {
        type: "Item",
        key: "win-settings",
        label: $t("toolbar_menus.win_keyboard_settings"),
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

<button
  type="button"
  class="kb-consolidated"
  onclick={(e) => {
    e.stopPropagation();
    triggerWidget("@seelen/keyboard-selector" as WidgetId, itemId);
  }}
  oncontextmenu={openMenu}
  data-tooltip={tooltip}
  data-tooltip-align-x="Center"
  data-tooltip-align-y={settingsState.tooltipAlignY}
  aria-label={tooltip}
>
  <img
    class="kb-candy-icon"
    src="/svelte/fancy-toolbar/candy/input-keyboard.svg"
    alt=""
    draggable="false"
  />
  <span class="kb-lang-badge">{badgeLabel}</span>
</button>

<style>
  .kb-consolidated {
    position: relative;
    display: inline-flex;
    align-items: flex-start;
    justify-content: center;
    width: calc(var(--config-item-size) * 1.15);
    height: var(--config-item-size);
    padding: 0;
    border: 0;
    background: transparent;
    color: inherit;
    cursor: pointer;
    overflow: visible;
  }

  .kb-candy-icon {
    width: calc(var(--config-item-size) * 0.88);
    height: calc(var(--config-item-size) * 0.88);
    margin-top: -1px;
    object-fit: contain;
    display: block;
    flex-shrink: 0;
  }

  /* Overlay the bottom 1/2 of the keyboard icon with the top 1/2 of the label,
     letting the bottom 1/2 of the label sit cleanly on the Fancy Toolbar while
     keeping the top 1/2 of the keyboard icon completely unobstructed. */
  .kb-lang-badge {
    position: absolute;
    left: 50%;
    bottom: -1px;
    transform: translate(-50%, 18%);
    padding: 1px 4px;
    border-radius: 4px;
    background: rgba(14, 16, 23, 0.84);
    border: 1px solid rgba(255, 255, 255, 0.16);
    color: #f8fafc;
    font-size: 8.5px;
    font-weight: 800;
    letter-spacing: 0.04em;
    line-height: 1.05;
    white-space: nowrap;
    pointer-events: none;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.9);
  }
</style>
