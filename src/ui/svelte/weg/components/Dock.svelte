<script lang="ts">
  import {
    SeelenWegMode,
    WegPinnedItemsVisibility,
    type UserAppWindow,
  } from "@seelen-ui/lib/types";
  import { DragDropProvider, DragOverlay } from "@dnd-kit/svelte";
  import { move } from "@dnd-kit/helpers";
  import { onDestroy } from "svelte";
  import { BackgroundByLayers } from "libs/ui/svelte/components/BackgroundByLayers";
  import { t } from "../i18n/index.ts";
  import { dockState, listToGroups } from "../state/items.svelte.ts";
  import { settingsState } from "../state/settings.svelte.ts";
  import { systemState } from "../state/system.svelte.ts";
  import { interactables, getWindowsForItem, windowsState } from "../state/windows.svelte.ts";
  import { dockShouldBeHidden, setDockIsDraggingItem } from "../state/hidden.svelte.ts";
  import { getSeelenWegMenu } from "../dockMenu.ts";
  import { dockPopups } from "../dockPopups.svelte.ts";
  import { createDragDropManager } from "libs/ui/dnd.ts";
  import type { AppOrFileWegItem, SwItem } from "../types.ts";
  import DockItemsGroup from "./DockItemsGroup.svelte";
  import WegItemSwitch from "./WegItemSwitch.svelte";
  import { npilot } from "../state/npilot.svelte.ts";
  // Predictive Dock debug overlay (PD-Frontend, 2026-10-26): renders only
  // when weg settings predictiveDock.debugOverlay is enabled.
  import PredictionOverlay from "./PredictionOverlay.svelte";
  // Predictive Dock — temporary predicted-window item (2026-10-27): when the
  // predicted target is a specific window inside a GROUPED icon, surface it as
  // a separate clickable dock item next to the group.
  import PredictedWindowItem from "./items/PredictedWindowItem.svelte";
  import {
    predictedWindowForTarget,
    predictionState,
  } from "../state/prediction.svelte.ts";
  // External prediction glow controller (2026-10-30): renders the
  // prediction halo OUTSIDE the dock webview via the tooltip window, so the
  // animation is not clipped by the dock bounds. Pointer tracking on the dock
  // root gates it: hover tooltips own the tooltip window while the user is
  // over the bar.
  import { attachPredictionGlow } from "../state/predictionGlow.svelte.ts";
  import { attachDockMagnification } from "../state/magnification.svelte.ts";

  // Workaround for https://github.com/clauderic/dnd-kit/issues/2112
  const manager = createDragDropManager();
  onDestroy(() => manager.destroy());

  interface Props {
    startMenuOpen?: boolean;
  }
  let { startMenuOpen = false }: Props = $props();

  const settings = $derived(settingsState.value as any);
  const isHorizontal = $derived(settings?.position === "Top" || settings?.position === "Bottom");
  const allWindows = $derived(interactables.value ?? []);

  function isItemVisible(item: SwItem): boolean {
    const pinnedVisibility = settings?.pinnedItemsVisibility as WegPinnedItemsVisibility;
    const monitor = systemState.currentMonitor;
    const showPinned = pinnedVisibility === WegPinnedItemsVisibility.Always || monitor.isPrimary;

    if (item.type !== "AppOrFile") {
      return showPinned;
    }
    if (item.pinned && showPinned) {
      return true;
    }
    return getWindowsForItem(item as any, windowsState.dockWindows).length > 0;
  }

  // splits the flat items array (left..., left-separator, center..., right-separator, ...right)
  // into their three groups, same as the toolbar does
  const groupedItems = $derived(listToGroups(dockState.items, true));
  // Defensive id-dedup per group: a transient duplicate `item.id` (from the
  // runtime-windows reconciliation when the same app briefly produces two dock
  // slots) would otherwise throw Svelte's `each_key_duplicate` on every render,
  // spamming the console and stalling the dock while the user switches windows.
  // Keep the first occurrence of each id, preserving order, so the dock can never
  // crash on a duplicated key regardless of upstream state.
  const visibleGroupedItems = $derived.by(() => {
    const dedupe = (list: SwItem[]): SwItem[] => {
      const seenIds = new Set<string>();
      const out: SwItem[] = [];
      for (const item of list) {
        if (seenIds.has(item.id)) continue;
        seenIds.add(item.id);
        out.push(item);
      }
      return out;
    };
    const left = dedupe(groupedItems.left.filter(isItemVisible));
    const center = dedupe(groupedItems.center.filter(isItemVisible));
    const right = dedupe(groupedItems.right.filter(isItemVisible));
    // Deterministic, per-monitor projection so the reconciler drops the shared
    // duplicate id the same way every Dock instance does.
    return { left, center, right };
  });

  const isEmpty = $derived(
    !npilot.enabled &&
      [
        ...visibleGroupedItems.left,
        ...visibleGroupedItems.center,
        ...visibleGroupedItems.right,
      ].filter((c) => c.type !== "Separator").length === 0,
  );

  // ===== Predictive Dock — temporary predicted-window surface (2026-10-27) =====
  // When window-level prediction is active and the highlighted target resolves
  // to a concrete live window, we surface it as a separate clickable chip in the
  // row next to its icon (or in the center row when it has no dedicated icon —
  // e.g. a companion window like the Total Commander viewer, whose predicted
  // target would otherwise have nothing to light). Browsers never get this
  // (their tab title is not a stable window identity); only stable-identity
  // windows (VS Code / Terminal / generic) qualify.
  type PredictedSurface = { item: SwItem | null; window: UserAppWindow };
  const predictedSurface = $derived.by((): PredictedSurface | null => {
    const options = (settings as any)?.predictiveDock;
    if (predictionState.strengthBand === null) return null; // below min band
    if (options?.windowLevel !== true) return null; // app-level only → icon halo
    // Kill-switch (2026-10-30): when the predicted-window surface is disabled
    // the dock stays PURELY VISUAL — the app-icon halo / external glow still
    // show the prediction, but no clickable window chip is injected (the chip
    // shifted the row layout and its click focused a window, which read as
    // "the dock randomly switches windows" while the model was still noisy).
    if (options?.surfacePredictedWindow === false) return null;
    const target = predictionState.highlightedAppId;
    if (!target) return null;

    // Resolve against ALL live windows — the same-app guard inside
    // predictedWindowForTarget ensures only the predicted app's window matches,
    // so a window from another app can never be picked.
    const windows = interactables.value ?? [];
    const win = predictedWindowForTarget(target, windows);
    if (!win) return null;

    // Find the dock item that owns this window so the chip renders beside it;
    // null when the window has no dock item (unpinned/companion window) — the
    // chip then mounts at the center row.
    const allItems: SwItem[] = [
      ...visibleGroupedItems.left,
      ...visibleGroupedItems.center,
      ...visibleGroupedItems.right,
    ];
    const owner =
      allItems
        .filter((i): i is AppOrFileWegItem => i.type === "AppOrFile")
        .find((i) => getWindowsForItem(i, windows).some((w) => w.hwnd === win.hwnd)) ?? null;
    return { item: owner, window: win };
  });

  // Which row the predicted window belongs to (so it renders next to its icon;
  // center row when the owner has no visible dock slot).
  const predictedSurfaceRow = $derived.by((): "left" | "center" | "right" | null => {
    const surf = predictedSurface;
    if (!surf) return null;
    if (!surf.item) return "center";
    if (visibleGroupedItems.left.includes(surf.item)) return "left";
    if (visibleGroupedItems.center.includes(surf.item)) return "center";
    if (visibleGroupedItems.right.includes(surf.item)) return "right";
    return "center";
  });

  const itemIndexById = $derived.by(() => {
    const map = new Map<string, number>();
    dockState.items.forEach((item, i) => map.set(item.id, i));
    return map;
  });

  // owner identity of the dock body for the dock popup hard gate
  const DOCK_ROOT_OWNER_KEY = "dock-root";

  function onContextMenu(e: MouseEvent) {
    const alignX = settingsState.popupAlignX;
    const alignY = settingsState.popupAlignY;
    const cursor = { x: e.clientX, y: e.clientY };
    dockPopups.openContextMenu(DOCK_ROOT_OWNER_KEY, { ...getSeelenWegMenu($t, cursor), alignX, alignY });
  }

  // A left click on the dock body (not on an item, items stop propagation of
  // their own clicks by handling them) is an explicit action that resolves an
  // open dock popup; the body-owned menu is only closed.
  function onClick(e: MouseEvent) {
    const target = e.target as Element | null;
    if (target?.closest("[data-weg-item], .weg-item, .weg-separator")) return;
    if (dockPopups.resolveLeftClick(DOCK_ROOT_OWNER_KEY) === "consumed") return;
    dockPopups.closePreview("dock-item-click");
  }

  function preventAutoscroll(e: MouseEvent) {
    if (e.button === 1) e.preventDefault();
  }

  function onWheel(e: WheelEvent & { currentTarget: HTMLElement }) {
    const container = e.currentTarget;
    // the scrollbar is hidden, so map the vertical wheel to horizontal scroll; leave touchpad
    // horizontal swipes and vertical docks to the native behavior
    if (!isHorizontal || e.deltaY === 0 || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return;
    if (container.scrollWidth <= container.clientWidth) return;
    e.preventDefault();
    const unit = e.deltaMode === WheelEvent.DOM_DELTA_LINE
      ? 16
      : e.deltaMode === WheelEvent.DOM_DELTA_PAGE
      ? container.clientWidth
      : 1;
    container.scrollLeft += e.deltaY * unit;
  }

  function handleDragOver(event: any) {
    const temp = dockState.items.map((item) => item.id);
    const newIds = move(temp, event);
    dockState.items = newIds.map((id) => dockState.items.find((item) => item.id === id)!);
  }

  function handleDragStart() {
    setDockIsDraggingItem(true);
  }

  function handleDragEnd() {
    setDockIsDraggingItem(false);
  }

  // External prediction glow: attach pointer tracking once the dock root is
  // mounted (the glow hides while the pointer is over the dock so hover
  // tooltips own the tooltip window).
  let dockRootEl: HTMLElement | null = $state(null);
  $effect(() => {
    const el = dockRootEl;
    if (!el) return;
    return attachPredictionGlow(el);
  });
</script>

<div
  role="toolbar"
  tabindex="0"
  bind:this={dockRootEl}
  data-motion-preset={settingsState.allByWidget["@seelen/window-manager"]?.animations?.enabled ? settingsState.allByWidget["@seelen/window-manager"].animations.easeFunction : "Off"}
  data-has-margin={!!settings?.margin}
  data-size={settings?.mode === SeelenWegMode.FullWidth ? "full-width" : "min-content"}
  data-apps-menu-open={startMenuOpen ? "true" : "false"}
  class="taskbar {settingsState.position.toLowerCase()}"
  class:horizontal={isHorizontal}
  class:vertical={!isHorizontal}
  class:hidden={dockShouldBeHidden.value}
  oncontextmenu={onContextMenu}
  onclick={onClick}
  onmousedown={preventAutoscroll}
  onkeypress={() => {}}
>
  <BackgroundByLayers />
  <!-- Predictive Dock debug overlay (PD-Frontend, 2026-10-26) -->
  <PredictionOverlay />
  <div class="weg-items-container" {@attach attachDockMagnification} onwheel={onWheel}>
    <DragDropProvider
      {manager}
      onDragStart={handleDragStart}
      onDragOver={handleDragOver}
      onDragEnd={handleDragEnd}
    >
      <div class="weg-items">
        {#if isEmpty}
          <span class="weg-empty-state-label">{$t("weg.empty")}</span>
        {:else}
          <DockItemsGroup
            id="left"
            items={visibleGroupedItems.left}
            {itemIndexById}
            {allWindows}
            composerAfterFirst={npilot.enabled && npilot.side === "left"}
            predictedWindow={predictedSurfaceRow === "left" ? predictedSurface?.window : null}
          />
          <DockItemsGroup
            id="center"
            items={visibleGroupedItems.center}
            {itemIndexById}
            {allWindows}
            composerAfterFirst={npilot.enabled && npilot.side === "center"}
            predictedWindow={predictedSurfaceRow === "center" ? predictedSurface?.window : null}
          />
          <DockItemsGroup
            id="right"
            items={visibleGroupedItems.right}
            {itemIndexById}
            {allWindows}
            composerAfterFirst={npilot.enabled && npilot.side === "right"}
            predictedWindow={predictedSurfaceRow === "right" ? predictedSurface?.window : null}
          />
        {/if}
      </div>

      <DragOverlay>
        {#snippet children(source)}
          {@const overlayItem = dockState.items.find((c) => c.id === source.id)}
          {#if overlayItem}
            <WegItemSwitch item={overlayItem} isOverlay {allWindows} />
          {/if}
        {/snippet}
      </DragOverlay>
    </DragDropProvider>
  </div>
</div>
