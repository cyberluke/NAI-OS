<script lang="ts">
  import { Widget } from "@seelen-ui/lib";
  import { globalState } from "./state/index.svelte.ts";
  import TaskItem from "./components/TaskItem.svelte";

  $effect(() => {
    Widget.self.ready({ show: false });
  });

  const box = $derived.by(() => {
    const monitor = globalState.activeMonitor;
    if (!monitor) {
      return null;
    }

    const { rect, scaleFactor } = monitor;

    return {
      x: rect.left,
      y: rect.top,
      // we reduce the size and later scale it, to get the correct display by dpi aware
      width: (rect.right - rect.left) / scaleFactor,
      height: (rect.bottom - rect.top) / scaleFactor,
      scale: scaleFactor,
    };
  });
  const openCycle = $derived(globalState.openCount % 2 === 0 ? "even" : "odd");
</script>

<div
  class="task-switcher-window"
  role="dialog"
  tabindex="-1"
  onclick={() => {
    globalState.showing = false;
  }}
  onkeypress={() => {}}
>
  {#if box}
    <div
      class="task-switcher-monitor"
      style:position="fixed"
      style:left={box.x + "px"}
      style:top={box.y + "px"}
      style:width={box.width + "px"}
      style:height={box.height + "px"}
      style:transform={`scale(${box.scale})`}
      style:transform-origin="left top"
    >
      <div
        class="task-switcher"
        class:is-open={globalState.showing}
        data-open-cycle={openCycle}
      >
        {#each globalState.windows as window, index (window.hwnd)}
          <TaskItem task={window} {index} />
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  :global(body) {
    overflow: hidden;
    background: transparent;
  }

  :global(.task-switcher) {
    opacity: 0;
    transform: scale3d(0.95, 0.95, 1);
    will-change: transform, opacity;
  }

  :global(.task-switcher.is-open[data-open-cycle="even"]) {
    opacity: 1;
    transform: scale3d(1, 1, 1);
    animation: task-switcher-bloom-even 160ms cubic-bezier(0.22, 1, 0.36, 1) both;
  }

  :global(.task-switcher.is-open[data-open-cycle="odd"]) {
    opacity: 1;
    transform: scale3d(1, 1, 1);
    animation: task-switcher-bloom-odd 160ms cubic-bezier(0.22, 1, 0.36, 1) both;
  }

  @keyframes task-switcher-bloom-even {
    from {
      opacity: 0;
      transform: scale3d(0.95, 0.95, 1);
    }
    to {
      opacity: 1;
      transform: scale3d(1, 1, 1);
    }
  }

  @keyframes task-switcher-bloom-odd {
    from {
      opacity: 0;
      transform: scale3d(0.95, 0.95, 1);
    }
    to {
      opacity: 1;
      transform: scale3d(1, 1, 1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    :global(.task-switcher),
    :global(.task-switcher.is-open[data-open-cycle]) {
      transform: none;
      animation: none;
    }

    :global(.task-switcher.is-open[data-open-cycle]) {
      opacity: 1;
    }
  }
</style>
