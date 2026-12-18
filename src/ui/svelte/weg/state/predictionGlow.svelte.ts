// ===== Predictive Dock — external glow controller (PD-Frontend, 2026-10-30) =====
// Renders the prediction halo OUTSIDE the dock webview by driving the single
// `@seelen/tooltip` presenter in its glow mode (spec
// docs/v2/predictive_dock_next_focus.md §13 visualization; presenter state in
// src/ui/svelte/tooltip/state.svelte.ts).
//
// Why: the dock webview window is exactly the dock-bar size and `.weg-item`
// clips overflow, so the in-dock halo can never extend beyond the bar. The
// tooltip window is a SEPARATE transparent, click-through, always-on-top
// webview positioned with physical screen coordinates — the halo rendered
// there is unclipped and can breathe far outside the dock bounds.
//
// Lifecycle rules (mirror the in-dock visuals in
// src/ui/svelte/weg/components/items/*.svelte):
//   * glow shows when a strength band is active AND the pointer is NOT over
//     the dock (hover tooltips own the tooltip window while the user works
//     with the bar) AND the dock itself is visible;
//   * the glow target is the element that currently renders the in-dock halo
//     (`.weg-item-prediction-halo[data-band]`) — app icon or predicted-window
//     chip — so the external glow always matches what the dock highlights;
//   * the presenter re-keys on band, so band upgrades replay the
//     pulse/shimmer choreography;
//   * the glow is suppressed while the dock is hidden (fullscreen/auto-hide).

import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
import { Alignment, type WidgetId } from "@seelen-ui/lib/types";
import { predictionState } from "./prediction.svelte.ts";
import { dockShouldBeHidden } from "./hidden.svelte.ts";

const TOOLTIP_WIDGET_ID = "@seelen/tooltip" as WidgetId;
const GLOW_SESSION = "pd-glow";
const ORIGIN_TTL_MS = 2000;

// ── DOM → screen coordinate conversion (mirror of previewWidget.ts) ────────
// DOM getBoundingClientRect() is CSS px relative to the webview viewport; the
// authoritative screen origin is window.innerPosition() + webview.position()
// (physical px). Pipeline: CSS rect × devicePixelRatio → webview-local
// physical → + screen origin → absolute screen rect.

interface ScreenOrigin {
  x: number;
  y: number;
  at: number;
}

let screenOriginCache: ScreenOrigin | null = null;

Widget.self.onMoved(() => {
  screenOriginCache = null;
});

async function readScreenOrigin(): Promise<{ x: number; y: number }> {
  const webview = Widget.self.webview;
  const window = Widget.self.window;
  const [webviewPos, windowInnerPos] = await Promise.all([
    webview.position().catch(() => null),
    window.innerPosition().catch(() => null),
  ]);
  if (windowInnerPos && webviewPos) {
    return { x: windowInnerPos.x + webviewPos.x, y: windowInnerPos.y + webviewPos.y };
  }
  if (windowInnerPos) {
    return { x: windowInnerPos.x, y: windowInnerPos.y };
  }
  return { x: 0, y: 0 };
}

async function getScreenOrigin(): Promise<{ x: number; y: number }> {
  const now = Date.now();
  const cached = screenOriginCache;
  if (cached && now - cached.at < ORIGIN_TTL_MS) {
    return cached;
  }
  const fresh = await readScreenOrigin();
  screenOriginCache = { ...fresh, at: now };
  return fresh;
}

async function itemScreenRect(el: HTMLElement): Promise<{ centerX: number; centerY: number; itemSize: number } | null> {
  const css = el.getBoundingClientRect();
  if (css.width <= 0 || css.height <= 0) return null;
  const dpr = globalThis.devicePixelRatio || 1;
  const origin = await getScreenOrigin();
  const left = origin.x + css.left * dpr;
  const top = origin.y + css.top * dpr;
  const right = left + css.width * dpr;
  const bottom = top + css.height * dpr;
  return {
    centerX: (left + right) / 2,
    centerY: (top + bottom) / 2,
    // surface size is defined in CSS px of the dock webview; the tooltip
    // webview shares the monitor scale factor, so CSS px are comparable.
    itemSize: Math.max(css.width, css.height),
  };
}

// ── tooltip trigger (glow mode) ────────────────────────────────────────────

let glowGeneration = 0;
// Perf gate (2026-10-30): the backend re-scores every ~1.5 s and the band
// rarely changes, so re-invoking the tooltip on every recompute would spam a
// webview IPC each time. Only re-trigger when the band or the anchor actually
// moved; strength alone is cosmetic (the presenter re-keys on band).
let lastShownKey: string | null = null;

async function showGlow(el: HTMLElement, band: string, strength: number): Promise<void> {
  const generation = ++glowGeneration;
  const rect = await itemScreenRect(el);
  if (generation !== glowGeneration || !rect) return;
  const key = `${band}|${Math.round(rect.itemSize)}|${Math.round(rect.centerX)}|${Math.round(rect.centerY)}`;
  if (lastShownKey === key) return;
  lastShownKey = key;
  invoke(SeelenCommand.TriggerWidget, {
    payload: {
      id: TOOLTIP_WIDGET_ID,
      desiredPosition: { x: Math.round(rect.centerX), y: Math.round(rect.centerY) },
      alignX: Alignment.Center,
      alignY: Alignment.Center,
      customArgs: {
        show: true,
        mode: "glow",
        session: GLOW_SESSION,
        band,
        strength,
        itemSize: Math.round(rect.itemSize),
      },
    },
  }).catch(() => {});
}

function hideGlow(): void {
  glowGeneration++;
  lastShownKey = null;
  invoke(SeelenCommand.TriggerWidget, {
    payload: {
      id: TOOLTIP_WIDGET_ID,
      customArgs: { show: false, session: GLOW_SESSION },
    },
  }).catch(() => {});
}

// ── pointer + dock-visibility gating ───────────────────────────────────────

let pointerOverDock = $state(false);

export function attachPredictionGlow(root: HTMLElement): () => void {
  const onEnter = () => {
    pointerOverDock = true;
    hideGlow();
  };
  const onLeave = () => {
    pointerOverDock = false;
  };
  root.addEventListener("pointerenter", onEnter);
  root.addEventListener("pointerleave", onLeave);
  return () => {
    root.removeEventListener("pointerenter", onEnter);
    root.removeEventListener("pointerleave", onLeave);
  };
}

// ── reactive driver ────────────────────────────────────────────────────────
// Re-evaluates whenever the prediction state, the dock visibility or the
// pointer position changes. The prediction updates arrive ~every 1.5 s
// (backend recompute period), so the glow tracks strength changes naturally.

$effect.root(() => {
  $effect(() => {
    const band = predictionState.strengthBand;
    const target = predictionState.highlightedAppId;
    const dockHidden = dockShouldBeHidden.value;
    const suppressed = pointerOverDock;
    // Full disable: when predictiveDock.enabled is off, the predictor must be
    // completely inert — no glow, no tooltip IPC, no tracking. This mirrors the
    // backend kill (worker/collector/neural all exit on disable).
    const featureEnabled = predictionState.enabled;
    void target;
    void band;
    void dockHidden;
    void suppressed;
    void featureEnabled;

    if (!featureEnabled || !band || dockHidden || suppressed || predictionState.shadowOnly) {
      hideGlow();
      return;
    }

    // The element currently rendering the in-dock halo IS the predicted
    // target (app icon or predicted-window chip) — mirror it externally.
    const halo = document.querySelector<HTMLElement>(".weg-item-prediction-halo[data-band]");
    const item = halo?.closest<HTMLElement>(".weg-item, .weg-item-predicted-window");
    if (!item || !item.isConnected) {
      hideGlow();
      return;
    }
    void showGlow(item, band, predictionState.highlightStrength);
  });
});
