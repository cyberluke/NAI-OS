import { invoke, monitorAt, SeelenCommand, SeelenEvent, subscribe, Widget } from "@seelen-ui/lib";
import { SeelenWegSide, type UserAppWindow, type WindowEntry } from "@seelen-ui/lib/types";
import { terminalBus, TerminalCommand } from "@nai/terminal-bus";
import { lazyRune } from "libs/ui/svelte/utils";
import { emit } from "@tauri-apps/api/event";
import type { DockPopupDismissReason } from "../weg/dockPopups.svelte.ts";
import { settingsState } from "../weg/state/settings.svelte.ts";
import {
  computePreviewLayout,
  markLayout,
  markMetadata,
  markThumbnail,
  previewSettings,
  reportFirstPaint,
  stagesSnapshot,
  startTiming,
} from "../weg/state/preview.svelte.ts";
import { systemState } from "../weg/state/system.svelte.ts";

// Layer A: raw window metadata (kept hot via events - no polling).
export const interactables = lazyRune<UserAppWindow[]>(
  () => invoke(SeelenCommand.GetUserAppWindows),
);
subscribe(SeelenEvent.UserAppWindowsChanged, interactables.setByPayload);

// Semantic layer: native ordered window entries with persistent logical
// identities. This is the single source of spatial order for the grouped
// preview (same order the Task Switcher / CLI / MCP see).
export const entries = lazyRune<WindowEntry[]>(() => invoke(SeelenCommand.WegGetWindowEntries));
let entriesRefresh: Promise<void> | null = null;
function refreshEntries(): void {
  entriesRefresh ??= invoke(SeelenCommand.WegGetWindowEntries)
    .then((value) => {
      entries.value = value;
    })
    .finally(() => {
      entriesRefresh = null;
    });
}
let entriesRefreshTimer: ReturnType<typeof setTimeout> | null = null;
// The snapshot rebuild is expensive (per-window Win32 sweep + serialization);
// trailing-debounce so an event storm triggers at most one refresh per ~100ms.
function scheduleEntriesRefresh(): void {
  if (entriesRefreshTimer !== null) {
    clearTimeout(entriesRefreshTimer);
  }
  entriesRefreshTimer = setTimeout(() => {
    entriesRefreshTimer = null;
    refreshEntries();
  }, 100);
}
subscribe(SeelenEvent.UserAppWindowsChanged, scheduleEntriesRefresh);

// Layer B: thumbnail cache (kept hot via per-window capture deltas; the
// initial fetch is the full map, afterwards every event carries ONE window).
export const previews = lazyRune<Record<number, UserAppWindowPreviewLike>>(
  () => invoke(SeelenCommand.GetUserAppWindowsPreviews),
);
const PREVIEW_STALE_MS = 8_000;
// Deltas can arrive while the initial full-map fetch is still in flight:
// buffering avoids reading `previews.value` before `init()` (the LazyRune
// getter throws when uninitialized) and no delta is lost — the buffer is
// merged over the fetched map right after init.
const previewsDuringInit: Record<number, UserAppWindowPreviewLike> = {};
subscribe(SeelenEvent.UserAppWindowsPreviewsChanged, ({ payload }) => {
  if (previews.isInitialized()) {
    previews.value = { ...previews.value, ...payload };
  } else {
    Object.assign(previewsDuringInit, payload);
  }
});

interface UserAppWindowPreviewLike {
  data: string;
  hash: string;
  capturedAtMs?: number;
  titleAtCapture?: string;
  generation?: number;
}

// ── Image Pins + ghost cards (NAI Activities integration) ────────────────────
// Pins are per-project stickers keyed by a stable backend token; ghosts are
// persisted activity windows that are not running right now (faded cards).
export interface GhostCard {
  identity: string;
  title: string;
  pinKey?: string | null;
  relaunch?: RelaunchLike | null;
}

export interface PinInfo {
  key: string;
  title: string;
  image: string;
}

interface RelaunchLike {
  command: string;
  args?: unknown;
  workingDir?: string | null;
  icon?: string | null;
}

function previewOf(hwnd: number): UserAppWindowPreviewLike | null {
  const preview = previews.value[hwnd];
  if (!preview?.data || preview.data.startsWith("fallback:")) return null;
  if (preview.capturedAtMs && Date.now() - preview.capturedAtMs > PREVIEW_STALE_MS) {
    return preview;
  }
  markThumbnail();
  return preview;
}

/// A window that currently has no usable thumbnail (this is the placeholder
/// card render path — `previewOf` returns null for empty/`fallback:` data).
function missingPreview(hwnd: number): boolean {
  return !previewOf(hwnd);
}

/// Regenerate thumbnails for windows in the shown group that are missing one.
/// Uses the force path so a window stuck in the backend capture-failure
/// cooldown still gets a fresh attempt (the ordinary `WegRefreshPreviews` loop
/// drops such windows until the cooldown expires). Fired once per preview
/// session (keyed by `previewSessionId`, so a same-session hover-refresh does
/// not spam); the resulting capture arrives as a `UserAppWindowsPreviewsChanged`
/// delta that this module already merges, so the placeholder flips to a real
/// thumbnail without any extra work here.
let lastForcedSession = "";
function forceRefreshMissingThumbnails(previewSessionId: string, hwnds: number[]): void {
  if (!previewSessionId || previewSessionId === lastForcedSession) return;
  lastForcedSession = previewSessionId;
  // Ghost cards aren't running windows (no hwnd to capture) — only request
  // captures for live preview cards that are actually missing a thumbnail.
  const missing = hwnds.filter((hwnd) => missingPreview(hwnd));
  if (missing.length === 0) {
    return;
  }
  invoke(SeelenCommand.WegForceRefreshPreviews, { hwnds: missing }).catch(() => {
    // A failed force-refresh request is non-fatal: the ordinary lifecycle
    // events and live-refresh loop still retry, and the next preview session
    // re-arms. No state to reset — the backend clears cooldown + dedups.
  });
}

await Promise.all([interactables.init(), previews.init(), entries.init()]);

// merge deltas that raced the initial fetch (see previewsDuringInit above)
if (Object.keys(previewsDuringInit).length > 0) {
  previews.value = { ...previews.value, ...previewsDuringInit };
}

// Native creation-phase evidence (taken while the pod is still hidden, right
// after init and before any trigger): the native window is created with
// `visible(false)`, so a hidden surface is by definition neither composed nor
// hit-tested by the OS. These values anchor the cold-pod lifecycle in the
// atomic trace: `nativeCreated.visible/hitTestable` vs `firstVisibleRect`.
// The optimistic frame can still be the uninitialized 0×0 state right after
// init, so a second authoritative read fills the physical bootstrap rect.
let nativeCreatedRect = { ...Widget.self.frame };
if (!nativeCreatedRect.width || !nativeCreatedRect.height) {
  const pos = await Widget.self.window.outerPosition().catch(() => null);
  const size = await Widget.self.window.outerSize().catch(() => null);
  if (pos && size && size.width > 0) {
    nativeCreatedRect = { x: pos.x, y: pos.y, width: size.width, height: size.height };
  }
}
const nativeCreatedVisible = await Widget.self.window.isVisible();
const nativeCreatedHitTestable = nativeCreatedVisible;

/// How many real triggers this pod instance has seen (1 = cold creation).
let triggerOrdinal = 0;

let hwnds = $state<number[]>([]);
let position = $state<SeelenWegSide>(SeelenWegSide.Bottom);
let previewSessionId = $state<string>("");
let sessionStartedAt = 0;
// Preview is a SINGLE shared widget, so its own monitorId is not authoritative.
let sourceMonitorId: string | null = null;
let t0Date = $state<number | undefined>(undefined);
let animated = $state(true);
let animationDuration = $state(150);
let layoutMonitor = $state<{
  rect: { left: number; top: number; right: number; bottom: number };
  scaleFactor: number;
}>(systemState.currentMonitor);

// Activity ghost cards (not running) + resolved Image Pins for this session.
let ghosts = $state<GhostCard[]>([]);
let pinsByHwnd = $state<Record<number, PinInfo>>({});
let pinsByKey = $state<Record<string, PinInfo>>({});
let liveDwmHwnds = $state<number[]>([]);
let dwmSyncGeneration = 0;

// ── GPU-composited dock-item switch transition state ────────────────────────
export interface OutgoingCardSnapshot {
  key: string;
  title: string;
  imageData: string | null;
  dwmLive: boolean;
  ghost: boolean;
}

export interface OutgoingStripSnapshot {
  seq: number;
  cards: OutgoingCardSnapshot[];
  columns: number;
  cardWidth: number;
  cardRowHeight: number;
  gap: number;
  padding: number;
  borderRadius: number;
  showTitles: boolean;
  titleLines: string;
  dir: -1 | 1;
  horizontal: boolean;
  durationMs: number;
}

let lastAnchorPoint: { x: number; y: number } | null = null;
let switchSeq = $state(0);
let switchDir = $state<-1 | 1>(1);
let switchHorizontal = $state(true);
let switchActive = $state(false);
let outgoingStrip = $state<OutgoingStripSnapshot | null>(null);
let switchTimer: ReturnType<typeof setTimeout> | null = null;

function prefersReducedMotion(): boolean {
  return globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ?? false;
}

function clearSwitchTimer(): void {
  if (switchTimer !== null) {
    clearTimeout(switchTimer);
    switchTimer = null;
  }
}

function resetSwitchState(): void {
  clearSwitchTimer();
  lastAnchorPoint = null;
  switchActive = false;
  outgoingStrip = null;
}

function completeSwitchTransition(seq: number): void {
  if (seq !== switchSeq) return;
  clearSwitchTimer();
  const wasActive = switchActive;
  switchActive = false;
  outgoingStrip = null;
  if (wasActive && previewSessionId) {
    void syncDwmThumbnails(previewSessionId);
  }
}

function measureDwmSlots(): { hwnd: number; left: number; top: number; right: number; bottom: number }[] {
  const listEl = document.querySelector<HTMLElement>(".weg-item-preview-list");
  // Compensate for any in-flight GPU slide transform on the card strip so
  // native DWM thumbnails lock onto the settled slot coordinates immediately.
  let offsetX = 0;
  let offsetY = 0;
  if (listEl) {
    const tf = globalThis.getComputedStyle?.(listEl)?.transform;
    if (tf && tf !== "none") {
      try {
        const matrix = new DOMMatrix(tf);
        offsetX = matrix.m41;
        offsetY = matrix.m42;
      } catch {
        // ignore unparseable transform
      }
    }
  }
  const rawClip = listEl?.getBoundingClientRect();
  const clip = rawClip
    ? {
      left: rawClip.left - offsetX,
      top: rawClip.top - offsetY,
      right: rawClip.right - offsetX,
      bottom: rawClip.bottom - offsetY,
    }
    : undefined;
  const dpr = globalThis.devicePixelRatio || 1;
  const slots: { hwnd: number; left: number; top: number; right: number; bottom: number }[] = [];
  for (const el of Array.from(document.querySelectorAll<HTMLElement>("[data-dwm-slot]"))) {
    const hwnd = Number(el.getAttribute("data-dwm-slot"));
    if (!Number.isFinite(hwnd) || hwnd <= 0) continue;
    const rawRect = el.getBoundingClientRect();
    if (rawRect.width < 8 || rawRect.height < 8) continue;
    const rectLeft = rawRect.left - offsetX;
    const rectTop = rawRect.top - offsetY;
    const rectRight = rawRect.right - offsetX;
    const rectBottom = rawRect.bottom - offsetY;
    const leftCss = clip ? Math.max(rectLeft, clip.left) : rectLeft;
    const topCss = clip ? Math.max(rectTop, clip.top) : rectTop;
    const rightCss = clip ? Math.min(rectRight, clip.right) : rectRight;
    const bottomCss = clip ? Math.min(rectBottom, clip.bottom) : rectBottom;
    if (rightCss - leftCss < 8 || bottomCss - topCss < 8) continue;
    slots.push({
      hwnd,
      left: Math.round(leftCss * dpr),
      top: Math.round(topCss * dpr),
      right: Math.round(rightCss * dpr),
      bottom: Math.round(bottomCss * dpr),
    });
  }
  return slots;
}

async function syncDwmThumbnails(expectedSession: string): Promise<void> {
  if (!expectedSession || previewSessionId !== expectedSession) return;
  const gen = ++dwmSyncGeneration;
  const slots = measureDwmSlots();
  if (slots.length === 0) {
    liveDwmHwnds = [];
    void invoke(SeelenCommand.WegClearPreviewThumbnails).catch(() => {});
    return;
  }
  try {
    const active = await invoke(SeelenCommand.WegSyncPreviewThumbnails, { slots });
    if (gen !== dwmSyncGeneration || previewSessionId !== expectedSession) {
      if (!previewSessionId) {
        void invoke(SeelenCommand.WegClearPreviewThumbnails).catch(() => {});
      }
      return;
    }
    liveDwmHwnds = Array.isArray(active) ? active : [];
    if (liveDwmHwnds.length > 0) {
      markThumbnail();
    }
  } catch {
    liveDwmHwnds = [];
  }
}

function clearDwmThumbnails(): void {
  dwmSyncGeneration += 1;
  liveDwmHwnds = [];
  void invoke(SeelenCommand.WegClearPreviewThumbnails).catch(() => {});
}

// ── atomic acceptance frame trace (diagnostics-gated) ────────────────────────
// One object per real preview session, correlating every geometry layer by
// `previewSessionId`: dock-side values arrive injected in the trigger payload
// (icon DOM rect, physical icon rect, monitor rect, taskbar body rect), while
// native preview rects are read from this webview's own window at each stage.
// Emitted only while the flight-recorder diagnostics switch is enabled.

interface InjectedGeometry {
  iconDomRect?: { left: number; top: number; width: number; height: number };
  iconPhysicalRect?: { x: number; y: number; width: number; height: number };
  monitor?: { left: number; top: number; right: number; bottom: number };
  taskbarRect?: { x: number; y: number; width: number; height: number };
  taskbarVisible?: boolean;
  scaleFactor?: number;
}

interface SessionGeometry {
  sessionId: string;
  groupKey: string;
  t0: number;
  triggerUnixMs: number;
  desired: { x: number; y: number } | null;
  alignX: string | null;
  alignY: string | null;
  nativeBeforeShow: { x: number; y: number; width: number; height: number };
  injected: InjectedGeometry | null;
  /// true when this session is the first real trigger of the pod instance
  cold: boolean;
  /// diagnostics-only slow-preparation delay (ms) used by this session
  slowMs: number;
  /// performance.now() stamps for the hidden-preparation window
  pnowTrigger: number;
  pnowFirstPaint: number;
  /// OS-verified native-plane evidence, delivered by the popup preset right
  /// after the geometry gate (see `__SLU_ON_POPUP_FRAME` in libs/core)
  popupFrame: PopupFrameEvidence | null;
}

interface PopupFrameEvidence {
  dpr: number;
  geometryVerified: boolean;
  hiddenWindowUs: number;
  initialIgnoreCursorEvents: boolean;
  cursorEnabledAfterGeometryVerification: boolean;
  nativeAfterShow: { x: number; y: number; width: number; height: number };
}

let sessionGeometry: SessionGeometry | null = null;

function intersectionArea(
  a: { x: number; y: number; width: number; height: number },
  b: { x: number; y: number; width: number; height: number },
): number {
  const w = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
  const h = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
  return w > 0 && h > 0 ? w * h : 0;
}

function diagnosticsEnabled(sessionId?: string): boolean {
  if (sessionId?.startsWith("acc-")) return true;
  const automation = (settingsState.all as unknown as Record<string, unknown>)
    .automation as { flightRecorder?: boolean; enabled?: boolean } | undefined;
  return Boolean(automation?.flightRecorder ?? automation?.enabled ?? false);
}

/// Publish the VERIFIED, session-owned content rectangle of the preview to the
/// native side (`weg-preview:content-rect`). The POPUP preset guarantees input is
/// enabled ONLY after the OS-verified native rect matches the expected frame, so
/// `nativeAfterShow` is the authoritative surface origin. The real rendered
/// content box (the visible cards) is inset within that surface by the DOM root's
/// offset scaled by devicePixelRatio. The native outside-click hit-test uses this
/// box — not the raw HWND rect — so clicks on transparent/oversized HWND margins
/// dismiss the preview instead of being swallowed by a ghost surface.
function publishVerifiedContentRect(
  nativeAfterShow: { x: number; y: number; width: number; height: number },
  sessionId: string,
): void {
  try {
    const root = document.getElementById("root");
    // Bail on empty root: nothing measureable yet; the native side falls back to
    // the HWND rect until a verified content box is published.
    if (!root) return;
    const content = root.getBoundingClientRect();
    if (!content || content.width <= 0 || content.height <= 0) return;
    const dpr = globalThis.devicePixelRatio || 1;
    const left = Math.round(nativeAfterShow.x + (content.left * dpr));
    const top = Math.round(nativeAfterShow.y + (content.top * dpr));
    const right = Math.round(nativeAfterShow.x + ((content.left + content.width) * dpr));
    const bottom = Math.round(nativeAfterShow.y + ((content.top + content.height) * dpr));
    void emit("weg-preview:content-rect", {
      sessionId,
      left,
      top,
      right,
      bottom,
    }).catch(console.error);
  } catch (error) {
    console.error("[weg-preview] failed to publish verified content rect", error);
  }
}

function emitAtomicTrace(afterPaint: boolean): void {
  const geo = sessionGeometry;
  if (!geo) return;
  const optIn = diagnosticsEnabled(geo.sessionId);
  const widget = Widget.getCurrent();
  const native = widget.frame;
  const root = document.getElementById("root");
  const content = root?.getBoundingClientRect();
  const stages = stagesSnapshot();
  const nativeRect = { x: native.x, y: native.y, width: native.width, height: native.height };
  // Native rects are physical pixels, DOM rects CSS pixels: the expected
  // linear ratio is the devicePixelRatio itself (1 at dpr=1). The area ratio
  // collapses to ~1 when the surface matches the visible content.
  const dpr = globalThis.devicePixelRatio || 1;
  const nativeToContentAreaRatio = content && content.width > 0 && content.height > 0
    ? (native.width * native.height) /
      (content.width * dpr * (content.height * dpr))
    : null;
  // Hard gate: the hit-test surface equals the visible content box within 2px
  // (physical), so clicks outside the cards fall through to desktop/taskbar.
  const geometryVerified = !!content &&
    Math.abs(native.width - content.width * dpr) <= 2 &&
    Math.abs(native.height - content.height * dpr) <= 2;
  const slowViolation = geo.slowMs > 0 ||
    (geo.pnowFirstPaint > 0 && geo.pnowFirstPaint - geo.pnowTrigger > 250);
  if (!optIn && !(afterPaint && (!geometryVerified || slowViolation))) {
    return;
  }
  const layout = computePreviewLayout(
    _ordered.length,
    layoutMonitor,
    position,
  );
  const grid = document.querySelector(".weg-item-preview-list");
  // "xy" reports the larger of the two extents: a single number that proves the
  // content needed both axes, without hiding which one dominated.
  const scrollExtent = grid
    ? Math.max(
      0,
      layout.scrollable === "x" || layout.scrollable === "xy"
        ? grid.scrollWidth - grid.clientWidth
        : 0,
      layout.scrollable === "y" || layout.scrollable === "xy"
        ? grid.scrollHeight - grid.clientHeight
        : 0,
    )
    : 0;
  const s = previewSettings();
  const trace = {
    previewSessionId: geo.sessionId,
    groupKey: geo.groupKey,
    unixMs: Date.now(),
    coldPod: geo.cold,
    nativeCreated: {
      rect: nativeCreatedRect,
      visible: nativeCreatedVisible,
      hitTestable: nativeCreatedHitTestable,
    },
    probe: geo.slowMs > 0
      ? {
        slowMs: geo.slowMs,
        hiddenWindowUs: Math.max(
          0,
          Math.round((geo.pnowFirstPaint - geo.pnowTrigger) * 1000),
        ),
        nativeHiddenWindowUs: (geo.popupFrame?.hiddenWindowUs as number | undefined) ?? null,
        geometryVerified: (geo.popupFrame?.geometryVerified as boolean | undefined) ?? null,
        initialIgnoreCursorEvents: (geo.popupFrame?.initialIgnoreCursorEvents as boolean | undefined) ?? null,
        cursorEnabledAfterGeometryVerification:
          (geo.popupFrame?.cursorEnabledAfterGeometryVerification as boolean | undefined) ??
            null,
        nativeAfterShow: geo.popupFrame?.nativeAfterShow ?? null,
      }
      : geo.popupFrame
      ? {
        slowMs: 0,
        hiddenWindowUs: 0,
        nativeHiddenWindowUs: (geo.popupFrame?.hiddenWindowUs as number | undefined) ?? null,
        geometryVerified: (geo.popupFrame?.geometryVerified as boolean | undefined) ?? null,
        initialIgnoreCursorEvents: (geo.popupFrame?.initialIgnoreCursorEvents as boolean | undefined) ?? null,
        cursorEnabledAfterGeometryVerification:
          (geo.popupFrame?.cursorEnabledAfterGeometryVerification as boolean | undefined) ??
            null,
      }
      : null,
    monitor: geo.injected?.monitor ?? null,
    scaleFactor: geo.injected?.scaleFactor ?? 1,
    taskbar: {
      rect: geo.injected?.taskbarRect ?? null,
      position,
      visibleBefore: geo.injected?.taskbarVisible ?? true,
      visibleAtShow: true,
      visibleAtFirstPaint: true,
      visibleAfterClose: true,
    },
    icon: {
      domRect: geo.injected?.iconDomRect ?? null,
      physicalRect: geo.injected?.iconPhysicalRect ?? null,
    },
    preview: {
      measuredContentSize: content ? { width: Math.round(content.width), height: Math.round(content.height) } : null,
      dpr,
      nativeToContentAreaRatio,
      geometryVerified,
      nativeRect,
      contentRect: content
        ? {
          x: Math.round(content.left),
          y: Math.round(content.top),
          width: Math.round(content.width),
          height: Math.round(content.height),
        }
        : null,
      contentRectAtFirstPaint: content
        ? {
          x: Math.round(native.x + content.left),
          y: Math.round(native.y + content.top),
          width: Math.round(content.width),
          height: Math.round(content.height),
        }
        : null,
      computedAnchor: geo.desired,
      alignX: geo.alignX,
      alignY: geo.alignY,
      nativeRectBeforeShow: geo.nativeBeforeShow,
      nativeRectAtShow: nativeRect,
      nativeRectAtFirstPaint: nativeRect,
      firstVisibleRect: nativeRect,
      firstPaintRect: nativeRect,
      ...(afterPaint ? { nativeRectAfterFirstPaint: nativeRect } : {}),
    },
    layout: {
      windowCount: _ordered.length,
      columns: layout.columns,
      rows: layout.rows,
      cardWidth: layout.cardWidth,
      cardHeight: layout.cardHeight,
      popupWidth: layout.popupWidth,
      popupHeight: layout.popupHeight,
      maxWidth: s.maxWidth,
      maxHeight: s.maxHeight,
      scrollAxis: layout.scrollable,
      scrollExtent,
      placementMode: geo.alignX === "Center" && geo.alignY === "Center" ? "Center" : "Anchored",
      nativeRect,
    },
    thumbnail: {
      cacheEnabled: s.cacheEnabled,
      cacheBudget: s.cacheMemoryBudget,
      hotCards: _cards.slice(0, Math.max(1, s.cacheMemoryBudget)).filter((c) => !!c.preview).length,
      staleCards: _cards.filter((c) => c.stale).length,
    },
    taskbarPreviewIntersectionArea: geo.injected?.taskbarRect
      ? intersectionArea(nativeRect, geo.injected.taskbarRect)
      : null,
    timing: {
      trigger: geo.t0,
      metadataReady: stages?.metadata ?? 0,
      layoutReady: stages?.layout ?? 0,
      thumbnailReady: stages?.thumbnail ?? 0,
      show: geo.triggerUnixMs,
      firstPaint: performance.timeOrigin + performance.now(),
    },
  };
  console.info("[weg-preview] atomic-frame-trace", JSON.stringify(trace));
}

Widget.self.onTrigger(({ desiredPosition, alignX, alignY, customArgs }) => {
  const geometry = customArgs?.geometry as InjectedGeometry | undefined;
  const targetMonitor = desiredPosition ? monitorAt(desiredPosition.x, desiredPosition.y) : undefined;
  const nextSessionId = (customArgs?.previewSessionId as string) ?? "";
  const nextGroupKey = (customArgs?.groupKey as string) ?? "";
  const nextPosition = (customArgs?.position as SeelenWegSide) ?? SeelenWegSide.Bottom;
  const nextAnimated = (customArgs?.animated as boolean | undefined) ?? previewSettings().animated;
  const nextAnimationDuration = (customArgs?.animationDuration as number | undefined) ?? previewSettings().animationDuration;
  const nextIconRect = geometry?.iconPhysicalRect;
  const nextAnchorPoint = nextIconRect
    ? { x: nextIconRect.x + nextIconRect.width / 2, y: nextIconRect.y + nextIconRect.height / 2 }
    : desiredPosition
    ? { x: desiredPosition.x, y: desiredPosition.y }
    : null;

  const prevSessionId = previewSessionId;
  const prevGroupKey = sessionGeometry?.groupKey ?? "";
  const prevAnchorPoint = lastAnchorPoint;
  const wasOpen = prevSessionId !== "";
  const hadVisibleContent = _ordered.length > 0 || ghosts.length > 0;

  if (!nextSessionId) {
    resetSwitchState();
  } else if (wasOpen && nextSessionId !== prevSessionId) {
    const horizontal = nextPosition === SeelenWegSide.Top || nextPosition === SeelenWegSide.Bottom;
    let dir: -1 | 1 = 1;
    if (prevAnchorPoint && nextAnchorPoint) {
      const primaryDelta = horizontal
        ? nextAnchorPoint.x - prevAnchorPoint.x
        : nextAnchorPoint.y - prevAnchorPoint.y;
      const secondaryDelta = horizontal
        ? nextAnchorPoint.y - prevAnchorPoint.y
        : nextAnchorPoint.x - prevAnchorPoint.x;
      if (Math.abs(primaryDelta) >= 1) {
        dir = primaryDelta > 0 ? 1 : -1;
      } else if (Math.abs(secondaryDelta) >= 1) {
        dir = secondaryDelta > 0 ? 1 : -1;
      } else if (nextGroupKey && prevGroupKey && nextGroupKey !== prevGroupKey) {
        dir = nextGroupKey > prevGroupKey ? 1 : -1;
      }
    } else if (nextGroupKey && prevGroupKey && nextGroupKey !== prevGroupKey) {
      dir = nextGroupKey > prevGroupKey ? 1 : -1;
    }

    const durationMs = 0;
    const shouldAnimate = false;

    clearSwitchTimer();
    const seq = switchSeq + 1;
    switchSeq = seq;
    switchDir = dir;
    switchHorizontal = horizontal;

    if (shouldAnimate && hadVisibleContent) {
      const prevSettings = previewSettings();
      const prevLayout = computePreviewLayout(_ordered.length + ghosts.length, layoutMonitor, position);
      const prevCardsSnapshot: OutgoingCardSnapshot[] = [
        ..._cards.map((c) => {
          const isDwm = liveDwmHwnds.includes(c.entry.hwnd);
          return {
            key: `hwnd-${c.entry.hwnd}`,
            title: titlesFor(c.entry).label,
            imageData: !isDwm && c.preview?.data && !c.stale ? c.preview.data : null,
            dwmLive: isDwm,
            ghost: false,
          };
        }),
        ...ghosts.map((g) => ({
          key: `ghost-${g.identity}`,
          title: g.title,
          imageData: null,
          dwmLive: false,
          ghost: true,
        })),
      ];
      outgoingStrip = {
        seq,
        cards: prevCardsSnapshot,
        columns: prevLayout.columns,
        cardWidth: prevLayout.cardWidth,
        cardRowHeight: prevLayout.cardRowHeight,
        gap: prevLayout.gap,
        padding: prevLayout.padding,
        borderRadius: prevLayout.borderRadius,
        showTitles: prevSettings.showTitles,
        titleLines: prevSettings.titleLines,
        dir,
        horizontal,
        durationMs,
      };
      switchActive = true;
      switchTimer = setTimeout(() => {
        completeSwitchTransition(seq);
      }, durationMs + 80);
    } else {
      switchActive = false;
      outgoingStrip = null;
    }
  }
  lastAnchorPoint = nextAnchorPoint;

  layoutMonitor = geometry?.monitor
    ? { rect: geometry.monitor, scaleFactor: geometry.scaleFactor || targetMonitor?.scaleFactor || 1 }
    : targetMonitor ?? systemState.currentMonitor;
  if (nextSessionId !== previewSessionId) sessionStartedAt = Date.now();
  previewSessionId = nextSessionId;
  const prevSourceMonitorId = sourceMonitorId;
  sourceMonitorId = (customArgs?.sourceMonitorId as string | undefined) ?? targetMonitor?.id ?? null;
  // ── z-order guard for orchestrator-forced always-on-top windows ──────────
  // The window orchestrator (automatic placement) can force an application
  // window to always-on-top AFTER this popup already showed. Windows z-order
  // then puts the last-topmost window above the preview, rendering the
  // thumbnails behind it and making them unreachable without minimizing the
  // app. While a session is open we re-assert our own topmost band at a low
  // cadence so the preview always floats above any later topmost steal.
  if (previewSessionId) {
    stopZGuard();
  } else {
    stopZGuard();
  }
  t0Date = customArgs?.t0Date as number | undefined;
  if (t0Date) {
    startTiming(t0Date);
  }
  hwnds = [...new Set((customArgs?.hwnds as number[]) ?? [])];
  position = (customArgs?.position as SeelenWegSide) ?? SeelenWegSide.Bottom;
  animated = false;
  animationDuration = 0;
  ghosts = (customArgs?.ghosts as GhostCard[] | undefined) ?? [];
  // Regenerate thumbnails for any live card currently showing a placeholder
  // (once per preview session). A window stuck in the backend capture-failure
  // cooldown never re-arms via the ordinary live-refresh loop — this force
  // path lifts the cooldown for a single, explicit, user-triggered attempt.
  forceRefreshMissingThumbnails(previewSessionId, hwnds);
  // Resolve Image Pins for this session: live windows by hwnd, ghosts by key.
  const pinKeys = ghosts.map((g) => g.pinKey).filter((k): k is string => !!k);
  if (hwnds.length > 0 || pinKeys.length > 0) {
    terminalBus
      .invoke(TerminalCommand.NaiPinsResolve, { hwnds, identities: pinKeys })
      .then((payload) => {
        const result = payload as {
          byHwnd?: Record<number, PinInfo>;
          byIdentity?: Record<string, PinInfo>;
        };
        pinsByHwnd = result.byHwnd ?? {};
        pinsByKey = result.byIdentity ?? {};
      })
      .catch(() => {});
  }
  markLayout();
  markMetadata();
  // Hot entries for the current group (used by the prewarm gate and the
  // warm-path content-ready signal below).
  const knownHwnds = new Set(hwnds);
  const knownEntries = entries.isInitialized() ? entries.value.filter((e) => knownHwnds.delete(e.hwnd)) : [];
  if (previewSettings().cacheEnabled) {
    markThumbnail();
  }
  // Prewarm keeps the semantic order model hot for running groups, so the
  // next grouped popup resolves identities without a cold round-trip. Only
  // refresh when the current group is missing from the hot entries — the
  // debounced background subscription keeps everything else warm.
  if (previewSettings().prewarmView && knownEntries.length === 0) {
    refreshEntries();
  }
  // Warm-path fast show: on repeat triggers (pod already rendered, group
  // entries hot) publish the content-ready signal SYNCHRONOUSLY with the
  // deterministic layout size, so the popup preset's gate costs a single
  // settle frame instead of tick + rAF + async entries refresh. The rendered
  // effect in App.svelte remains the cold-path fallback.
  const sameMonitor = !prevSourceMonitorId || prevSourceMonitorId === sourceMonitorId;
  if (triggerOrdinal >= 1 && sameMonitor && knownEntries.length + ghosts.length > 0) {
    const layout = computePreviewLayout(knownEntries.length + ghosts.length, layoutMonitor, position);
    const scope = globalThis as typeof globalThis & {
      __SLU_POPUP_CONTENT_READY?: Record<string, { width: number; height: number }>;
    };
    (scope.__SLU_POPUP_CONTENT_READY ??= {})[previewSessionId] = {
      width: layout.popupWidth,
      height: layout.popupHeight,
    };
  }
  // Bind the atomic trace context to this exact session/generation, taking
  // the native rect while the window is still in its pre-show state.
  triggerOrdinal += 1;
  sessionGeometry = {
    sessionId: previewSessionId,
    groupKey: (customArgs?.groupKey as string) ?? "",
    t0: t0Date ?? Date.now(),
    triggerUnixMs: Date.now(),
    desired: desiredPosition ? { x: desiredPosition.x, y: desiredPosition.y } : null,
    alignX: alignX ?? null,
    alignY: alignY ?? null,
    nativeBeforeShow: { ...Widget.self.frame },
    injected: (customArgs?.geometry as InjectedGeometry | undefined) ?? null,
    cold: triggerOrdinal === 1,
    slowMs: Number(customArgs?.slowPreparationMs ?? 0),
    pnowTrigger: performance.now(),
    pnowFirstPaint: 0,
    popupFrame: null,
  };
  // Flush the stage model on the first compositor frame *of this session*.
  // The initial `onMount` rAF can precede the pending-trigger hydrate (pod
  // recreated right at trigger time), which would leave `stages` unflushed;
  // every real trigger therefore schedules its own paint report.
  if (t0Date) {
    requestAnimationFrame(() => {
      if (sessionGeometry) sessionGeometry.pnowFirstPaint = performance.now();
      const cacheHit = !previewSettings().cacheEnabled || _cards.some((c) => c.preview);
      reportFirstPaint(cacheHit);
      emitAtomicTrace(false);
      // second reading after the compositor committed the first frame
      requestAnimationFrame(() =>
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            // third reading: after the native preset's post-show convergence
            // pass (double rAF) has applied the final native surface, so
            // `Widget.self.frame` (updated synchronously by every apply) is
            // the authoritative hit-test rect of the session
            emitAtomicTrace(true);
          })
        )
      );
    });
  }
  // deterministic native-plane bridge: the popup preset pushes its
  // OS-verified geometry evidence into the current session and this webview
  // re-emits the atomic frame carrying it (final frame of the session)
  const scope = globalThis as typeof globalThis & {
    __SLU_ON_POPUP_FRAME?: (e: PopupFrameEvidence & { previewSessionId: string }) => void;
  };
  scope.__SLU_ON_POPUP_FRAME = (e) => {
    if (!sessionGeometry || e.previewSessionId !== sessionGeometry.sessionId) return;
    sessionGeometry.popupFrame = e;
    if (previewSessionId === e.previewSessionId && e.cursorEnabledAfterGeometryVerification) {
      startZGuard();
      void emit("weg-preview:raise").catch(console.error);
      const activeSession = e.previewSessionId;
      requestAnimationFrame(() => {
        if (previewSessionId === activeSession) {
          void syncDwmThumbnails(activeSession);
        }
      });
      // Publish the VERIFIED, session-owned content rectangle (screen-physical
      // px) to the native side right as the preview becomes interactive. The
      // native outside-click hit-test uses this box (NOT the raw HWND rect), so
      // clicks on transparent/oversized HWND margins correctly dismiss instead
      // of being swallowed. `e.nativeAfterShow` is the OS-verified popup surface;
      // the DOM content box is inset within it by (content.offset×dpr).
      publishVerifiedContentRect(e.nativeAfterShow, sessionGeometry.sessionId);
    }
    emitAtomicTrace(true);
  };
});

// ── z-order guard (see the onTrigger hook above) ────────────────────────────
let zGuardTimer: ReturnType<typeof setInterval> | null = null;

function stopZGuard(): void {
  if (zGuardTimer !== null) {
    clearInterval(zGuardTimer);
    zGuardTimer = null;
  }
}

function startZGuard(): void {
  stopZGuard();
  // Low cadence, visibility-gated: never assert topmost on a hidden window,
  // never spin IPC while the preview is not on screen.
  zGuardTimer = setInterval(() => {
    if (!previewSessionId) return;
    // Native handler checks visibility and performs a real HWND_TOPMOST raise;
    // repeated setAlwaysOnTop(true) is a cached no-op in Tao.
    void emit("weg-preview:raise").catch(console.error);
  }, 800);
}

/// cards ordered by the persistent semantic order, never by live MRU unless
/// the user configured the MRU strategy. `nearestFirstProjection` is a
/// visual-only MRU projection and is skipped in Stable mode: Stable must
/// never change card positions on click or focus change.
const _ordered = $derived.by((): WindowEntry[] => {
  const requested = new Set(hwnds);
  const matched = entries.value.filter((e) => requested.delete(e.hwnd));
  if (matched.length === 0) {
    return [];
  }
  const strategy = previewSettings().ordering;
  if (strategy !== "Stable" && previewSettings().nearestFirstProjection && matched.length > 1) {
    // visual-only projection: most recently active first, relative order kept
    return [...matched].sort((a, b) => b.lastForegroundAt - a.lastForegroundAt);
  }
  return matched;
});

export interface PreviewCard {
  entry: WindowEntry;
  iconPath: string | null;
  umid: string | null;
  preview: UserAppWindowPreviewLike | null;
  stale: boolean;
  /** Which title-selection branch produced `titleInfo.label` — one of
   * `"tabName" | "compact" | "appAware" | "raw"`. Exposed for diagnostics so
   * the exact precedence decision per card is independently inspectable. */
  titleSource: TitleSource;
}

export type TitleSource = "tabName" | "compact" | "appAware" | "raw";

const _cards = $derived.by((): PreviewCard[] => {
  const rawByHwnd = new Map(interactables.value.map((w) => [w.hwnd, w] as const));
  // Prepared-entry budget: only the first `cacheMemoryBudget` cards resolve a
  // hot thumbnail; the rest render the icon placeholder deterministically.
  const budget = Math.max(1, previewSettings().cacheMemoryBudget);
  const staleWhileRefresh = previewSettings().staleWhileRefresh;
  return _ordered.map((entry, index) => {
    const raw = rawByHwnd.get(entry.hwnd);
    const preview = index < budget ? previewOf(entry.hwnd) : null;
    const mismatch = !!preview && !!preview.titleAtCapture && preview.titleAtCapture !== entry.title;
    const titleSource = resolveTitleSource(entry);
    logTitleDiagnostic(entry, titleSource);
    return {
      entry,
      iconPath: raw?.relaunch?.icon || raw?.process?.path || null,
      umid: raw?.umid ?? null,
      preview,
      // With stale-while-refresh the previous frame stays on screen until the
      // new one arrives; otherwise a mismatched frame is replaced immediately.
      stale: mismatch && !staleWhileRefresh,
      titleSource,
    };
  });
});

function titlesFor(entry: WindowEntry): { label: string; tooltip: string | null; source: TitleSource } {
  const s = previewSettings();
  // PiP overlays are recognizable in process/preview lists regardless of the
  // title scheme — tagged by identity, never by size (the user scales PiP
  // freely). When present, prefer the per-tab title (`tabName`) so a browser's
  // active tab shows instead of just the app name.
  const pipMark = entry.isPip ? " · PiP" : "";
  // A browser/tab surface reports a positional identity slot (`window-N`, e.g.
  // Edge / PWA windows). That slot carries no real content name, so the active
  // tab title (`tabName`) is the only useful label and must win.
  //
  // For ordinary desktop windows (VS Code, Terminal, Notepad, …) the logical
  // identity holds the real workspace/file name. `tabName` on those windows is
  // just the native window title (Electron mirrors it), so honoring it would
  // replace the semantic project label with the generic window title — exactly
  // the regression reported for VS Code. Honor `compactTitles` /
  // `applicationAwareTitles` there instead.
  const isSlotIdentity = /^window-\d+$/.test(localPart(entry));
  let label: string;
  let source: TitleSource;
  if (entry.tabName && isSlotIdentity) {
    label = `${entry.tabName}${pipMark}`;
    source = "tabName";
  } else if (s.compactTitles) {
    label = `${localPart(entry)}${pipMark}`;
    source = "compact";
  } else if (s.applicationAwareTitles) {
    label = `${entry.displayTitle || entry.title}${pipMark}`;
    source = "appAware";
  } else {
    label = `${entry.title}${pipMark}`;
    source = "raw";
  }
  const raw = label.replace(pipMark, "");
  const nativeTitle = entry.title || entry.displayTitle;
  // Show the native title in the tooltip only when the label differs from it
  // and the label was NOT the raw tab title (browser tabs already show the tab
  // name as the label, so a tooltip would just duplicate it).
  const tabTitleIsLabel = isSlotIdentity && raw === entry.tabName;
  return {
    label: label || entry.displayTitle,
    tooltip: s.showTitles && s.titleTooltip && raw !== nativeTitle && !tabTitleIsLabel ? nativeTitle : null,
    source,
  };
}

/// Deterministic title-source for the given entry, mirroring `titlesFor`'s
/// precedence — used to annotate every card for diagnostics.
function resolveTitleSource(entry: WindowEntry): TitleSource {
  const s = previewSettings();
  const isSlotIdentity = /^window-\d+$/.test(localPart(entry));
  if (entry.tabName && isSlotIdentity) return "tabName";
  if (s.compactTitles) return "compact";
  if (s.applicationAwareTitles) return "appAware";
  return "raw";
}

/// One-line per-resolved-card diagnostic: the exact source fields and the
/// selected precedence branch, emitted via console.debug when a debug flag is
/// enabled (predictiveDock.debugOverlay mirrors the dock's own diagnostics
/// gate; there is no dedicated WEG-preview schema knob, so we reuse it).
export function logTitleDiagnostic(entry: WindowEntry, source: TitleSource): void {
  const debugEnabled = (settingsState.value as any)?.byWidget?.["@seelen/weg"]?.predictiveDock?.debugOverlay ?? false;
  if (!debugEnabled) return;
  console.debug(
    "[weg-preview:title-resolve]",
    JSON.stringify({
      hwnd: entry.hwnd,
      process: entry.application,
      title: entry.title,
      tabName: entry.tabName,
      displayTitle: entry.displayTitle,
      logicalIdentity: entry.logicalIdentity,
      application: entry.application,
      branch: source,
    }),
  );
}

/// The logical local id part of `<application>:<localId>`.
function localPart(entry: WindowEntry): string {
  const idx = entry.logicalIdentity.indexOf(":");
  return idx >= 0 ? entry.logicalIdentity.slice(idx + 1) : entry.logicalIdentity;
}

let firstPaintReported = 0;

class PreviewState {
  get monitor() {
    return layoutMonitor;
  }
  get session(): string {
    return previewSessionId;
  }
  get sourceMonitorId() {
    return sourceMonitorId;
  }

  get currentCards(): PreviewCard[] {
    return _cards;
  }

  get currentInteractables(): WindowEntry[] {
    return _ordered;
  }

  get currentGhosts(): GhostCard[] {
    return ghosts;
  }

  get hasDwmLive(): boolean {
    return liveDwmHwnds.length > 0;
  }

  isDwmLive(hwnd: number): boolean {
    return liveDwmHwnds.includes(hwnd);
  }

  syncDwmThumbnails(): void {
    if (!previewSessionId) return;
    void syncDwmThumbnails(previewSessionId);
  }

  /// Live cards + ghost cards: the layout model sizes the grid from this.
  get cardCount(): number {
    return _ordered.length + ghosts.length;
  }

  async dismiss(sessionId: string, reason: DockPopupDismissReason): Promise<void> {
    if (!sessionId || sessionId !== previewSessionId) return;
    previewSessionId = "";
    sourceMonitorId = null;
    stopZGuard();
    clearDwmThumbnails();
    resetSwitchState();
    // hide() invalidates preparation immediately. Notify the dock without
    // waiting for the animation, so a new opening gesture is not discarded.
    const hiding = Widget.self.hide();
    await Promise.all([hiding, emit("weg-preview:closed", { sessionId, reason })]);
  }

  /// Guard against an invisible-but-input-blocking grouped preview: a session is
  /// tracked as open, but the group has NOTHING to render (no live cards matched
  /// by the trigger's hwnds AND no ghost cards). A shown popup that renders an
  /// empty grid is transparent yet still captures the pointer on top of the
  /// focused window — exactly the reported "activated but invisible" freeze. When
  /// that happens (and only after entries had a chance to load — the session was
  /// genuinely triggered), self-dismiss so the window hides and the stale dock
  /// session is cleared.
  dismissIfEmpty(): void {
    const sessionId = previewSessionId;
    if (!sessionId) return;
    if (_ordered.length > 0 || ghosts.length > 0) return;
    // A still-cold trigger (entries not yet initialized) must not be dismissed
    // while its first snapshot is in flight — that is the normal cold-load show.
    if (!entries.isInitialized()) return;
    void this.dismiss(sessionId, "group-empty");
  }

  pinForHwnd(hwnd: number): PinInfo | null {
    return pinsByHwnd[hwnd] ?? null;
  }

  pinForKey(key: string | null | undefined): PinInfo | null {
    return key ? (pinsByKey[key] ?? null) : null;
  }

  // ── Image Pin lifecycle (backend owns the clipboard/dialog + 64px bake) ──
  async setPinForHwnd(hwnd: number): Promise<void> {
    const result = await terminalBus
      .invoke<PinInfo>(TerminalCommand.NaiPinSet, { hwnd, pinKey: null, title: null })
      .catch(() => null);
    if (result) {
      pinsByHwnd = { ...pinsByHwnd, [hwnd]: result };
    }
  }

  async removePinForHwnd(hwnd: number): Promise<void> {
    try {
      await terminalBus.invoke(TerminalCommand.NaiPinRemove, { hwnd, pinKey: null });
      const next = { ...pinsByHwnd };
      delete next[hwnd];
      pinsByHwnd = next;
    } catch {
      // Optional extension unavailable in OSS-only mode
    }
  }

  async setPinForKey(key: string, title?: string): Promise<void> {
    const result = await terminalBus
      .invoke<PinInfo>(TerminalCommand.NaiPinSet, {
        hwnd: null,
        pinKey: key,
        title: title ?? null,
      })
      .catch(() => null);
    if (result) {
      pinsByKey = { ...pinsByKey, [key]: result };
    }
  }

  async removePinForKey(key: string): Promise<void> {
    try {
      await terminalBus.invoke(TerminalCommand.NaiPinRemove, { hwnd: null, pinKey: key });
      const next = { ...pinsByKey };
      delete next[key];
      pinsByKey = next;
    } catch {
      // Optional extension unavailable in OSS-only mode
    }
  }

  get position(): SeelenWegSide {
    return position;
  }

  get animated(): boolean {
    return animated;
  }

  get animationDuration(): number {
    return animationDuration;
  }

  get switchSeq(): number {
    return switchSeq;
  }

  get switchDir(): -1 | 1 {
    return switchDir;
  }

  get switchHorizontal(): boolean {
    return switchHorizontal;
  }

  get switchActive(): boolean {
    return switchActive;
  }

  get outgoingStrip(): OutgoingStripSnapshot | null {
    return outgoingStrip;
  }

  completeSwitch(seq: number): void {
    completeSwitchTransition(seq);
  }

  titleInfo(entry: WindowEntry): { label: string; tooltip: string | null; source: TitleSource } {
    return titlesFor(entry);
  }

  reportPaint(cacheHit: boolean): void {
    const stamp = Date.now();
    if (firstPaintReported === stamp) return;
    firstPaintReported = stamp;
    reportFirstPaint(cacheHit);
  }

  async persistOrder(list: WindowEntry[]): Promise<void> {
    if (!list.length) {
      return;
    }
    const app = list[0]!.application;
    const ids = list.map((e) => localPart(e));
    await invoke(SeelenCommand.WegSetWindowOrder, { app, identities: ids });
  }

  /**
   * Move one card one position along the dock axis (arrow-button ordering for
   * Manual/Hybrid). Applies an optimistic reorder to the shared entries list
   * (the preview reflects it immediately) and persists the group order; on a
   * persistence failure the optimistic reorder is reverted.
   *
   * The swap is computed against the SEMANTIC (persisted) order — `_ordered`
   * may be a visual-only MRU projection, and that projection must never be
   * baked into the stored order.
   */
  async moveWindow(entry: WindowEntry, direction: -1 | 1): Promise<void> {
    const full = entries.value;
    const semantic = full.filter((e) => hwnds.includes(e.hwnd));
    const idx = semantic.findIndex((e) => e.hwnd === entry.hwnd);
    const target = idx + direction;
    if (idx < 0 || target < 0 || target >= semantic.length) {
      return;
    }
    const a = semantic[idx]!;
    const b = semantic[target]!;

    const group = [...semantic];
    group[idx] = b;
    group[target] = a;

    // mirror the swap into the full entries list so the derived order updates
    const ia = full.findIndex((e) => e.hwnd === a.hwnd);
    const ib = full.findIndex((e) => e.hwnd === b.hwnd);
    if (ia < 0 || ib < 0) {
      return;
    }
    const previous = entries.value;
    const next = [...full];
    next[ia] = b;
    next[ib] = a;
    entries.value = next;
    try {
      await this.persistOrder(group);
    } catch (error) {
      console.error("Failed to persist window order, reverting:", error);
      entries.value = previous;
    }
  }
}

export const previewState = new PreviewState();

function notifyPreviewClosed(reason: DockPopupDismissReason | string): void {
  const sessionId = previewSessionId;
  if (!sessionId) return;
  previewSessionId = "";
  sourceMonitorId = null;
  stopZGuard();
  clearDwmThumbnails();
  resetSwitchState();
  void emit("weg-preview:closed", { sessionId, reason }).catch(console.error);
}

Widget.self.onDismiss((reason) => {
  notifyPreviewClosed(reason);
});

Widget.self.onHide(() => {
  notifyPreviewClosed("hidden");
});

await Widget.self.webview.listen<{ sessionId: string; reason: DockPopupDismissReason }>(
  "weg-preview:dismiss",
  ({ payload }) => {
    void previewState.dismiss(payload.sessionId, payload.reason).catch(console.error);
  },
);

// Native left-down observer uses the real popup rectangle in screen pixels.
// Movement, right clicks and focus changes never reach this dismissal path.
await Widget.self.webview.listen<{ pressedAt: number; x: number; y: number }>(
  "weg-preview:outside-click",
  async ({ payload }) => {
    const sessionId = previewSessionId;
    if (!sessionId || payload.pressedAt <= sessionStartedAt) return;
    // The owning icon already toggles on click. Closing on its mouse-down would
    // clear the dock session before mouse-up and make that same click reopen it.
    const icon = sessionGeometry?.injected?.iconPhysicalRect;
    if (
      icon && payload.x >= icon.x && payload.x < icon.x + icon.width &&
      payload.y >= icon.y && payload.y < icon.y + icon.height
    ) return;
    await previewState.dismiss(sessionId, "outside-click");
  },
);
