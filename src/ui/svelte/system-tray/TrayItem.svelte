<script lang="ts">
  import { SystrayIconAction, type SysTrayIcon } from "@seelen-ui/lib/types";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import { createSortable } from "@dnd-kit/svelte/sortable";
  import { Icon, MissingIcon } from "libs/ui/svelte/components/Icon";
  import { pinnedSet, togglePin } from "./state.svelte.ts";

  interface Props {
    item: SysTrayIcon;
    sortId: string;
    idx: number;
  }

  let { item, sortId, idx }: Props = $props();

  const sortable = createSortable({
    get id() {
      return sortId;
    },
    get index() {
      return idx;
    },
  });

  function onClick(event: MouseEvent): void {
    // prevent being triggered by a double click
    if (event.detail === 2) {
      return;
    }

    let action: SystrayIconAction = SystrayIconAction.LeftClick;
    if (event.button === 1) {
      action = SystrayIconAction.MiddleClick;
    } else if (event.button === 2) {
      action = SystrayIconAction.RightClick;
    }
    invoke(SeelenCommand.SendTrayAction, { logicalId: item.logicalId, action });
  }

  function onDoubleClick(e: MouseEvent): void {
    e.preventDefault();
    e.stopPropagation();
    invoke(SeelenCommand.SendTrayAction, {
      logicalId: item.logicalId,
      action: SystrayIconAction.LeftDoubleClick,
    });
  }

  function onHoverEnter(): void {
    invoke(SeelenCommand.SendTrayAction, {
      logicalId: item.logicalId,
      action: SystrayIconAction.HoverEnter,
    });
  }

  function onHoverLeave(): void {
    invoke(SeelenCommand.SendTrayAction, {
      logicalId: item.logicalId,
      action: SystrayIconAction.HoverLeave,
    });
  }

  function onPin(e: MouseEvent): void {
    e.stopPropagation();
    void togglePin(item.logicalId);
  }

  /** Keyboard activation: role="button" elements must be operable with
   *  Enter/Space, not only by mouse. */
  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      e.stopPropagation();
      invoke(SeelenCommand.SendTrayAction, {
        logicalId: item.logicalId,
        action: SystrayIconAction.LeftClick,
      });
    }
  }
</script>

<div
  {@attach sortable.attach}
  class="system-tray-item"
  class:is-dragging={sortable.isDragging}
  data-blinking={item.isBlinking}
  role="button"
  tabindex="0"
  onclick={onClick}
  ondblclick={onDoubleClick}
  oncontextmenu={onClick}
  onkeydown={onKeyDown}
  onmouseenter={onHoverEnter}
  onmouseleave={onHoverLeave}
>
  <div class="system-tray-item-icon-box">
    {#if !!item.iconPath}
      {#if item.isGlyph}
        <span
          class="system-tray-item-icon system-tray-item-icon-glyph"
          style:--icon-url={`url("${convertFileSrc(item.iconPath)}?hash=${item.iconImageHash || "null"}")`}
        ></span>
      {:else}
        <img
          class="system-tray-item-icon"
          src={convertFileSrc(item.iconPath) +
            `?hash=${item.iconImageHash || "null"}`}
          alt=""
        />
      {/if}
    {:else}
      <MissingIcon class="system-tray-item-icon" />
    {/if}
  </div>
  <span class="system-tray-item-label">
    {item.tooltip ||
      item.guid ||
      `${item.windowHandle?.toString(16)}::${item.uid}`}
  </span>
  <button
    class="system-tray-pin"
    data-skin="transparent"
    data-state={pinnedSet().has(item.logicalId) ? "pinned" : "unpinned"}
    onclick={onPin}
  >
    <Icon
      name={pinnedSet().has(item.logicalId) ? "VscPinned" : "VscPin"}
      class="system-tray-pin-icon"
    />
  </button>
</div>