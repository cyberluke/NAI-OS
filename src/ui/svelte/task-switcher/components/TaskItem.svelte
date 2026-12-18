<script lang="ts">
  import type { WindowEntry } from "@seelen-ui/lib/types";
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import { globalState } from "../state/index.svelte.ts";
  import { windows } from "../state/getters.svelte.ts";
  import { FileIcon, Icon } from "libs/ui/svelte/components/Icon";
  import MissingIcon from "libs/ui/svelte/components/Icon/MissingIcon.svelte";

  interface Props {
    task: WindowEntry;
    index: number;
  }

  let { task, index }: Props = $props();

  let boxRef: HTMLDivElement | undefined = $state();
  const isSelected = $derived(task.hwnd === globalState.selectedWindow);
  const preview = $derived(globalState.previews[task.hwnd]);
  const label = $derived(task.alias || task.displayTitle || task.title);

  // The shared window icon comes from the raw metadata table
  const raw = $derived(windows.value.find((w) => w.hwnd === task.hwnd));

  // Focus button when selected
  $effect(() => {
    if (isSelected && boxRef) {
      boxRef.focus();
    }
  });

  function handleKeyDown(e: KeyboardEvent) {
    // Handle Enter key to activate the window
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      boxRef?.click();
      return;
    }

    // Handle navigation keys
    const isNavigationKey = e.key === "Tab" || e.key === "ArrowRight" || e.key === "ArrowLeft";

    if (isNavigationKey) {
      e.preventDefault();

      const direction =
        e.key === "ArrowLeft" || (e.key === "Tab" && e.shiftKey) ? "previous" : "next";

      navigateToItem(direction, index);
    }
  }

  function handleClick() {
    globalState.showing = false;
    // Task Switcher selection = direct native focus action (no dock toggling)
    invoke(SeelenCommand.WegFocusWindow, {
      identification: task.runtimeWindowId,
    });
  }

  function handleFocus() {
    globalState.selectedWindow = task.hwnd;
  }

  // Navigation helper functions
  function getNextIndex(currentIndex: number, totalItems: number): number {
    return (currentIndex + 1) % totalItems;
  }

  function getPreviousIndex(currentIndex: number, totalItems: number): number {
    return (currentIndex - 1 + totalItems) % totalItems;
  }

  function navigateToItem(direction: "next" | "previous", currentIndex: number): void {
    // walk the frozen session order exactly as displayed
    const windows = globalState.windows;
    const totalItems = windows.length;

    if (totalItems === 0) return;

    const nextIndex =
      direction === "next"
        ? getNextIndex(currentIndex, totalItems)
        : getPreviousIndex(currentIndex, totalItems);

    globalState.selectedWindow = windows[nextIndex]?.hwnd || null;
  }
</script>

<div class="task-reveal" style:--task-index={index}>
  <div
    bind:this={boxRef}
    class="task"
    class:is-selected={isSelected}
    role="button"
    tabindex="0"
    onkeydown={handleKeyDown}
    onclick={handleClick}
    onfocus={handleFocus}
  >
    <div class="task-header">
      <FileIcon class="task-icon" path={raw?.relaunch?.icon || raw?.process.path} target={raw?.process.path} umid={raw?.umid ?? undefined} />
      <div class="task-title">{label}</div>
      <button
        data-skin="transparent"
        onclick={(e) => {
          e.stopPropagation();
          invoke(SeelenCommand.WegCloseApp, { hwnd: task.hwnd });
        }}
      >
        <Icon iconName="TbX" />
      </button>
    </div>
    <div class="task-preview-container">
      {#if preview && preview.titleAtCapture === task.title}
        <img class="task-preview" src={`data:image/webp;base64,${preview.data}`} alt="" />
      {:else}
        <!-- placeholder instead of a stale frame from another content generation -->
        <MissingIcon class="task-no-preview" />
      {/if}
    </div>
  </div>
</div>

<style>
  .task-reveal {
    flex-shrink: 0;
    opacity: 0;
    transform: translate3d(0, 8px, 0) scale3d(0.96, 0.96, 1);
    will-change: transform, opacity;
  }

  :global(.task-switcher.is-open[data-open-cycle="even"]) .task-reveal {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale3d(1, 1, 1);
    animation: task-card-reveal-even 160ms cubic-bezier(0.22, 1, 0.36, 1) backwards;
    animation-delay: min(calc(var(--task-index, 0) * 18ms), 120ms);
  }

  :global(.task-switcher.is-open[data-open-cycle="odd"]) .task-reveal {
    opacity: 1;
    transform: translate3d(0, 0, 0) scale3d(1, 1, 1);
    animation: task-card-reveal-odd 160ms cubic-bezier(0.22, 1, 0.36, 1) backwards;
    animation-delay: min(calc(var(--task-index, 0) * 18ms), 120ms);
  }

  :global(.task-switcher) .task {
    opacity: 0.84;
    transform: scale3d(0.985, 0.985, 1);
    will-change: transform, opacity;
    transition:
      transform 180ms cubic-bezier(0.34, 1.35, 0.64, 1),
      opacity 140ms cubic-bezier(0.22, 1, 0.36, 1);
  }

  :global(.task-switcher) .task::after {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    pointer-events: none;
    z-index: 2;
    box-shadow:
      inset 0 0 0 2px var(--system-accent-color, #4cc2ff),
      inset 0 0 18px color-mix(in oklab, var(--system-accent-color, #4cc2ff) 28%, transparent);
    opacity: 0;
    will-change: opacity;
    transition: opacity 140ms cubic-bezier(0.22, 1, 0.36, 1);
  }

  :global(.task-switcher) .task:is(.is-selected, :focus, :focus-visible) {
    opacity: 1;
    transform: scale3d(1.04, 1.04, 1);
    z-index: 1;
  }

  :global(.task-switcher) .task:is(.is-selected, :focus, :focus-visible)::after {
    opacity: 1;
  }

  :global(.task-switcher) .task:active,
  :global(.task-switcher) .task.is-selected:active {
    transform: scale3d(0.94, 0.94, 1);
  }

  @keyframes task-card-reveal-even {
    from {
      opacity: 0;
      transform: translate3d(0, 8px, 0) scale3d(0.96, 0.96, 1);
    }
    to {
      opacity: 1;
      transform: translate3d(0, 0, 0) scale3d(1, 1, 1);
    }
  }

  @keyframes task-card-reveal-odd {
    from {
      opacity: 0;
      transform: translate3d(0, 8px, 0) scale3d(0.96, 0.96, 1);
    }
    to {
      opacity: 1;
      transform: translate3d(0, 0, 0) scale3d(1, 1, 1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .task-reveal,
    :global(.task-switcher.is-open[data-open-cycle]) .task-reveal {
      transform: none;
      animation: none;
      animation-delay: 0ms;
    }

    :global(.task-switcher.is-open[data-open-cycle]) .task-reveal {
      opacity: 1;
    }

    :global(.task-switcher) .task,
    :global(.task-switcher) .task::after {
      transition: none;
    }
  }
</style>
