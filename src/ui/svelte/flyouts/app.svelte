<script lang="ts">
  import { untrack } from "svelte";
  import { cubicOut } from "svelte/easing";
  import type { TransitionConfig } from "svelte/transition";
  import { NotificationsMode } from "@seelen-ui/lib/types";

  import { state as gState } from "./state/mod.svelte";
  import { RendererState } from "./state/placement.svelte";
  import { ConfigState } from "./state/config.svelte";
  import { debounce } from "lodash";
  import Notification from "../notifications/components/Notification.svelte";
  import Workspace from "./app/Workspace.svelte";
  import MediaDevices from "./app/MediaDevices.svelte";
  import MediaPlaying from "./app/MediaPlaying.svelte";
  import Brightness from "./app/Brightness.svelte";
  import ShortcutsState from "./app/ShortcutsState.svelte";

  type FlyoutKind =
    | "notification"
    | "workspace"
    | "mediaDevices"
    | "brightness"
    | "mediaPlaying"
    | "shortcuts";

  let lastChanged = $state<FlyoutKind | null>(null);
  let shouldCrossfade = false;
  let orientation = $derived(
    ["left", "right"].includes(ConfigState.config.placement) ? "vertical" : "horizontal",
  );

  let output = $derived.by(() => {
    return gState.mediaOutputs.find((o) => o.isDefaultMultimedia);
  });

  let recomendedPlayer = $derived.by(() => {
    return gState.mediaPlaying.find((p) => p.default);
  });

  let vd = $derived.by(() => {
    if (RendererState.primary) {
      return gState.workspaces.monitors[RendererState.primary.id] || null;
    }
    return null;
  });

  let activeWorkspaceData = $derived.by(() => {
    return vd?.workspaces
      .flatMap((row, rowIdx) => row.flatMap((workspace, colIdx) => ({ ...workspace, rowIdx, colIdx })))
      .find((workspace) => workspace.id == vd.active_workspace);
  });

  // Use [0] (newest) instead of .pop() (oldest) on a descending-sorted array.
  let notification = $derived.by(() => {
    const top = gState.notifications.toSorted((a, b) => Number(b.date - a.date))[0];
    // Also filter out stale notifications (older than 10 s) to avoid showing them as new
    // when a previously dismissed notification causes the top item to change.
    const isRecent = !!top && Date.now() - top.date < 10_000;
    return isRecent ? top : null;
  });

  let notificationId = $derived(notification?.id);
  let isDnd = $derived(gState.notificationsMode !== NotificationsMode.All);
  let volume = $derived(output?.volume || 0);
  let muted = $derived(output?.muted ?? false);
  let playingTitle = $derived(recomendedPlayer?.title);
  let brightnessLevel = $derived(gState.brightness?.currentBrightness);
  let activeWorkspace = $derived(vd?.active_workspace);
  let shortcutsPaused = $derived(gState.shortcutsPaused);

  // svelte-ignore state_referenced_locally
  const prev = {
    volume,
    muted,
    playingTitle,
    brightnessLevel,
    activeWorkspace,
    notificationId,
    shortcutsPaused,
  };

  const hideWithDelay = $derived(
    debounce(() => {
      RendererState.showing = false;
    }, ConfigState.config.timeToShow * 1000),
  );

  let activeKind = $derived.by<FlyoutKind | null>(() => {
    if (lastChanged === "notification" && notification) return "notification";
    if (lastChanged === "workspace" && activeWorkspaceData) return "workspace";
    if (lastChanged === "mediaDevices" && output) return "mediaDevices";
    if (lastChanged === "brightness" && gState.brightness) return "brightness";
    if (lastChanged === "mediaPlaying" && recomendedPlayer) return "mediaPlaying";
    if (lastChanged === "shortcuts" && shortcutsPaused !== null) return "shortcuts";
    return null;
  });

  const prefersReducedMotion = () =>
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  function kindEnter(_node: HTMLElement): TransitionConfig {
    if (!shouldCrossfade || prefersReducedMotion()) {
      return { duration: 0 };
    }
    return {
      duration: 150,
      easing: cubicOut,
      css: (t: number) =>
        `opacity: ${t}; transform: translate3d(0, ${(1 - t) * 4}px, 0) scale3d(${0.98 + t * 0.02}, ${0.98 + t * 0.02}, 1);`,
    };
  }

  function kindExit(node: HTMLElement): TransitionConfig {
    if (!shouldCrossfade || prefersReducedMotion()) {
      return { duration: 0 };
    }
    node.dataset.exiting = "true";
    return {
      duration: 110,
      easing: cubicOut,
      css: (t: number) =>
        `opacity: ${t}; transform: scale3d(${0.98 + t * 0.02}, ${0.98 + t * 0.02}, 1);`,
    };
  }

  $effect(() => {
    const wasShowing = untrack(() => RendererState.showing);
    const prevKind = untrack(() => lastChanged);
    let nextKind = prevKind;
    let somethingChanged = false;

    // Guard with `output` so we never show an empty flyout when the device is removed.
    if (
      ConfigState.config.showVolumeChange &&
      (prev.volume.toFixed(2) !== volume.toFixed(2) || prev.muted !== muted) &&
      output
    ) {
      nextKind = "mediaDevices";
      somethingChanged = true;
    }

    // Guard with `playing` so we never show an empty flyout when the player is closed.
    if (
      ConfigState.config.showMediaPlayerChange &&
      prev.playingTitle !== playingTitle &&
      recomendedPlayer &&
      !isDnd
    ) {
      nextKind = "mediaPlaying";
      somethingChanged = true;
    }

    // Guard with `gState.brightness` so we never show an empty flyout when brightness is unavailable.
    if (
      ConfigState.config.showBrightnessChange &&
      prev.brightnessLevel !== brightnessLevel &&
      gState.brightness
    ) {
      nextKind = "brightness";
      somethingChanged = true;
    }

    // Guard with `activeWorkspaceData` so we never show an empty flyout on workspace edge cases.
    if (
      ConfigState.config.showWorkspaceChange &&
      prev.activeWorkspace !== activeWorkspace &&
      activeWorkspaceData
    ) {
      nextKind = "workspace";
      somethingChanged = true;
    }

    // Guard with `notification` so we never show an empty flyout when the list becomes empty.
    if (
      ConfigState.config.showNotifications &&
      prev.notificationId !== notificationId &&
      notification &&
      !isDnd
    ) {
      nextKind = "notification";
      somethingChanged = true;
    }

    if (prev.shortcutsPaused !== shortcutsPaused && shortcutsPaused !== null) {
      nextKind = "shortcuts";
      somethingChanged = true;
    }

    shouldCrossfade = wasShowing && prevKind !== null && nextKind !== prevKind;
    lastChanged = nextKind;

    if (somethingChanged) {
      RendererState.showing = true;
      hideWithDelay();
    }

    // Hide immediately when the currently displayed flyout loses its data source.
    if (
      (lastChanged === "mediaPlaying" && !recomendedPlayer) ||
      (lastChanged === "notification" && !notification)
    ) {
      shouldCrossfade = false;
      hideWithDelay.cancel();
      RendererState.showing = false;
      lastChanged = null;
    }

    prev.volume = volume;
    prev.muted = muted;
    prev.playingTitle = playingTitle;
    prev.brightnessLevel = brightnessLevel;
    prev.activeWorkspace = activeWorkspace;
    prev.notificationId = notificationId;
    prev.shortcutsPaused = shortcutsPaused;
  });
</script>

<div
  class="flyout"
  data-placement={ConfigState.config.placement}
  data-showing={RendererState.showing}
>
  {#if activeKind}
    <div class="flyout-stage">
      {#key activeKind}
        <div
          class="flyout-kind"
          in:kindEnter
          out:kindExit
        >
          {#if activeKind === "notification" && notification}
            <Notification {notification} />
          {:else if activeKind === "workspace" && activeWorkspaceData}
            <Workspace workspace={activeWorkspaceData} />
          {:else if activeKind === "mediaDevices" && output}
            <MediaDevices {output} {orientation} />
          {:else if activeKind === "brightness" && gState.brightness}
            <Brightness brightness={gState.brightness} {orientation} />
          {:else if activeKind === "mediaPlaying" && recomendedPlayer}
            <MediaPlaying playing={recomendedPlayer} />
          {:else if activeKind === "shortcuts" && shortcutsPaused !== null}
            <ShortcutsState paused={shortcutsPaused} />
          {/if}
        </div>
      {/key}
    </div>
  {/if}
</div>

<style>
  .flyout {
    transform: translate3d(0, 0, 0) scale3d(1, 1, 1);
    opacity: 1;
    transition:
      transform 160ms cubic-bezier(0.22, 1, 0.36, 1),
      opacity 160ms cubic-bezier(0.22, 1, 0.36, 1);
    will-change: transform, opacity;
  }

  .flyout[data-showing="false"] {
    opacity: 0;
    pointer-events: none;
    transform: translate3d(0, 12px, 0) scale3d(0.94, 0.94, 1);
  }

  .flyout[data-showing="false"][data-placement="top"],
  .flyout[data-showing="false"][data-placement="top-left"],
  .flyout[data-showing="false"][data-placement="top-right"] {
    transform: translate3d(0, -12px, 0) scale3d(0.94, 0.94, 1);
  }

  .flyout[data-showing="false"][data-placement="left"] {
    transform: translate3d(-12px, 0, 0) scale3d(0.94, 0.94, 1);
  }

  .flyout[data-showing="false"][data-placement="right"] {
    transform: translate3d(12px, 0, 0) scale3d(0.94, 0.94, 1);
  }

  .flyout-stage {
    position: relative;
    display: grid;
    align-items: center;
    justify-items: center;
  }

  .flyout-kind {
    grid-area: 1 / 1;
    display: flex;
    align-items: center;
    justify-content: center;
    will-change: transform, opacity;
  }

  .flyout-kind:global([data-exiting="true"]) {
    position: absolute;
    inset: 0;
    pointer-events: none;
  }

  @media (prefers-reduced-motion: reduce) {
    .flyout,
    .flyout[data-showing="false"],
    .flyout[data-showing="false"][data-placement] {
      transition: none;
      transform: none;
      will-change: auto;
    }

    .flyout-kind {
      will-change: auto;
    }
  }
</style>
