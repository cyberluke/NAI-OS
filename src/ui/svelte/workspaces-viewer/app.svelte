<script lang="ts">
  import Monitor from "./app/Monitor.svelte";
  import { state } from "./state.svelte";
  import { Widget } from "@seelen-ui/lib";

  $effect(() => {
    const unsubHide = Widget.self.onHide(() => {
      state.markClosed();
    });

    const observer = new MutationObserver(() => {
      if (!document.documentElement.hasAttribute("data-widget-hidden")) {
        state.markOpen();
      }
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-widget-hidden"],
    });

    Widget.self.ready().then(() => {
      if (!document.documentElement.hasAttribute("data-widget-hidden")) {
        state.markOpen();
      }
    });

    return () => {
      unsubHide();
      observer.disconnect();
    };
  });

  function onCancel() {
    Widget.self.hide();
  }
</script>

<div
  class="workspaces-viewer"
  class:is-open={state.isOpen}
  role="menu"
  tabindex="-1"
  onclick={onCancel}
  onkeydown={(e) => {
    if (e.key === "Escape") {
      onCancel();
    }
  }}
>
  {#each state.monitors as monitor}
    <Monitor {monitor} />
  {/each}
</div>

<style>
  :global(body) {
    overflow: hidden;
    background: transparent;
  }

  .workspaces-viewer {
    will-change: opacity;
  }

  .workspaces-viewer:not(.is-open) {
    opacity: 0;
    animation: none;
  }

  .workspaces-viewer.is-open {
    opacity: 1;
    animation: viewer-backdrop-enter 180ms cubic-bezier(0.22, 1, 0.36, 1) backwards;
  }

  @keyframes viewer-backdrop-enter {
    0% {
      opacity: 0;
    }
    100% {
      opacity: 1;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .workspaces-viewer.is-open {
      animation: none;
    }
  }
</style>