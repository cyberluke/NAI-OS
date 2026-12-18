import { Alignment } from "@seelen-ui/types";
import { Mutex } from "../../../utils/async.ts";
import { adjustPositionByPlacement, fitIntoMonitor, monitorAt } from "../positioning.ts";
import { Widget_2 } from "./2_triggering.ts";

/**
 * Explicit-validity frame model.
 *
 * `initialized` is the single source of truth for "the geometry is known".
 * The tuple (0,0,0,0) alone NEVER means "known": an uninitialized frame is
 * `initialized: false` and must not be consumed by placement code until it is
 * explicitly hydrated (see `hydrateFromNative` / `executeAutoSize`).
 */
export interface OptimisticFrame {
  initialized: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
}

export const OPTIMISTIC_FRAME = new Mutex<OptimisticFrame>({
  initialized: false,
  x: 0,
  y: 0,
  width: 0,
  height: 0,
});

function isFrameValid(frame: { width: number; height: number }): boolean {
  return Number.isFinite(frame.width) && frame.width > 0 &&
    Number.isFinite(frame.height) && frame.height > 0;
}

/** Hard invariant used before any `show()` of an autosized popup. */
export function isOptimisticFrameValid(frame: OptimisticFrame): boolean {
  return frame.initialized && isFrameValid(frame) && Number.isFinite(frame.x) &&
    Number.isFinite(frame.y);
}

/**
 * First-use hydration of the optimistic frame from the already-probed native
 * geometry. This is eager and deterministic: it does not wait for a future
 * `onResized` / `onMoved` event to make the state valid. Native events become
 * pure reconciliation afterwards.
 */
export function initOptimisticFrame(widget: Widget_2): void {
  OPTIMISTIC_FRAME.runExclusive((ref) => {
    hydrateFromNative(ref, widget);
  });

  widget.onResized((e) => {
    OPTIMISTIC_FRAME.runExclusive((ref) => {
      ref.width = e.width;
      ref.height = e.height;
      if (isFrameValid(ref)) {
        ref.initialized = true;
      }
    });
  });

  widget.onMoved((e) => {
    OPTIMISTIC_FRAME.runExclusive((ref) => {
      ref.x = e.x;
      ref.y = e.y;
      if (isFrameValid(ref)) {
        ref.initialized = true;
      }
    });
  });
}

function hydrateFromNative(ref: OptimisticFrame, widget: Widget_2): void {
  if (ref.initialized) return;
  const native = widget.frame;
  if (isFrameValid(native)) {
    ref.x = native.x;
    ref.y = native.y;
    ref.width = native.width;
    ref.height = native.height;
    ref.initialized = true;
  }
}

interface AutoSizerState {
  enabled: boolean;
  /** From which side the widget will grow */
  originX?: Alignment | null;
  /** From which side the widget will grow */
  originY?: Alignment | null;
  element: HTMLElement;
  fitOnScreen: boolean;
  /** Anchor of the latest trigger, used for the absolute first-frame placement. */
  anchor?: { x: number; y: number } | null;
  /** Target monitor scale factor (DPI/100) for anchored triggers. */
  targetScaleFactor?: number | null;
  /**
   * While > 0 the ResizeObserver is inert: a popup trigger session owns the
   * geometry end-to-end (measure → anchored placement → geometry gate), and the
   * observer's content-driven reconciliation would otherwise overwrite the
   * anchored frame with the pre-content full-window measurement.
   */
  suspendObserver: number;
  /**
   * Active preview session id (from the trigger's customArgs). The measurement
   * root must carry a matching `data-preview-session-id` so a stale container
   * from an older session is never measured.
   */
  sessionId: string | null;
  /**
   * When true (e.g. `@seelen/weg-preview`), the measurement root MUST be the
   * `[data-popup-measure-root]` container with a matching session id. There is no
   * `#root`/`body` fallback: a missing/detached/mismatched root rejects the
   * measurement (returns null) so the session aborts hidden + non-interactive.
   */
  strictMeasureRoot: boolean;
  /**
   * Authoritative content size (CSS px) provided by the widget's layout model via
   * the content-ready handshake. When set, `executeAutoSize` uses this instead of
   * the DOM measurement — the layout model knows the exact bounded popup size,
   * while a DOM measurement of a window-filling container is unreliable.
   */
  overrideMeasuredSize: { width: number; height: number } | null;
}

export class Widget_3 extends Widget_2 {
  protected autoSize: AutoSizerState = {
    enabled: false,
    element: document.body,
    fitOnScreen: true,
    anchor: null,
    targetScaleFactor: null,
    suspendObserver: 0,
    sessionId: null,
    strictMeasureRoot: false,
    overrideMeasuredSize: null,
  };

  constructor() {
    super();
    this.executeAutoSize = this.executeAutoSize.bind(this);
  }

  /** Suspend the ResizeObserver's autosize while a popup trigger owns geometry. */
  protected suspendAutoSizeObserver(): void {
    this.autoSize.suspendObserver += 1;
  }

  /** Resume the ResizeObserver's autosize after the trigger session settled. */
  protected resumeAutoSizeObserver(): void {
    this.autoSize.suspendObserver = Math.max(0, this.autoSize.suspendObserver - 1);
  }

  protected setupAutoSizer(element: HTMLElement, fitOnScreen: boolean): void {
    this.autoSize = { ...this.autoSize, element, fitOnScreen, enabled: true };

    // Resizability is configured natively on WebviewWindowBuilder in webview.rs;
    // calling window.setResizable(false) from JS makes tao overwrite GWL_STYLE
    // back to WS_CAPTION | WS_SYSMENU, causing native titlebars on secondary monitors.

    // Runs synchronously before the popup-preset trigger callback (registered
    // later), so the anchor/align are stored before `executeAutoSize()` reads
    // them in the same trigger dispatch.
    this.onTrigger(({ desiredPosition, alignX, alignY, customArgs }) => {
      this.autoSize.originX = alignX;
      this.autoSize.originY = alignY;
      this.autoSize.anchor = desiredPosition ? { x: desiredPosition.x, y: desiredPosition.y } : null;
      this.autoSize.sessionId =
        ((customArgs as Record<string, unknown> | undefined)?.previewSessionId as string | undefined) ??
          null;
      const injectedScale = Number(
        (customArgs as { geometry?: { scaleFactor?: number } } | undefined)?.geometry?.scaleFactor ?? 0,
      );
      const anchorScale = desiredPosition ? monitorAt(desiredPosition.x, desiredPosition.y)?.scaleFactor : undefined;
      this.autoSize.targetScaleFactor =
        (Number.isFinite(injectedScale) && injectedScale > 0 ? injectedScale : anchorScale) ?? null;
      this.autoSize.overrideMeasuredSize = null;
    });

    const observer = new ResizeObserver(this.executeAutoSize);
    observer.observe(element, {
      box: "border-box",
    });
  }

  /**
   * Converges the native window onto the final geometry.
   *
   * - Anchored (trigger path): absolute placement computed from the icon
   *   anchor + freshly measured size. Runs while hidden, before `show()`, so
   *   the first visible frame is already the final one (no delta from a
   *   previous/zero frame).
   * - Unanchored (ResizeObserver reconciliation): delta math against the last
   *   *valid* frame; the first measurement establishes the absolute size.
   *
   * The local optimistic frame is updated synchronously by
   * `__unsafe_setSelfPosition`, so placement code never depends on the async
   * native event to see the new geometry.
   */
  /**
   * Resolve the actual content element to measure. A popup that renders into a
   * generic full-window root (`#root`/`body`) must not be measured there: an
   * empty root fills the window and reports the full monitor. A popup-specific
   * container marked `data-popup-measure-root` is the authoritative content box.
   */
  /**
   * Resolve the measurement root. Returns null when the root is invalid for this
   * session (strict mode: missing/detached/session-mismatch), so the caller can
   * reject the measurement instead of falling back to a generic full-window root.
   */
  protected resolveMeasureElement(): HTMLElement | null {
    const marked = this.autoSize.element.querySelector<HTMLElement>(
      "[data-popup-measure-root]",
    );
    const markedValid = marked !== null && marked.isConnected;

    if (this.autoSize.strictMeasureRoot) {
      // Strict mode (e.g. `@seelen/weg-preview`): the marked container is the ONLY
      // authority, and it must belong to the active session. No `#root`/`body`
      // fallback — a missing/detached/mismatched root rejects the measurement.
      if (!markedValid) return null;
      const elSession = marked.getAttribute("data-preview-session-id");
      if (!elSession || elSession !== this.autoSize.sessionId) return null;
      return marked;
    }

    if (markedValid) {
      // Lenient mode: reject only a positively-stale container (both ids set and
      // different); an unbound container still resolves to the marked root.
      const elSession = marked.getAttribute("data-preview-session-id");
      if (
        this.autoSize.sessionId && elSession && elSession !== this.autoSize.sessionId
      ) {
        return this.autoSize.element; // stale session container: not authoritative
      }
      return marked;
    }
    return this.autoSize.element;
  }

  protected async executeAutoSize(): Promise<OptimisticFrame> {
    // A popup trigger session owns the geometry end-to-end; the ResizeObserver's
    // content-driven reconciliation is inert while suspended so it cannot
    // overwrite the anchored frame with the pre-content full-window measurement.
    //
    // CRITICAL: the suspend early-return must ONLY apply to the observer's
    // content-driven reconciliation (no anchor). The popup preset's ANCHORED
    // trigger path calls executeAutoSize() AFTER suspendAutoSizeObserver() and
    // sets autoSize.anchor + overrideMeasuredSize — it MUST still measure and
    // place. Returning early here would skip the anchored measurement entirely,
    // leaving the stale full-window frame in place, which the predicted-vs-
    // measured gate then rejects (predicted card size != full-window frame),
    // keeping the popup hidden forever.
    if (this.autoSize.suspendObserver > 0 && !this.autoSize.anchor) {
      return OPTIMISTIC_FRAME.runExclusive((ref) => ({ ...ref }));
    }
    const guard = await OPTIMISTIC_FRAME.acquire();
    try {
      const ref = guard.value;
      if (!ref.initialized) {
        hydrateFromNative(ref, this);
      }

      const overrideSize = this.autoSize.overrideMeasuredSize;
      this.autoSize.overrideMeasuredSize = null;
      const anchor = this.autoSize.anchor;
      const dpr = overrideSize && anchor
        ? (this.autoSize.targetScaleFactor || monitorAt(anchor.x, anchor.y)?.scaleFactor ||
          globalThis.window.devicePixelRatio || 1)
        : (globalThis.window.devicePixelRatio || 1);
      const measureEl = this.resolveMeasureElement();
      if (!measureEl) {
        // Strict-mode rejection: no valid session-bound measurement root. A null
        // sessionId is the benign pre-trigger probe (the ResizeObserver fires
        // before the dock/producer ever sent previewSessionId), NOT a real
        // rejection — stay silent so healthy boots have clean logs. Only warn
        // when a session IS set but its container is missing/detached/stale
        // (a genuine bug).
        if (this.autoSize.sessionId !== null) {
          console.warn(
            `[autosize] measurement root rejected (strict, no valid session-bound root)`,
            JSON.stringify({ sessionId: this.autoSize.sessionId }),
          );
        }
        return { ...ref, initialized: false };
      }
      // Measure the actual rendered box, not the scroll content extent:
      // `scrollWidth/Height` returns the full content size even when the popup
      // shell clamps it with max-width/max-height (a high-cardinality grid would
      // report the whole scroll extent). `getBoundingClientRect()` returns the
      // bounded shell — the size the native window should adopt.
      //
      // When the widget's layout model provided an authoritative content size via
      // the content-ready handshake (`overrideMeasuredSize`), use it directly —
      // the layout model knows the exact bounded popup size, while a DOM
      // measurement of a window-filling container is unreliable.
      const measured = overrideSize
        ? {
          width: Math.ceil(overrideSize.width * dpr),
          height: Math.ceil(overrideSize.height * dpr),
        }
        : (() => {
          const rect = measureEl.getBoundingClientRect();
          return {
            width: Math.ceil(rect.width * dpr),
            height: Math.ceil(rect.height * dpr),
          };
        })();

      // ── anchored: one absolute pass (position + size), before show() ──
      if (anchor) {
        const placed = adjustPositionByPlacement({
          frame: {
            x: anchor.x,
            y: anchor.y,
            width: measured.width,
            height: measured.height,
          },
          originX: this.autoSize.originX,
          originY: this.autoSize.originY,
          anchor,
        });

        const unchanged = ref.initialized && ref.x === placed.x && ref.y === placed.y &&
          ref.width === placed.width && ref.height === placed.height;

        if (!unchanged) {
          await this.__unsafe_setSelfPosition(
            {
              left: placed.x,
              top: placed.y,
              right: placed.x + placed.width,
              bottom: placed.y + placed.height,
            },
            ref,
            "autosize:anchored",
          );
        }
        return { ...ref };
      }

      // ── no anchor: size-only correction, delta against a valid frame ──
      if (!ref.initialized) {
        // The window is created hidden at the monitor's default size, so the
        // first ResizeObserver fire measures the full-window (empty) content
        // area and would "fit" the window to the whole monitor — destroying any
        // later anchored placement. Never inflate an uninitialized frame up to
        // the current native window size: only establish a measured content box
        // that is genuinely smaller (a real content box, not the empty
        // full-window state). The anchored trigger path owns absolute placement.
        const native = this.frame;
        const inflatesToWindow = native.width > 0 &&
          (measured.width >= native.width || measured.height >= native.height);
        if (inflatesToWindow) {
          return { ...ref };
        }
        const origin = this.position;
        const first = fitIntoMonitor({ x: origin.x, y: origin.y, ...measured });
        await this.__unsafe_setSelfPosition(
          {
            left: first.x,
            top: first.y,
            right: first.x + first.width,
            bottom: first.y + first.height,
          },
          ref,
          "autosize:init",
        );
        return { ...ref };
      }

      const widthDiff = measured.width - ref.width;
      const heightDiff = measured.height - ref.height;

      // Only update if the difference is more than 1px (avoid infinite loops from decimal differences)
      if (widthDiff === 0 && heightDiff === 0) {
        return { ...ref };
      }

      // Never grow the window back out to the monitor on an unanchored
      // reconciliation: the observer can measure the full-window (empty) content
      // area right after an anchored placement shrank the window, and a positive
      // diff would re-inflate it to the monitor, destroying the anchored frame.
      // Unanchored reconciliation only ever shrinks to the measured content box.
      if (widthDiff > 0 || heightDiff > 0) {
        return { ...ref };
      }

      let frame = {
        x: ref.x,
        y: ref.y,
        width: measured.width,
        height: measured.height,
      };

      if (this.autoSize.originX === Alignment.Center) {
        frame.x -= widthDiff / 2;
      } else if (this.autoSize.originX === Alignment.End) {
        frame.x -= widthDiff;
      }

      if (this.autoSize.originY === Alignment.Center) {
        frame.y -= heightDiff / 2;
      } else if (this.autoSize.originY === Alignment.End) {
        frame.y -= heightDiff;
      }

      if (this.autoSize.fitOnScreen) {
        frame = fitIntoMonitor(frame);
      }

      await this.__unsafe_setSelfPosition(
        {
          left: frame.x,
          top: frame.y,
          right: frame.x + frame.width,
          bottom: frame.y + frame.height,
        },
        ref,
        "autosize:delta",
      );
      return { ...ref };
    } finally {
      guard.release();
    }
  }
}
