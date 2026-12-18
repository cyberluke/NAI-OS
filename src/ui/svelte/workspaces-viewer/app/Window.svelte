<script lang="ts">
  import type { UserAppWindow } from "@seelen-ui/lib/types";
  import { state } from "../state.svelte";
  import { Icon, MissingIcon, FileIcon } from "libs/ui/svelte/components/Icon";
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import { createDraggable } from "@dnd-kit/svelte";

  interface Props {
    hwnd: number;
    overlay?: boolean;
    enterDelayMs?: number;
  }

  let { hwnd, overlay, enterDelayMs = 0 }: Props = $props();

  const windowData = $derived(state.windows.find((w: UserAppWindow) => w.hwnd === hwnd));
  const preview = $derived(state.previews[hwnd]);

  const aspectRatio = $derived(preview ? preview.width / preview.height : 16 / 9);

  // svelte-ignore state_referenced_locally
  const draggable = overlay
    ? null
    : createDraggable({
        get id() {
          return hwnd;
        },
      });
</script>

<div
  {@attach draggable?.attach}
  class="window"
  class:is-dragging={!!draggable?.isDragging}
  class:is-dropping={!!draggable?.isDropping}
  class:is-overlay={!!overlay}
  style:--enter-delay={!overlay ? `${enterDelayMs}ms` : undefined}
  role="button"
  tabindex="0"
  onclick={(e) => {
    e.stopPropagation();
    invoke(SeelenCommand.WegToggleWindowState, {
      hwnd,
      wasFocused: false,
      monitorId: Widget.getCurrent().decoded.monitorId!,
    });
    Widget.self.hide();
  }}
  onkeydown={(e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.currentTarget?.click();
    }
  }}
>
  <div class="window-header">
    <FileIcon
      umid={windowData?.umid}
      path={windowData?.relaunch?.icon || windowData?.process?.path}
    />
    <div class="window-title">
      {windowData?.title || hwnd.toString(16)}
    </div>
    <button
      data-skin="transparent"
      onclick={(e) => {
        e.stopPropagation();
        invoke(SeelenCommand.WegCloseApp, { hwnd });
      }}
    >
      <Icon iconName="TbX" />
    </button>
  </div>

  <div class="window-preview-container" style="aspect-ratio: {aspectRatio}">
    {#if preview}
      <img class="window-preview" src={`data:image/webp;base64,${preview.data}`} alt="" />
    {:else}
      <MissingIcon class="window-no-preview" />
    {/if}
  </div>
</div>

<style>
  :global(.workspaces-viewer) .window {
    transform: scale3d(1, 1, 1);
    transform-origin: center center;
    transition:
      transform 180ms cubic-bezier(0.22, 1, 0.36, 1),
      opacity 140ms ease-out;
  }

  :global(.workspaces-viewer) .window:not(.is-overlay):not(.is-dragging):hover {
    transform: scale3d(1.03, 1.03, 1);
    will-change: transform;
  }

  :global(.workspaces-viewer) .window:not(.is-overlay):not(.is-dragging):active {
    transform: scale3d(0.985, 0.985, 1);
  }

  :global(.workspaces-viewer) .window.is-dragging:not(.is-overlay) {
    opacity: 0;
  }

  :global(.workspaces-viewer:not(.is-open)) .window:not(.is-overlay) {
    opacity: 0;
    transform: scale3d(0.95, 0.95, 1);
    animation: none;
    transition: none;
  }

  :global(.workspaces-viewer.is-open) .window:not(.is-overlay) {
    animation: window-enter 220ms cubic-bezier(0.22, 1, 0.36, 1) var(--enter-delay, 0ms) backwards;
  }

  :global(.workspaces-viewer) .window.is-overlay {
    cursor: grabbing;
    pointer-events: none;
    will-change: transform, opacity;
    transform: rotate(-1.5deg) scale3d(1.04, 1.04, 1);
    transform-origin: center center;
    animation: window-drag-pickup 160ms cubic-bezier(0.22, 1, 0.36, 1) backwards;
  }

  @keyframes window-enter {
    0% {
      opacity: 0;
      transform: scale3d(0.95, 0.95, 1);
    }
    100% {
      opacity: 1;
      transform: scale3d(1, 1, 1);
    }
  }

  @keyframes window-drag-pickup {
    0% {
      opacity: 0.92;
      transform: rotate(0deg) scale3d(1, 1, 1);
    }
    100% {
      opacity: 1;
      transform: rotate(-1.5deg) scale3d(1.04, 1.04, 1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    :global(.workspaces-viewer) .window {
      transition: none;
    }

    :global(.workspaces-viewer.is-open) .window:not(.is-overlay),
    :global(.workspaces-viewer) .window.is-overlay {
      animation: none;
    }
  }
</style>
