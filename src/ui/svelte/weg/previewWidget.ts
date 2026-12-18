import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
import type { UserAppWindow, WidgetId } from "@seelen-ui/lib/types";
import { settingsState } from "./state/settings.svelte.ts";
import { systemState } from "./state/system.svelte.ts";
import { appKeyOf, previewSettings } from "./state/preview.svelte.ts";
import { computePreviewAnchor, isLargePreviewCard, type PreviewAnchorResult } from "./state/geometry.ts";
import { type DockPopupDismissReason, dockPopups } from "./dockPopups.svelte.ts";

// ── Cross-webview preview lifecycle controller ──────────────────────────────
// ONE semantic model for the grouped preview: a session per open, owned by the
// dock item that opened it. Events from the preview webview are matched against
// the active session id so stale events from older sessions are ignored.
//
// Hard gate (see dockPopups.svelte.ts): a session ends ONLY on an explicit
// action — a card click inside the preview, a left click on the owning dock
// item (toggle), an outside left click, another dock action, `Esc` — or when the group has nothing
// left to show. There is no hover-close timer, no traversal corridor and no
// focus-loss dismissal: pointer leave and `GlobalFocusChanged` noise never
// close the preview. The main `@seelen/weg` webview never hides itself for the
// preview lifecycle; it asks the preview to dismiss its matching session.

interface PreviewSession {
  id: string;
  /** dock item instance that owns this session */
  ownerKey: string;
  groupKey: string;
  signature: string;
  /** owner windows of this preview */
  hwnds: number[];
}

/** The open session (`current !== null` ⇔ a preview is tracked as open). */
const session: {
  current: PreviewSession | null;
  lastAnchorKey: string;
} = {
  current: null,
  lastAnchorKey: "",
};

/** Monotonic id of the latest open request, so a slower stale request cannot win. */
let openSeq = 0;

function debug(event: string, extra?: unknown): void {
  console.debug(
    `[weg-preview] ${event}`,
    JSON.stringify({
      sessionId: session.current?.id ?? null,
      ownerKey: session.current?.ownerKey ?? null,
      groupKey: session.current?.groupKey ?? null,
      windowSignature: session.current?.signature ?? null,
      acked: ackedSessionId !== null && ackedSessionId === session.current?.id,
      ...((extra as object) || {}),
    }),
  );
}

function signatureOf(windows: UserAppWindow[]): string {
  return windows
    .map((w) => w.hwnd)
    .sort((a, b) => a - b)
    .join(",");
}

// ── events from the preview webview (matched by session id) ─────────────────

let listenersReady: Promise<void> | null = null;
function ensurePreviewListeners(): Promise<void> {
  if (listenersReady) return listenersReady;

  // The preview hid after a card action or a native outside left click.
  // Finish only that session, without hiding a newer session's window.
  const closedListener = Widget.self.webview
    .listen<{ sessionId: string; reason?: DockPopupDismissReason }>("weg-preview:closed", ({ payload }) => {
      if (!session.current || payload.sessionId !== session.current.id) return; // stale
      const closedSessionId = session.current.id;
      resetSession();
      const reason = payload.reason ?? "preview-card-click";
      dockPopups.notePreviewClosed(payload.sessionId, reason);
      debug("preview-hidden", { reason, closedSessionId });
    });

  // Show acknowledgement. The popup preset of the preview webview broadcasts the
  // outcome of every trigger (`popup:show-outcome`, carrying the session id):
  // it is the only confirmation that a session actually became visible, and it
  // also lands HERE in the dock console (the preview's own console is a
  // separate, often-invisible window). Three lifecycle facts are derived:
  //   * `abort-*` for the tracked session: the preset fail-closed, nothing is
  //     visible → forget the session (otherwise the Esc poll + live refresh keep
  //     running against an invisible popup, autohide stays suppressed and a
  //     re-hover short-circuits as "already open").
  //   * `shown` for a session this dock already dismissed: the dismissal raced
  //     the in-flight show (native hide is a no-op on a not-yet-shown window)
  //     → hide it now that it is really there.
  //   * `shown` for a foreign session while this dock tracks one: the single
  //     preview webview was re-targeted by another dock (one preview, one dock
  //     per monitor) → drop the local session, never hide the other dock's.
  const outcomeListener = Widget.self.webview
    .listen<{ widget?: string; outcome?: string; previewSessionId?: string | null }>(
      "popup:show-outcome",
      ({ payload }) => {
        console.debug("[weg-preview:show-outcome]", JSON.stringify(payload));
        if (payload?.widget !== PREVIEW_WIDGET_ID) return;
        const shownId = payload.previewSessionId ?? null;
        const outcome = String(payload.outcome ?? "");
        const current = session.current;
        if (outcome.startsWith("abort-")) {
          if (!current || shownId !== current.id) return; // stale
          resetSession();
          dockPopups.notePreviewClosed(shownId, "show-aborted");
          debug("preview-hidden", { reason: "show-aborted", outcome });
          return;
        }
        if (outcome !== "shown" || !shownId) return;
        if (recentlyDismissed.has(shownId)) {
          recentlyDismissed.delete(shownId);
          requestPreviewDismissal(shownId, "superseded");
          debug("late-show-dismiss-requested", { lateSessionId: shownId });
          return;
        }
        if (current && shownId === current.id) {
          ackedSessionId = shownId; // the tracked session is confirmed visible
          return;
        }
        if (issuedSessions.has(shownId)) return; // an older session of ours, already superseded locally
        if (current) {
          const ours = current.id;
          resetSession();
          dockPopups.notePreviewClosed(ours, "superseded");
          debug("preview-hidden", { reason: "superseded", foreignSessionId: shownId });
        }
      },
    );

  // A warm popup can acknowledge before asynchronous listen() registration
  // finishes. Never issue a trigger until both lifecycle listeners exist.
  listenersReady = Promise.allSettled([closedListener, outcomeListener]).then((results) => {
    const failed = results.find((result) => result.status === "rejected");
    if (failed?.status === "rejected") {
      for (const result of results) {
        if (result.status === "fulfilled") result.value();
      }
      listenersReady = null;
      throw failed.reason;
    }
  });
  return listenersReady;
}

const PREVIEW_WIDGET_ID = "@seelen/weg-preview";

/** Session ids issued by THIS dock (bounded); anything else is another dock's. */
const issuedSessions = new Set<string>();
/**
 * Session ids this dock dismissed before their show was acknowledged. A show
 * that still completes for one of them is hidden on arrival (see the
 * `popup:show-outcome` listener). Bounded, newest last.
 */
const recentlyDismissed = new Set<string>();
/** Session id whose `shown` acknowledgement this dock has received. */
let ackedSessionId: string | null = null;
const SESSION_HISTORY_LIMIT = 16;

function rememberIn(set: Set<string>, id: string): void {
  set.delete(id);
  set.add(id);
  while (set.size > SESSION_HISTORY_LIMIT) {
    const oldest = set.values().next().value;
    if (oldest === undefined) break;
    set.delete(oldest);
  }
}

function rememberDismissed(id: string): void {
  rememberIn(recentlyDismissed, id);
}

// ── live thumbnail refresh while the preview is open ────────────────────────
// The popup re-arms captures for the shown group at a safe cadence so the
// sneak peek stays live (video/progress/animation) without event-driven
// churn. Stopped whenever the preview hides; the backend per-window debounce,
// the capture pool and the failure cooldown still apply.
let liveRefreshTimer: ReturnType<typeof setInterval> | null = null;

function stopLiveRefresh(): void {
  if (liveRefreshTimer !== null) {
    clearInterval(liveRefreshTimer);
    liveRefreshTimer = null;
  }
}

function startLiveRefresh(hwnds: number[]): void {
  stopLiveRefresh();
  const intervalMs = previewSettings().liveRefreshMs;
  if (intervalMs <= 0 || hwnds.length === 0) {
    return;
  }
  const refresh = (): void => {
    // only while this session is still the open one
    if (!session.current) return;
    invoke(SeelenCommand.WegRefreshPreviews, { hwnds }).catch(() => {});
  };
  refresh(); // freshest frames right at show, not after one full interval
  liveRefreshTimer = setInterval(refresh, intervalMs);
}

/// Forgets the session so the next trigger is a clean new session — a stale
/// `session.current` would make the preview "think it is shown even though it
/// is not" (the blink appear/disappear loop on re-click).
function resetSession(): void {
  session.current = null;
  session.lastAnchorKey = "";
  ackedSessionId = null;
  openSeq += 1; // invalidates any in-flight open request
  stopLiveRefresh();
}

function requestPreviewDismissal(sessionId: string, reason: DockPopupDismissReason): void {
  // A native hide bypasses the popup's animation/cancellation generation and
  // can land after a newer show. The preview owns a session-checked hide.
  Widget.self.webview.emit("weg-preview:dismiss", { sessionId, reason }).catch((error) => {
    console.error("[weg-preview] failed to request dismissal", { sessionId, reason, error });
  });
}

/// Hides only the matching preview session, keeping both webviews warm.
function hidePreview(reason: DockPopupDismissReason): void {
  const closedSessionId = session.current?.id;
  // Idempotent by contract: several dock click paths resolve a popup, but only
  // the first one owns a session. Without this guard every redundant call
  // logged another "preview-hidden" (with a null session) and re-triggered the
  // dock-state persistence for a preview that was already closed.
  if (!closedSessionId) return;
  // A show still in flight for this session completes after the native hide;
  // its acknowledgement then hides it (see the `popup:show-outcome` listener).
  rememberDismissed(closedSessionId);
  resetSession();
  requestPreviewDismissal(closedSessionId, reason);
  debug("preview-hidden", { reason, closedSessionId });
}

// the hard gate controller dismisses the preview through this closer
dockPopups.setPreviewCloser(hidePreview);

// ── public API ───────────────────────────────────────────────────────────────

// ── screen-origin cache ──────────────────────────────────────────────────────
// The three IPC calls below only change when the dock window moves, so the hot
// trigger path resolves the anchor from the cache (no IPC roundtrips) and
// refreshes it in the background. The cache is invalidated on window move and
// expires after a TTL as a safety net.
const ORIGIN_TTL_MS = 5_000;

interface ScreenOrigin {
  webviewPos: { x: number; y: number } | null;
  windowInnerPos: { x: number; y: number } | null;
  windowOuterPos: { x: number; y: number } | null;
  at: number;
}

let screenOriginCache: ScreenOrigin | null = null;

Widget.self.onMoved(() => {
  screenOriginCache = null;
});

async function readScreenOrigin(): Promise<Omit<ScreenOrigin, "at">> {
  const webview = Widget.self.webview;
  const window = Widget.self.window;
  // Parallel instead of sequential — cuts the cold read ~3×.
  const [webviewPos, windowInnerPos, windowOuterPos] = await Promise.all([
    webview.position().catch(() => null),
    window.innerPosition().catch(() => null),
    window.outerPosition().catch(() => null),
  ]);
  return { webviewPos, windowInnerPos, windowOuterPos };
}

async function getScreenOrigin(): Promise<ScreenOrigin> {
  const now = Date.now();
  const cached = screenOriginCache;
  if (cached && now - cached.at < ORIGIN_TTL_MS) {
    return cached;
  }
  const read = readScreenOrigin();
  if (cached) {
    // Expired but usable: serve it now, refresh in the background so the
    // current trigger pays zero IPC latency.
    read
      .then((fresh) => {
        screenOriginCache = { ...fresh, at: Date.now() };
      })
      .catch(() => {});
    return cached;
  }
  const fresh = await read;
  screenOriginCache = { ...fresh, at: now };
  return screenOriginCache;
}

async function computeAnchor(itemEl: HTMLElement): Promise<PreviewAnchorResult> {
  const elRect = itemEl.getBoundingClientRect();

  // ── Coordinate system alignment: DOM → WebView → Screen ──────────────────
  // DOM getBoundingClientRect() returns CSS px relative to the current WebView's
  // client viewport. The authoritative screen origin for that coordinate system
  // is the WebView client area's physical screen position.
  //
  // RUNTIME EVIDENCE (this Tauri version, Windows):
  //   webview.position()     = (0, 0)      ← WINDOW-RELATIVE, not desktop!
  //   window.innerPosition() = (0, 64)     ← desktop client-area origin
  //   window.outerPosition() = (0, 64)     ← desktop outer-frame origin
  //
  // So the DOM screen origin = window.innerPosition() + webview.position().
  // webview.position() alone is the webview's offset WITHIN the window (0,0),
  // NOT its desktop position. Using it alone anchors the preview at the top-left
  // of the screen (0,0) — completely off the dock. This is the "exceptional
  // embedding model" case: the webview fills the window client area, so its
  // desktop origin equals the window's inner position.
  //
  // Pipeline:
  //   1. DOM CSS rect (viewport-relative)
  //   2. × devicePixelRatio → WebView-local physical rect
  //   3. + (window.innerPosition + webview.position) → absolute screen rect

  // WebView offset within the window (window-relative, usually 0,0) + window
  // client-area desktop origin (physical px) — from the cached origin (see
  // getScreenOrigin), so the hot path performs no IPC roundtrips.
  const { webviewPos, windowInnerPos, windowOuterPos } = await getScreenOrigin();

  // Scale factors for CSS → physical conversion
  const devicePixelRatio = globalThis.devicePixelRatio || 1;
  const tauriScaleFactor = systemState.currentMonitor.scaleFactor || devicePixelRatio;
  const visualViewportScale = globalThis.visualViewport?.scale ?? 1;

  // Use browser's actual CSS-to-physical ratio for DOM conversion
  const cssToPhysicalScale = devicePixelRatio;

  // DOM CSS rect → WebView-local physical rect
  const iconLocalPhysicalRect = {
    left: Math.round(elRect.left * cssToPhysicalScale),
    top: Math.round(elRect.top * cssToPhysicalScale),
    width: Math.round(elRect.width * cssToPhysicalScale),
    height: Math.round(elRect.height * cssToPhysicalScale),
  };

  // Authoritative DOM screen origin = window client origin + webview offset.
  // Fallback chain: innerPosition+webview → innerPosition → hitboxRect.
  let screenOrigin: { x: number; y: number } | null = null;
  let originMode = "none";
  if (windowInnerPos && webviewPos) {
    screenOrigin = { x: windowInnerPos.x + webviewPos.x, y: windowInnerPos.y + webviewPos.y };
    originMode = "inner+webview";
  } else if (windowInnerPos) {
    screenOrigin = { x: windowInnerPos.x, y: windowInnerPos.y };
    originMode = "inner-only";
  } else {
    const hb = settingsState.widgetRect.hitboxRect;
    screenOrigin = { x: hb.left, y: hb.top };
    originMode = "hitbox-fallback";
    console.warn("[weg-preview:anchor] window positions unavailable, hitbox fallback", {
      windowInnerPos,
      windowOuterPos,
      webviewPos,
    });
  }

  // WebView-local physical → absolute screen physical
  const iconScreenPhysicalRect = {
    left: screenOrigin.x + iconLocalPhysicalRect.left,
    top: screenOrigin.y + iconLocalPhysicalRect.top,
    right: screenOrigin.x + iconLocalPhysicalRect.left + iconLocalPhysicalRect.width,
    bottom: screenOrigin.y + iconLocalPhysicalRect.top + iconLocalPhysicalRect.height,
  };

  // Diagnostics: coordinate origin comparison
  const webviewMinusInner = windowInnerPos && webviewPos
    ? { x: webviewPos.x - windowInnerPos.x, y: webviewPos.y - windowInnerPos.y }
    : null;
  const innerMinusOuter = windowInnerPos && windowOuterPos
    ? { x: windowInnerPos.x - windowOuterPos.x, y: windowInnerPos.y - windowOuterPos.y }
    : null;

  console.debug("[weg-preview:anchor] coordinate-origin", {
    originMode,
    screenOrigin,
    iconCssRect: { left: elRect.left, top: elRect.top, width: elRect.width, height: elRect.height },
    devicePixelRatio,
    tauriScaleFactor,
    visualViewportScale,
    cssToPhysicalScale,
    webviewPosition: webviewPos,
    windowInnerPosition: windowInnerPos,
    windowOuterPosition: windowOuterPos,
    webviewMinusInner,
    innerMinusOuter,
    iconLocalPhysicalRect,
    iconScreenPhysicalRect,
  });

  // Validate: no NaN, Infinity, or absurd coordinates
  const isValidCoord = (n: number) => Number.isFinite(n) && Math.abs(n) < 100000;
  if (
    !isValidCoord(iconScreenPhysicalRect.left) ||
    !isValidCoord(iconScreenPhysicalRect.top) ||
    !isValidCoord(iconScreenPhysicalRect.right) ||
    !isValidCoord(iconScreenPhysicalRect.bottom)
  ) {
    console.error("[weg-preview:anchor] INVALID screen rect", iconScreenPhysicalRect);
    throw new Error("Invalid icon screen coordinates");
  }

  const s = previewSettings();
  return computePreviewAnchor({
    // `anchorToIcon` (default on) pins the whole grouped popup to the hovered
    // icon; only when the user turns it off do large cards fall back to the
    // screen-centered placement.
    large: !s.anchorToIcon && isLargePreviewCard(s.cardWidth, tauriScaleFactor),
    monitor: systemState.currentMonitor.rect,
    iconScreenRect: iconScreenPhysicalRect,
    dockSide: settingsState.position,
    scaleFactor: tauriScaleFactor,
  });
}

interface OpenPreviewOptions {
  /**
   * `true` for an explicit left click on the owning dock item: an open session
   * of that item is closed (taskbar toggle). `false` for hover: an open session
   * of that item is only refreshed (anchor/content), never closed.
   */
  toggle: boolean;
  /** Only close the session that was already shown when this pointer press began. */
  toggleSessionId?: string | null | undefined;
}

/**
 * Session of `ownerKey` that already existed when the pointer went down,
 * regardless of whether its show has been acknowledged yet.
 *
 * A click must be able to CLOSE a preview that is still in flight: requiring the
 * `shown` ack here left the click falling through to the open/refresh path while
 * the show completed later, so the user saw "click to close, nothing happens,
 * then it opens anyway".
 */
export function trackedPreviewSessionFor(ownerKey: string): string | null {
  const current = session.current;
  return current?.ownerKey === ownerKey ? current.id : null;
}

/**
 * Open the grouped preview for `windows`, owned by the dock item `ownerKey`.
 *
 * - no session / another item's session: a new session replaces it (switch)
 * - same item, `toggle`: the session is closed (click on the same icon)
 * - same item, hover: content/anchor are refreshed in place, nothing closes
 *
 * A new session id is issued on every real open so stale webview events are
 * ignored.
 */
export async function openPreviewWidget(
  ownerKey: string,
  itemEl: HTMLElement,
  windows: UserAppWindow[],
  t0Date: number | undefined,
  options: OpenPreviewOptions,
): Promise<void> {
  const seq = ++openSeq;
  try {
    await ensurePreviewListeners();
  } catch (error) {
    console.error("[weg-preview] failed to register lifecycle listeners", error);
    return;
  }
  if (seq !== openSeq || !itemEl.isConnected) return;

  const current = session.current;
  const sameOwner = current !== null && current.ownerKey === ownerKey;
  // A toggle closes the session that existed at pointer-down, even if its show
  // has not been acknowledged yet. A keyboard activation (`undefined`) has no
  // pointer snapshot and falls back to the confirmed-visible session.
  const toggleRequested = options.toggleSessionId === undefined
    ? ackedSessionId !== null && ackedSessionId === current?.id
    : options.toggleSessionId === current?.id;
  if (sameOwner && current && options.toggle && toggleRequested) {
    // Toggle: clicking the same grouped icon while its preview is open closes it.
    // This is the standard taskbar grouped-preview behavior (click to open, click
    // again to dismiss), not a no-op dedup.
    debug("preview-toggle-close", { pressedSessionId: options.toggleSessionId });
    dockPopups.closePreview("same-item-click");
    return;
  }

  const preview = previewSettings();
  const groupKey = windows[0] ? appKeyOf(windows[0]) : "";
  const signature = signatureOf(windows);
  const anchor = await computeAnchor(itemEl);
  if (seq !== openSeq || !itemEl.isConnected || dockPopups.isContextMenuOpen) return;
  const anchorKey = `${anchor.x},${anchor.y}`;
  const geom = snapshotTriggerGeometry(itemEl);

  if (sameOwner && current) {
    if (current.signature === signature && session.lastAnchorKey === anchorKey) {
      debug("preview-request", { reason: ackedSessionId === current.id ? "already-open" : "opening" });
      return;
    }
    // same item: only the content and/or the anchor changed, refresh the
    // existing session without rebuilding it (no hide/show flicker)
    current.signature = signature;
    current.hwnds = windows.map((w) => w.hwnd);
    session.lastAnchorKey = anchorKey;
    sendTrigger(groupKey, signature, current.id, windows, preview, anchor, t0Date, geom);
    startLiveRefresh(current.hwnds);
    debug("preview-request", { reason: "refresh" });
    return;
  }

  const previewSessionId = crypto.randomUUID();
  rememberIn(issuedSessions, previewSessionId);
  session.current = {
    id: previewSessionId,
    ownerKey,
    groupKey,
    signature,
    hwnds: windows.map((w) => w.hwnd),
  };
  session.lastAnchorKey = anchorKey;
  ackedSessionId = null;
  sendTrigger(groupKey, signature, previewSessionId, windows, preview, anchor, t0Date, geom);
  startLiveRefresh(session.current.hwnds);
  dockPopups.notePreviewOpened(ownerKey, previewSessionId);
  debug("preview-request", { reason: current ? "switch" : "new-session" });
}

/**
 * Keeps an open session of `ownerKey` in sync with its live group: re-sends the
 * trigger when the window set changed (window opened/closed while the preview
 * is open). No-op when nothing changed or the item owns no session.
 */
export function refreshPreviewWidget(ownerKey: string, itemEl: HTMLElement, windows: UserAppWindow[]): void {
  const current = session.current;
  if (!current || current.ownerKey !== ownerKey) return;
  if (current.signature === signatureOf(windows)) return;
  void openPreviewWidget(ownerKey, itemEl, windows, undefined, { toggle: false });
}

/**
 * Geometry correlated with one trigger, taken at each authoritative layer:
 * icon DOM rect (dock frontend), physical icon rect (after scale/monitor
 * conversion), monitor rect and the dock's own native window rect (taskbar
 * body surface). Forwarded inside the trigger payload so the preview webview
 * folds everything into a single atomic frame trace for the same session.
 */
interface TriggerGeometry {
  iconDomRect: { left: number; top: number; width: number; height: number };
  iconPhysicalRect: { x: number; y: number; width: number; height: number };
  monitor: { left: number; top: number; right: number; bottom: number };
  taskbarRect: { x: number; y: number; width: number; height: number };
  scaleFactor: number;
}

function snapshotTriggerGeometry(itemEl: HTMLElement): TriggerGeometry {
  const scaleFactor = systemState.currentMonitor.scaleFactor || globalThis.devicePixelRatio || 1;
  const hitbox = settingsState.widgetRect.hitboxRect;
  const dpr = globalThis.devicePixelRatio || 1;
  const origin = screenOriginCache?.windowInnerPos;
  const webview = screenOriginCache?.webviewPos;
  const x = origin ? origin.x + (webview?.x ?? 0) : hitbox.left;
  const y = origin ? origin.y + (webview?.y ?? 0) : hitbox.top;
  const dom = itemEl.getBoundingClientRect();
  const frame = Widget.self.frame;
  return {
    iconDomRect: { left: dom.left, top: dom.top, width: dom.width, height: dom.height },
    iconPhysicalRect: {
      x: x + Math.round(dom.left * dpr),
      y: y + Math.round(dom.top * dpr),
      width: Math.round(dom.width * dpr),
      height: Math.round(dom.height * dpr),
    },
    monitor: { ...systemState.currentMonitor.rect },
    // the dock's own native window is the taskbar body surface
    taskbarRect: { x: frame.x, y: frame.y, width: frame.width, height: frame.height },
    scaleFactor,
  };
}

function sendTrigger(
  groupKey: string,
  signature: string,
  previewSessionId: string,
  windows: UserAppWindow[],
  preview: ReturnType<typeof previewSettings>,
  anchor: PreviewAnchorResult,
  t0Date?: number,
  geom?: TriggerGeometry,
): void {
  invoke(SeelenCommand.TriggerWidget, {
    payload: {
      id: PREVIEW_WIDGET_ID as WidgetId,
      desiredPosition: { x: anchor.x, y: anchor.y },
      alignX: anchor.alignX,
      alignY: anchor.alignY,
      customArgs: {
        hideOnFocusLoss: false,
        previewSessionId,
        sourceMonitorId: Widget.getCurrent().decoded.monitorId,
        groupKey,
        windowSignature: signature,
        hwnds: windows.map((w) => w.hwnd),
        position: settingsState.position,
        t0Date,
        animated: preview.animated,
        animationDuration: preview.animationDuration,
        geometry: geom,
      },
    },
  }).catch((error) => {
    // the trigger never reached the preview: nothing will show, so the
    // session must not stay "open" (Esc poll, live refresh, autohide gate)
    console.error("[weg-preview] trigger failed", error);
    if (session.current?.id !== previewSessionId) return;
    resetSession();
    dockPopups.notePreviewClosed(previewSessionId, "show-aborted");
  });
}
