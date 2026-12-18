import { settingsState } from "./settings.svelte.ts";
import { dockIsDragging, dockShouldBeHidden } from "./hidden.svelte.ts";
import { dockState } from "./items.svelte.ts";
import { windowsState } from "./windows.svelte.ts";
import { dockPopups } from "../dockPopups.svelte.ts";
import {
  computeItemWaveTransform,
  isPointerInsideItem,
  type DockEdge,
  type ItemMetric,
} from "./magnificationMath.ts";

let _reducedMotion = $state(
  typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
    : false,
);
let _extremePerformance = $state(
  typeof document !== "undefined"
    ? document.documentElement.dataset.performanceMode === "Extreme"
    : false,
);
let _waveActive = $state(false);

const _wmMotionDisabled = $derived.by(() => {
  const anim = settingsState.allByWidget["@seelen/window-manager"]?.animations;
  return anim ? anim.enabled === false : false;
});

const _motionDisabled = $derived(
  _reducedMotion || _extremePerformance || _wmMotionDisabled,
);

$effect.root(() => {
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    _reducedMotion = mq.matches;
    const onMqChange = (event: MediaQueryListEvent) => {
      _reducedMotion = event.matches;
    };
    mq.addEventListener("change", onMqChange);
  }

  if (typeof document !== "undefined" && typeof MutationObserver !== "undefined") {
    const root = document.documentElement;
    _extremePerformance = root.dataset.performanceMode === "Extreme";
    const observer = new MutationObserver(() => {
      _extremePerformance = root.dataset.performanceMode === "Extreme";
    });
    observer.observe(root, {
      attributes: true,
      attributeFilter: ["data-performance-mode"],
    });
  }
});

class DockMotionState {
  get isReducedMotion(): boolean {
    return _reducedMotion;
  }

  get isExtremePerformance(): boolean {
    return _extremePerformance;
  }

  get isMotionDisabled(): boolean {
    return _motionDisabled;
  }

  get isWaveActive(): boolean {
    return _waveActive;
  }
}

export const dockMotionState = new DockMotionState();

interface CachedWaveItem extends ItemMetric {
  el: HTMLElement;
  currentWeight: number;
  lastScale: number;
  lastTx: number;
  lastTy: number;
  lastZ: number;
  hasVars: boolean;
}

function clearWaveProperties(item: CachedWaveItem): void {
  if (!item.hasVars) return;
  item.el.style.removeProperty("--weg-wave-scale");
  item.el.style.removeProperty("--weg-wave-tx");
  item.el.style.removeProperty("--weg-wave-ty");
  item.el.style.removeProperty("--weg-wave-z");
  item.lastScale = 1;
  item.lastTx = 0;
  item.lastTy = 0;
  item.lastZ = 0;
  item.hasVars = false;
}

function toDockEdge(position: string): DockEdge {
  switch (position) {
    case "Top":
      return "Top";
    case "Left":
      return "Left";
    case "Right":
      return "Right";
    default:
      return "Bottom";
  }
}

/**
 * Svelte 5 `{@attach}` handler for `.weg-items-container`.
 * Drives a zero-layout-thrash, rAF-throttled Gaussian magnification wave across
 * `[data-weg-magnify]` dock item overlays using GPU-composited CSS custom properties,
 * and tracks `data-scrollable` overflow so un-scrolled docks stay unclipped.
 */
export function attachDockMagnification(container: HTMLElement): () => void {
  const stateByElement = new WeakMap<HTMLElement, CachedWaveItem>();
  let cachedItems: CachedWaveItem[] = [];
  let metricsDirty = true;
  let pointerActive = false;
  let pointerMain = 0;
  let hoveredEl: HTMLElement | null = null;
  let rafId: number | null = null;
  let lastFrameAt = 0;

  function updateScrollableState(): void {
    const edge = toDockEdge(settingsState.position);
    const horizontal = edge === "Top" || edge === "Bottom";
    const scrollable = horizontal
      ? container.scrollWidth > container.clientWidth + 1
      : container.scrollHeight > container.clientHeight + 1;
    if (scrollable) {
      if (container.dataset.scrollable !== "true") {
        container.dataset.scrollable = "true";
      }
    } else if ("scrollable" in container.dataset) {
      delete container.dataset.scrollable;
    }
  }

  function refreshMetrics(): void {
    const edge = toDockEdge(settingsState.position);
    const horizontal = edge === "Top" || edge === "Bottom";
    const elements = container.querySelectorAll<HTMLElement>("[data-weg-magnify]");
    const next: CachedWaveItem[] = [];

    for (let i = 0; i < elements.length; i += 1) {
      const el = elements.item(i);
      if (!el) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) continue;

      const mainCenter = horizontal ? rect.left + rect.width / 2 : rect.top + rect.height / 2;
      const mainSize = horizontal ? rect.width : rect.height;
      const crossSize = horizontal ? rect.height : rect.width;

      const existing = stateByElement.get(el);
      if (existing) {
        existing.mainCenter = mainCenter;
        existing.mainSize = mainSize;
        existing.crossSize = crossSize;
        next.push(existing);
      } else {
        const entry: CachedWaveItem = {
          el,
          mainCenter,
          mainSize,
          crossSize,
          currentWeight: 0,
          lastScale: 1,
          lastTx: 0,
          lastTy: 0,
          lastZ: 0,
          hasVars: false,
        };
        stateByElement.set(el, entry);
        next.push(entry);
      }
    }

    cachedItems = next;
    metricsDirty = false;
  }

  function cancelFrame(): void {
    if (rafId !== null) {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
    lastFrameAt = 0;
  }

  function resetAllImmediate(): void {
    cancelFrame();
    pointerActive = false;
    hoveredEl = null;
    for (const item of cachedItems) {
      item.currentWeight = 0;
      if (item.el.isConnected) {
        clearWaveProperties(item);
      }
    }
    _waveActive = false;
  }

  function resolveHoveredElement(e: PointerEvent, mainCoord: number): HTMLElement | null {
    const direct = (e.target as Element | null)?.closest<HTMLElement>("[data-weg-magnify]") ?? null;
    if (direct && container.contains(direct)) {
      return direct;
    }
    if (metricsDirty) {
      refreshMetrics();
    }
    for (const item of cachedItems) {
      if (item.el.isConnected && isPointerInsideItem(mainCoord, item)) {
        return item.el;
      }
    }
    return null;
  }

  function shouldPauseWave(): boolean {
    return (
      _motionDisabled ||
      dockIsDragging.value ||
      dockPopups.isContextMenuOpen ||
      dockShouldBeHidden.value
    );
  }

  function step(now: number): void {
    rafId = null;

    if (shouldPauseWave()) {
      resetAllImmediate();
      return;
    }

    if (metricsDirty) {
      refreshMetrics();
    }

    const edge = toDockEdge(settingsState.position);
    const baseItemSize = Math.max(16, Number(settingsState.value?.size) || 40);

    const dt = lastFrameAt > 0
      ? Math.min(0.05, Math.max(0.001, (now - lastFrameAt) / 1000))
      : 1 / 60;
    lastFrameAt = now;

    const speed = pointerActive ? 26 : 18;
    const alpha = 1 - Math.exp(-speed * dt);

    let anyActive = false;
    let needsMoreFrames = false;

    for (const item of cachedItems) {
      if (!item.el.isConnected) continue;

      const targetWeight = pointerActive && item.el === hoveredEl ? 1 : 0;

      const diff = targetWeight - item.currentWeight;
      if (Math.abs(diff) < 0.002) {
        item.currentWeight = targetWeight;
      } else {
        item.currentWeight += diff * alpha;
        needsMoreFrames = true;
      }

      if (item.currentWeight > 0.002) {
        anyActive = true;
      }

      const sample = computeItemWaveTransform({
        pointerMain,
        item,
        baseItemSize,
        edge,
        weightOverride: item.currentWeight,
      });

      if (sample.weight <= 0) {
        clearWaveProperties(item);
      } else {
        if (!item.hasVars || item.lastScale !== sample.scale) {
          item.el.style.setProperty("--weg-wave-scale", String(sample.scale));
          item.lastScale = sample.scale;
        }
        if (!item.hasVars || item.lastTx !== sample.tx) {
          item.el.style.setProperty("--weg-wave-tx", `${sample.tx}px`);
          item.lastTx = sample.tx;
        }
        if (!item.hasVars || item.lastTy !== sample.ty) {
          item.el.style.setProperty("--weg-wave-ty", `${sample.ty}px`);
          item.lastTy = sample.ty;
        }
        if (!item.hasVars || item.lastZ !== sample.z) {
          if (sample.z > 0) {
            item.el.style.setProperty("--weg-wave-z", String(sample.z));
          } else {
            item.el.style.removeProperty("--weg-wave-z");
          }
          item.lastZ = sample.z;
        }
        item.hasVars = true;
      }
    }

    _waveActive = anyActive;

    if (needsMoreFrames) {
      rafId = requestAnimationFrame(step);
    } else {
      lastFrameAt = 0;
    }
  }

  function scheduleFrame(): void {
    if (rafId === null) {
      rafId = requestAnimationFrame(step);
    }
  }

  function onPointerEnter(e: PointerEvent): void {
    metricsDirty = true;
    if (e.pointerType === "touch") return;
    if (shouldPauseWave()) {
      resetAllImmediate();
      return;
    }
    const edge = toDockEdge(settingsState.position);
    const horizontal = edge === "Top" || edge === "Bottom";
    pointerMain = horizontal ? e.clientX : e.clientY;
    hoveredEl = resolveHoveredElement(e, pointerMain);
    pointerActive = true;
    scheduleFrame();
  }

  function onPointerMove(e: PointerEvent): void {
    if (e.pointerType === "touch") return;
    if (shouldPauseWave()) {
      resetAllImmediate();
      return;
    }
    const edge = toDockEdge(settingsState.position);
    const horizontal = edge === "Top" || edge === "Bottom";
    pointerMain = horizontal ? e.clientX : e.clientY;
    hoveredEl = resolveHoveredElement(e, pointerMain);
    pointerActive = true;
    scheduleFrame();
  }

  function onPointerLeave(): void {
    pointerActive = false;
    hoveredEl = null;
    if (_waveActive || cachedItems.some((item) => item.currentWeight > 0 || item.hasVars)) {
      scheduleFrame();
    }
  }

  function onScroll(): void {
    metricsDirty = true;
    if (pointerActive) {
      scheduleFrame();
    }
  }

  container.addEventListener("pointerenter", onPointerEnter, { passive: true });
  container.addEventListener("pointermove", onPointerMove, { passive: true });
  container.addEventListener("pointerleave", onPointerLeave, { passive: true });
  container.addEventListener("pointercancel", onPointerLeave, { passive: true });
  container.addEventListener("scroll", onScroll, { passive: true });
  window.addEventListener("blur", onPointerLeave);

  const resizeObserver = new ResizeObserver(() => {
    metricsDirty = true;
    updateScrollableState();
    if (pointerActive) {
      scheduleFrame();
    }
  });
  resizeObserver.observe(container);
  const itemsRoot = container.querySelector<HTMLElement>(".weg-items");
  if (itemsRoot) {
    resizeObserver.observe(itemsRoot);
  }

  const cleanupEffects = $effect.root(() => {
    $effect(() => {
      const paused =
        _motionDisabled ||
        dockIsDragging.value ||
        dockPopups.isContextMenuOpen ||
        dockShouldBeHidden.value;
      if (paused) {
        resetAllImmediate();
      }
    });

    $effect(() => {
      void dockState.items;
      void windowsState.dockWindows;
      void settingsState.position;
      void settingsState.value?.size;
      void settingsState.value?.spaceBetweenItems;
      void settingsState.value?.padding;
      void settingsState.value?.mode;
      void settingsState.value?.showWindowTitle;
      void settingsState.value?.splitWindows;
      metricsDirty = true;
      queueMicrotask(updateScrollableState);
      if (pointerActive && !shouldPauseWave()) {
        scheduleFrame();
      }
    });
  });

  updateScrollableState();

  return () => {
    cleanupEffects();
    resizeObserver.disconnect();
    container.removeEventListener("pointerenter", onPointerEnter);
    container.removeEventListener("pointermove", onPointerMove);
    container.removeEventListener("pointerleave", onPointerLeave);
    container.removeEventListener("pointercancel", onPointerLeave);
    container.removeEventListener("scroll", onScroll);
    window.removeEventListener("blur", onPointerLeave);
    resetAllImmediate();
  };
}
