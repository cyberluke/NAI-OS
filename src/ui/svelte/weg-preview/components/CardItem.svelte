<script lang="ts">
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import { createSortable } from "@dnd-kit/svelte/sortable";
  import { RestrictToHorizontalAxis, RestrictToVerticalAxis } from "@dnd-kit/abstract/modifiers";
  import { Icon, MissingIcon } from "libs/ui/svelte/components/Icon/index.ts";
  import type { WindowEntry } from "@seelen-ui/lib/types";
  import { isHorizontalDockSide } from "../../weg/state/geometry.ts";
  import { previewState, type PreviewCard } from "../state.svelte.ts";
  import PinButton from "./PinButton.svelte";

  interface Props {
    entry: WindowEntry;
    iconPath: string | null;
    umid: string | null;
    index: number;
    total: number;
    manualOrder: boolean;
    preview: PreviewCard["preview"];
    stale: boolean;
    showTitles: boolean;
    titleLines: string;
    radius: number;
    aspectFixed: boolean;
    ratio: string;
    /** layout-model card size (CSS px) — the native popup frame is sized from
     *  the same model, so every card MUST occupy exactly this box (thumbnail or
     *  placeholder). A collapsed placeholder would leave the measured content
     *  shorter than the native window and the grid would float away from the
     *  dock edge instead of sitting right above the hovered icon. */
    cardWidth: number;
    cardHeight: number;
  }

  let {
    entry,
    iconPath,
    umid,
    index,
    total,
    manualOrder,
    preview,
    stale,
    showTitles,
    titleLines,
    radius,
    aspectFixed,
    ratio,
    cardWidth,
    cardHeight,
  }: Props = $props();

  const titleInfo = $derived(previewState.titleInfo(entry));
  let failedImage = $state<string | null>(null);
  const pin = $derived(previewState.pinForHwnd(entry.hwnd));
  const dwmLive = $derived(previewState.isDwmLive(entry.hwnd));

  let pressedCard: { sessionId: string; hwnd: number } | null = null;
  const sortable = createSortable({
    get id() {
      return entry.hwnd;
    },
    get index() {
      return index;
    },
    get modifiers() {
      return isHorizontalDockSide(previewState.position)
        ? [RestrictToHorizontalAxis]
        : [RestrictToVerticalAxis];
    },
  });

  // Preview click lifecycle (one of the explicit hard-gate dismissals):
  //   click -> resolve exact HWND once -> native focus/restore once
  //   -> hide only the preview webview, keeping `@seelen/weg` visible
  //   -> report the closed session to the dock so its popup state machine
  //      returns to Closed (the dock never infers this from focus/pointer).
  function onPointerDown(event: PointerEvent): void {
    if (event.button !== 0) return;
    pressedCard = { sessionId: previewState.session, hwnd: entry.hwnd };
  }

  function onClick(event?: MouseEvent) {
    const target = event?.detail === 0
      ? { sessionId: previewState.session, hwnd: entry.hwnd }
      : pressedCard;
    pressedCard = null;
    if (!target?.sessionId || target.sessionId !== previewState.session ||
      target.hwnd !== entry.hwnd || sortable.isDragging) return;
    // If this card is showing the placeholder (no usable thumbnail — missing
    // frame, generation mismatch, or a failed decode), ask the backend to
    // regenerate it now, before focusing: the user clicked on a missing
    // preview precisely to get it (re)captured. Uses the force path so a
    // window in the capture-failure cooldown still gets a fresh attempt.
    const missing = !(preview?.data && !stale && preview.data !== failedImage);
    if (missing) {
      invoke(SeelenCommand.WegForceRefreshPreviews, { hwnds: [target.hwnd] }).catch(() => {});
    }
    invoke(SeelenCommand.WegToggleWindowState, {
      hwnd: target.hwnd,
      wasFocused: false,
      monitorId: previewState.sourceMonitorId,
    }).catch(console.error);
    void previewState.dismiss(target.sessionId, "preview-card-click").catch(console.error);
  }

  function onClose(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    pressedCard = null;
    invoke(SeelenCommand.WegCloseApp, { hwnd: entry.hwnd }).catch(console.error);
  }

  function onAuxClick(e: MouseEvent) {
    if (e.button === 1) {
      invoke(SeelenCommand.WegCloseApp, { hwnd: entry.hwnd });
    }
  }

  // Arrow-button ordering (Manual/Hybrid): swap this card with its neighbor
  // along the dock axis and persist the group order.
  function onMove(e: MouseEvent, direction: -1 | 1) {
    e.stopPropagation();
    void previewState.moveWindow(entry, direction);
  }

  const horizontal = $derived(isHorizontalDockSide(previewState.position));
</script>

<div
  {@attach sortable.attach}
  role="button"
  tabindex="0"
  class="weg-item-preview"
  style="border-radius: {radius}px; width: {cardWidth}px; height: {cardHeight}px; {sortable.isDragging ? 'opacity: 0.3;' : ''}"
  data-title-lines={titleLines}
  data-title={titleInfo.label}
  data-dwm-live={dwmLive ? "true" : undefined}
  data-dragging={sortable.isDragging ? "true" : undefined}
  onpointerdown={onPointerDown}
  onpointercancel={() => { pressedCard = null; }}
  onclick={onClick}
  onauxclick={onAuxClick}
  onkeypress={() => {}}
>
  {#if showTitles || (manualOrder && total > 1)}
    <div class="weg-item-preview-topbar">
      {#if manualOrder && total > 1}
        <div class="weg-item-preview-order-controls">
          <button
            type="button"
            data-skin="transparent"
            aria-label="Move earlier"
            disabled={index === 0}
            onpointerdown={(e) => e.stopPropagation()}
            onclick={(e) => onMove(e, -1)}
          >
            <Icon iconName={horizontal ? "VscChevronLeft" : "VscChevronUp"} />
          </button>
          <button
            type="button"
            data-skin="transparent"
            aria-label="Move later"
            disabled={index === total - 1}
            onpointerdown={(e) => e.stopPropagation()}
            onclick={(e) => onMove(e, 1)}
          >
            <Icon iconName={horizontal ? "VscChevronRight" : "VscChevronDown"} />
          </button>
        </div>
      {/if}
      {#if showTitles}
        <div class="weg-item-preview-title" title={titleInfo.tooltip ?? undefined}>
          {titleInfo.label}
        </div>
        <button
          type="button"
          class="weg-item-preview-close"
          data-skin="transparent"
          aria-label="Close window"
          onpointerdown={(e) => e.stopPropagation()}
          onpointerup={(e) => e.stopPropagation()}
          onclick={onClose}
        >
          <Icon iconName="IoClose" />
        </button>
      {/if}
    </div>
  {/if}
  <div
    class="weg-item-preview-image-container"
    data-dwm-slot={entry.hwnd}
    data-dwm-live={dwmLive ? "true" : undefined}
    style="
      border-radius: {radius}px;
      {aspectFixed ? `aspect-ratio: ${ratio};` : ""}
    "
  >
    {#if !dwmLive}
      {#if preview?.data && !stale && preview.data !== failedImage}
        <img
          class="weg-item-preview-image"
          src="data:image/webp;base64,{preview.data}"
          alt={titleInfo.label}
          onerror={() => { failedImage = preview?.data ?? null; }}
        />
      {:else}
        <!-- generation mismatch or missing frame: placeholder instead of a
             confidently wrong bitmap for the current content -->
        <MissingIcon class="weg-item-no-preview" />
      {/if}
    {/if}
    <PinButton hwnd={entry.hwnd} pinTitle={titleInfo.label} {pin} onBleed={onClick} />
  </div>
</div>

<style>
  .weg-item-preview {
    position: relative;
  }

  .weg-item-preview-close,
  .weg-item-preview-order-controls button {
    opacity: 0.72;
    cursor: pointer;
    flex-shrink: 0;
  }

  .weg-item-preview-close:hover,
  .weg-item-preview-close:focus-visible,
  .weg-item-preview-order-controls button:not(:disabled):hover,
  .weg-item-preview-order-controls button:not(:disabled):focus-visible {
    opacity: 1;
  }

  .weg-item-preview-order-controls button:disabled {
    opacity: 0.3;
  }
</style>
