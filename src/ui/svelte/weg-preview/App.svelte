<script lang="ts">
  import { Widget } from "@seelen-ui/lib";
  import { DragDropProvider, DragOverlay } from "@dnd-kit/svelte";
  import { move } from "@dnd-kit/helpers";
  import { onDestroy, onMount, tick } from "svelte";
  import { previewState } from "./state.svelte.ts";
  import CardItem from "./components/CardItem.svelte";
  import GhostCard from "./components/GhostCard.svelte";
  import { computePreviewLayout, previewSettings } from "../weg/state/preview.svelte.ts";
  import { createDragDropManager } from "libs/ui/dnd.ts";

  const manager = createDragDropManager();
  onDestroy(() => manager.destroy());

  $effect(() => {
    Widget.getCurrent().ready();
  });

  // Self-hide only when there is genuinely no content AND no active session.
  // During an active trigger session the popup preset owns visibility: it hides
  // on content-ready timeout and shows on verified geometry. Hiding here on an
  // empty (still-loading) entries list races the show gate and leaves the window
  // hidden forever — the "ditched on a background layer" bug. Guard on the
  // session so an in-flight trigger is never self-hidden while data loads.
  $effect(() => {
    if (previewState.cardCount === 0 && !previewState.session) {
      Widget.self.hide();
    }
  });

  // Invisible-but-blocking guard: a grouped preview may show (verified geometry,
  // input enabled) while its group has nothing to render — e.g. the trigger's
  // hwnds no longer resolve to any live entries. That surface is transparent yet
  // still captures the pointer over the focused window. Defer to the next frame
  // so an in-flight entries load can still populate the grid before we dismiss;
  // `dismissIfEmpty` additionally ignores the cold-load (entries not yet ready).
  $effect(() => {
    if (!previewState.session) return;
    const empty = previewState.cardCount === 0;
    if (!empty) return;
    const token = previewState.session;
    const timer = setTimeout(() => {
      if (previewState.session === token) previewState.dismissIfEmpty();
    }, 120);
    return () => clearTimeout(timer);
  });

  const s = $derived(previewSettings());
  const cards = $derived(previewState.currentCards);
  const ghosts = $derived(previewState.currentGhosts);
  const manualOrder = $derived(
    s.ordering === "Manual" || s.ordering === "Hybrid",
  );
  const layout = $derived(
    computePreviewLayout(
      previewState.cardCount,
      previewState.monitor,
      previewState.position,
    ),
  );

  const cacheHit = $derived(
    !s.cacheEnabled || cards.some((c) => c.preview),
  );
  const motionMs = 0;

  let painted = false;
  onMount(() => {
    requestAnimationFrame(() => {
      if (!painted) {
        painted = true;
        previewState.reportPaint(cacheHit);
      }
    });
  });

  // ── content-ready handshake (session-scoped) ──────────────────────────────
  // The popup preset must not measure `#root` before the real card grid exists:
  // an empty root fills the window and reports the full monitor. When this
  // session's cards have rendered and the DOM has committed, mark the content
  // ready so the preset measures the actual `[data-popup-measure-root]`
  // container. Stale sessions are ignored by the preset's generation guard.
  $effect(() => {
    const sessionId = previewState.session;
    const hasContent = previewState.cardCount > 0;
    if (!sessionId || !hasContent) return;
    let cancelled = false;
    (async () => {
      await tick(); // Svelte DOM commit for this session's cards
      await new Promise<void>((r) => requestAnimationFrame(() => r())); // layout
      if (cancelled) return;
      // Late-ready guard: only publish if this session is still current and the
      // measurement root is still connected + bound to this session. A stale
      // session's queued rAF must not resurrect a closed preview.
      if (previewState.session !== sessionId) return;
      const rootEl = document.querySelector<HTMLElement>("[data-popup-measure-root]");
      if (!rootEl || !rootEl.isConnected) return;
      if (rootEl.getAttribute("data-preview-session-id") !== sessionId) return;
      const scope = globalThis as typeof globalThis & {
        __SLU_POPUP_CONTENT_READY?: Record<string, { width: number; height: number }>;
      };
      // carry the predicted layout size so the preset can cross-check the DOM
      // measurement against the layout model (predicted-vs-measured gate)
      (scope.__SLU_POPUP_CONTENT_READY ??= {})[sessionId] = {
        width: layout.popupWidth,
        height: layout.popupHeight,
      };
      previewState.syncDwmThumbnails();
    })();
    return () => {
      cancelled = true;
    };
  });

  // No pointer bridge to the dock: pointer enter/leave on the preview is never
  // a dismissal signal (hard gate). The only lifecycle event this webview sends
  // is `weg-preview:closed` after an explicit card click (see CardItem.svelte).

  function preventAutoscroll(e: MouseEvent): void {
    if (e.button === 1) e.preventDefault();
  }

  function handleDragOver(event: any): void {
    const ids = previewState.currentInteractables.map((w) => w.hwnd);
    const newIds: number[] = move(ids, event);
    const ordered = newIds
      .map((id) => previewState.currentInteractables.find((w) => w.hwnd === id))
      .filter((w): w is (typeof previewState.currentInteractables)[number] => !!w);
    previewState.persistOrder(ordered);
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  class="weg-item-preview-container slu-std-popover"
  role="presentation"
  data-popup-measure-root
  data-preview-session-id={previewState.session}
  data-dwm-active={previewState.hasDwmLive ? "true" : undefined}
  onmousedown={preventAutoscroll}
  style="
    padding: {layout.padding}px;
    border-radius: {layout.borderRadius}px;
    margin: 0;
    box-sizing: border-box;
    width: {layout.popupWidth}px;
    height: {layout.popupHeight}px;
    overflow: hidden;
    --weg-motion-duration: {motionMs}ms;
    transition: none;
  "
>
  <DragDropProvider {manager} onDragOver={handleDragOver}>
    <div
      class="weg-item-preview-list"
      onscroll={() => previewState.syncDwmThumbnails()}
      style="
        display: grid;
        grid-template-columns: repeat({layout.columns}, {layout.cardWidth}px);
        grid-auto-rows: {layout.cardRowHeight}px;
        gap: {layout.gap}px;
        overflow-x: {layout.scrollable === 'x' || layout.scrollable === 'xy' ? 'auto' : 'visible'};
        overflow-y: {layout.scrollable === 'y' || layout.scrollable === 'xy' ? 'auto' : 'visible'};
        {layout.scrollable === 'y' || layout.scrollable === 'xy'
          ? `max-height: ${layout.popupHeight - layout.padding * 2}px;`
          : ''}
        {layout.scrollable === 'x' || layout.scrollable === 'xy'
          ? `max-width: ${layout.popupWidth - layout.padding * 2}px;`
          : ''}
      "
    >
      {#each cards as card, i (card.entry.hwnd)}
        <CardItem
          entry={card.entry}
          iconPath={card.iconPath}
          umid={card.umid}
          index={i}
          total={cards.length}
          manualOrder={manualOrder}
          preview={card.preview}
          stale={card.stale}
          showTitles={s.showTitles}
          titleLines={s.titleLines}
          radius={layout.borderRadius}
          aspectFixed={s.aspectRatioMode === "Fixed"}
          ratio="{s.aspectRatioNum} / {s.aspectRatioDen}"
          cardWidth={layout.cardWidth}
          cardHeight={layout.cardRowHeight}
        />
      {/each}
      {#each ghosts as ghost (ghost.identity)}
        <GhostCard
          {ghost}
          radius={layout.borderRadius}
          showTitles={s.showTitles}
          titleLines={s.titleLines}
          cardWidth={layout.cardWidth}
          cardHeight={layout.cardRowHeight}
        />
      {/each}
    </div>

    <DragOverlay>
      {#snippet children(source)}
        {@const item = previewState.currentInteractables.find((w) => w.hwnd === source.id)}
        {#if item}
          {@const title = previewState.titleInfo(item)}
          <div class="weg-item-preview weg-overlay" data-title={title.label}>
            {item.title}
          </div>
        {/if}
      {/snippet}
    </DragOverlay>
  </DragDropProvider>
</div>

<style>
  .weg-item-preview-container {
    position: relative;
  }

  .weg-item-preview-list {
    position: relative;
    z-index: 2;
  }
</style>
