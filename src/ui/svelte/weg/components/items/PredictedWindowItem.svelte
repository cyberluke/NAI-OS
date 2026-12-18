<script lang="ts">
  // ===== Predictive Dock — temporary predicted-window dock item =====
  // When the predicted target is a specific WINDOW that lives inside a grouped
  // dock icon (>=2 windows under one app), this item is injected next to that
  // group. It shows the target window's title + preview, runs the prediction
  // halo, and is clickable to focus that exact window — easing access without
  // opening the whole group preview.
  //
  // Spec: docs/v2/predictive_dock_next_focus.md §15 / §13.
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import type { UserAppWindow } from "@seelen-ui/lib/types";
  import { FileIcon } from "libs/ui/svelte/components/Icon/index.ts";
  import { t } from "../../i18n/index.ts";
  import { predictionState } from "../../state/prediction.svelte.ts";
  import { previews, currentMonitorId } from "../../state/getters.svelte.ts";
  import { dockPopups } from "../../dockPopups.svelte.ts";
  import { CssHandled } from "libs/ui/svelte/utils/animations.ts";
  import { onDestroy } from "svelte";
  // Activation feedback: the chip click wakes a possibly-sleeping window —
  // show the clue until it really takes foreground.
  import { activationState, requestActivation } from "../../state/activation.svelte.ts";

  interface Props {
    window: UserAppWindow;
  }

  let { window: win }: Props = $props();

  const title = $derived(win.title.trim() || $t("weg.prediction.predicted_window_default"));
  const isCrossMonitor = $derived(win.monitor !== currentMonitorId);
  const moveHereHint = $derived(isCrossMonitor ? $t("weg.prediction.move_here") : null);
  const tooltip = $derived(moveHereHint ? `${title} · ${moveHereHint}` : title);
  const strength = $derived(predictionState.highlightStrength);
  const band = $derived(predictionState.strengthBand);
  const isActivating = $derived(activationState.activatingHwnd === win.hwnd);
  const preview = $derived(previews.value?.[win.hwnd]);
  let previewFailed = $state(false);
  $effect(() => { preview; previewFailed = false; });
  const previewSrc = $derived(
    !previewFailed && preview?.data.startsWith("UklGR") ? `data:image/webp;base64,${preview.data}` : null,
  );

  // Rising-edge shimmer for the halo (mirrors UserApplicationItem): fires from
  // the strong band up so strong predictions visibly arrive.
  let shimmer = $state(false);
  let wasAtPulse = false;
  let shimmerTimer: ReturnType<typeof setTimeout> | null = null;

  $effect(() => {
    const atPulse = (band === "strong" || band === "pulse") && strength >= 0.75;
    if (atPulse && !wasAtPulse) {
      shimmer = true;
      if (shimmerTimer) clearTimeout(shimmerTimer);
      shimmerTimer = setTimeout(() => {
        shimmer = false;
        shimmerTimer = null;
      }, 700);
    }
    wasAtPulse = atPulse;
  });

  onDestroy(() => {
    if (shimmerTimer) clearTimeout(shimmerTimer);
  });

  function onClick() {
    dockPopups.closePreview("dock-item-click");
    invoke(SeelenCommand.WegToggleWindowState, {
      hwnd: win.hwnd,
      wasFocused: false,
      monitorId: currentMonitorId,
    }).catch(() => {});
    requestActivation(win.hwnd);
  }

  function onAuxClick(e: MouseEvent) {
    if (e.button !== 1) return;
    invoke(SeelenCommand.WegCloseApp, { hwnd: win.hwnd }).catch(() => {});
  }
</script>

<div
  class="weg-item-overlay weg-item-predicted-window"
  data-weg-item
  data-weg-magnify
  data-cross-monitor={isCrossMonitor ? "true" : undefined}
  data-tooltip={tooltip}
  role="menu"
  tabindex="0"
  onclick={onClick}
  onauxclick={onAuxClick}
  onkeypress={() => {}}
>
  <div
    role="menuitem"
    aria-label={tooltip}
    tabindex="0"
    class="weg-item weg-item-predicted-window-chip"
    class:weg-item-prediction-shimmer={shimmer}
    data-band={band ?? "breath"}
    data-cross-monitor={isCrossMonitor ? "true" : undefined}
  >
    {#if band}
      <!-- Prediction halo (reuses the app-item halo visuals; fixed band so the
           temp window chip is always visibly "at attention" for the window) -->
      <div
        class="weg-item-prediction-halo"
        class:weg-item-prediction-shimmer={shimmer}
        data-band={band}
        data-cross-monitor={isCrossMonitor ? "true" : undefined}
        transition:CssHandled={{ duration: 240 }}
        aria-hidden="true"
      ></div>
      <div
        class="weg-item-prediction-bar"
        data-band={band}
        data-cross-monitor={isCrossMonitor ? "true" : undefined}
        aria-hidden="true"
      ></div>
    {/if}

    {#if isActivating}
      <!-- Activation feedback: the chip's window is being woken -->
      <div class="weg-item-activating" aria-hidden="true"></div>
    {/if}

    {#if previewSrc}
      <!-- actual window snapshot frame as the chip body (live, GPU-composited) -->
      <img
        class="weg-item-predicted-window-thumb"
        src={previewSrc}
        alt={title}
        draggable="false"
        onerror={() => { previewFailed = true; }}
      />
    {:else}
      <!-- fallback: the app icon -->
      <FileIcon
        class="weg-item-predicted-window-icon"
        path={win.process.path?.toString() ?? ""}
        umid={win.umid}
      />
    {/if}

    {#if isCrossMonitor}
      <span
        class="weg-item-prediction-cross-monitor"
        data-cross-monitor="true"
        aria-hidden="true"
      >
        <svg viewBox="0 0 12 12" width="10" height="10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
          <path d="M2 6h8" />
          <path d="M7 3l3 3-3 3" />
        </svg>
      </span>
    {/if}

    <span class="weg-item-predicted-window-title">{title}</span>
  </div>
</div>
