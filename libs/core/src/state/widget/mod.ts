import {
  type Alignment,
  type GenericWidgetSettings,
  type Rect,
  type Widget as IWidget,
  type WidgetConfigDefinition,
  type WidgetId,
  WidgetPreset,
  type WidgetSettingItem,
  WidgetStatus,
} from "@seelen-ui/types";
import { invoke, SeelenCommand, SeelenEvent } from "../../handlers/mod.ts";
import { decodeBase64Url } from "@std/encoding";
import { debounce } from "../../utils/async.ts";
import { contextMenuSessionId } from "./context_menu.ts";
import { adjustPositionByPlacement, fitIntoMonitor, initMonitorsState, monitorAt } from "./positioning.ts";
export { adjustPositionByPlacement, fitIntoMonitor, monitorAt, monitors } from "./positioning.ts";
import { startThemingTool } from "../theme/theming.ts";
import type { InitWidgetOptions, ReadyWidgetOptions, WidgetInformation } from "./interfaces.ts";
import { disableAnimationsOnPerformanceMode } from "./performance.ts";
import { subscribe } from "../../handlers/mod.ts";
import { WidgetBasics } from "./abstractions/mod.ts";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { initOptimisticFrame, isOptimisticFrameValid, OPTIMISTIC_FRAME } from "./abstractions/3_autosize.ts";

interface WidgetInternalState {
  initialized: boolean;
  ready: boolean;
  firstFocus: boolean;
}

/**
 * Represents the widget instance running in the current webview
 */
export class Widget extends WidgetBasics {
  /**
   * Alternative accesor for the current running widget.\
   * Will throw if the library is being used on a non NAI OS environment
   */
  static getCurrent(): Widget {
    const scope = globalThis as ExtendedGlobalThis;
    if (!scope.__SLU_WIDGET) {
      throw new Error("The library is being used on a non NAI OS environment");
    }
    return (
      scope.__SLU_WIDGET_INSTANCE || (scope.__SLU_WIDGET_INSTANCE = new Widget(scope.__SLU_WIDGET))
    );
  }

  /** The current running widget */
  static get self(): Widget {
    return Widget.getCurrent();
  }

  /** widget id */
  public readonly id: WidgetId;
  /** widget definition */
  public readonly def: IWidget;
  /** decoded widget instance information */
  public readonly decoded: WidgetInformation;

  /**
   * Widget preset for the capability chain (`Widget_4` re-asserts topmost on
   * show for popups; dependency inversion — the chain never touches `def`).
   */
  protected override get preset(): WidgetPreset {
    return this.def.preset;
  }

  private runtimeState: WidgetInternalState = {
    initialized: false,
    ready: false,
    firstFocus: true,
  };

  private constructor(widget: IWidget) {
    super();

    this.def = widget;

    const [id, query] = getDecodedWebviewLabel();
    const params = new URLSearchParams(query);
    const paramsObj = Object.freeze(Object.fromEntries(params));

    this.id = id as WidgetId;
    this.decoded = Object.freeze({
      label: `${id}${query ? `?${query}` : ""}`,
      monitorId: paramsObj.monitorId || null,
      instanceId: paramsObj.instanceId || null,
      params: Object.freeze(Object.fromEntries(params)),
    });
  }

  /** Returns if the widget is ready */
  get isReady(): boolean {
    return this.runtimeState.ready;
  }

  /** Returns the default config of the widget, declared on the widget definition */
  public getDefaultConfig(): GenericWidgetSettings {
    const config: GenericWidgetSettings = { enabled: true };
    for (const definition of this.def.settings) {
      Object.assign(config, getDefinitionDefaultValues(definition));
    }
    return config;
  }

  /** Will apply the recommended settings for a desktop widget */
  private applyDesktopPreset(): void {}

  /** Will apply the recommended settings for an overlay widget */
  private applyOverlayPreset(): void {}

  public override hide(): Promise<void> {
    if (this.preset === WidgetPreset.Popup) {
      // Closing is a lifecycle transition, not merely a native visibility
      // call. Cancel every preparation/show continuation for the old popup.
      popupTriggerGeneration += 1;
      this.autoSize.anchor = null;
      this.autoSize.overrideMeasuredSize = null;
      this.autoSize.targetScaleFactor = null;
      this.autoSize.sessionId = null;
      this.resumeAutoSizeObserver();
    }
    return super.hide();
  }

  /**
   * Will apply the recommended settings for a popup widget.
   *
   * Prepare-before-show lifecycle (autosized popups):
   *
   *   trigger
   *   → content is already set (the widget's own onTrigger handler is
   *     registered before this one, so $state updates are applied)
   *   → deterministic layout readiness point (rAF = after DOM commit)
   *   → executeAutoSize() while hidden: measures, computes the absolute
   *     anchored placement, applies native size+position and updates the
   *     optimistic frame synchronously
   *   → hard invariant validation of the resolved frame
   *   → show() — the very first visible frame is the final frame
   *
   * No `(0,0)` fallback, no visible corrective reposition after show.
   */
  private applyPopupPreset(): void {
    this.onTrigger(async ({ desiredPosition, alignX, alignY, customArgs, instanceId }) => {
      const generation = ++popupTriggerGeneration;
      const tStart = performance.now();

      // Toggle semantics for simple panel popups (toolbar/dock plugin buttons,
      // settings cog): a bare trigger (no custom args, no instance id) on an
      // already-visible popup hides it instead of re-showing it. Session-driven
      // popups (weg-preview), context menus and dialogs pass args/instance ids
      // and never toggle.
      const isBareTrigger = !customArgs && !instanceId;
      const bareTriggerVisible = isBareTrigger && (await this.window.isVisible().catch(() => false));
      if (generation !== popupTriggerGeneration) return;
      if (bareTriggerVisible) {
        console.debug(
          `[popup] toggle: hiding already-visible popup`,
          JSON.stringify({ widget: this.id, generation }),
        );
        await this.hide().catch(() => {});
        return;
      }

      // Cross-webview show-gate outcome. Diagnostic for the owning webview's
      // console, and the ONLY acknowledgement an opener gets of whether this
      // popup actually became visible: `instanceId` (multi-instance widgets such
      // as the context menu) and `previewSessionId` (session-driven popups such
      // as the dock preview) let the opener correlate the outcome with the
      // trigger it issued, so it can drop state for an aborted show and re-issue
      // a dismissal that raced an in-flight show.
      const reportOutcome = (outcome: string, detail: Record<string, unknown>) => {
        getCurrentWebview()
          .emit("popup:show-outcome", {
            widget: this.id,
            generation,
            outcome,
            instanceId: instanceId ?? null,
            previewSessionId: (customArgs as Record<string, unknown> | undefined)?.previewSessionId ?? null,
            popupSessionId: contextMenuSessionId((customArgs as { menu?: { meta?: unknown } } | undefined)?.menu?.meta),
            desiredPosition: desiredPosition ?? null,
            ...detail,
          })
          .catch(() => {});
      };
      let observerReleased = false;
      const releaseObserver = () => {
        if (!observerReleased) {
          observerReleased = true;
          this.resumeAutoSizeObserver();
        }
      };
      const abort = (outcome: string, detail: Record<string, unknown>) => {
        if (generation !== popupTriggerGeneration) return;
        reportOutcome(outcome, detail);
        // hide() calls resumeAutoSizeObserver() synchronously on Popup preset.
        observerReleased = true;
        // A warm popup may still be visible from the previous trigger. An
        // aborted preparation must not leave that surface click-through.
        void this.hide().catch((error) => console.error("[popup] failed to hide aborted popup", error));
      };

      // The trigger session owns the geometry end-to-end (measure → anchored
      // placement → geometry gate). Suspend the ResizeObserver's autosize so its
      // content-driven reconciliation cannot overwrite the anchored frame with
      // the pre-content full-window measurement mid-lifecycle.
      this.suspendAutoSizeObserver();

      try {
        // Bootstrap state of the pod surface: fully non-interactive until the
        // final geometry is verified. Hidden windows are already not hit-tested
        // by the OS; the explicit ignore-cursor flag keeps the same pass-through
        // semantics deterministic across the show() transition.
        // Native failures abort the lifecycle explicitly; no failure may leave
        // the owning dock tracking an invisible/non-interactive popup as open.
        await this.window.setIgnoreCursorEvents(true).catch((error) => {
          abort("abort-input-disable-failed", { error: String(error) });
        });
        if (generation !== popupTriggerGeneration) return;

        // Render-before-measure: the popup content (cards) renders asynchronously
        // after the trigger updates state. Measuring `#root` before the real
        // container exists yields the full-window size. Wait for the widget's own
        // session-scoped content-ready signal (set by the rendered component) so
        // the measurement reads the actual popup container, not the empty root.
        const previewSessionIdEarly = (customArgs as Record<string, unknown> | undefined)?.previewSessionId;
        const popupTraceEnabled = Boolean(
          String(previewSessionIdEarly ?? "").startsWith("acc-") ||
            (globalThis as Record<string, unknown>).__NAI_POPUP_TRACE__ === true,
        );
        const logPopupTrace = (message: string, payload: unknown) => {
          if (popupTraceEnabled) {
            console.info(message, JSON.stringify(payload));
          } else {
            console.debug(message, JSON.stringify(payload));
          }
        };
        // predicted layout size carried by the content-ready signal (CSS px), used
        // by the predicted-vs-measured gate after the DOM measurement
        let predictedSize: { width: number; height: number } | null = null;
        if (previewSessionIdEarly) {
          const contentReady = await this.waitForPopupContentReady(String(previewSessionIdEarly), generation);
          if (generation !== popupTriggerGeneration) return; // superseded/closed
          if (!contentReady) {
            // Fail closed: the content-ready signal never arrived, so the real
            // popup container may not exist. Do NOT measure whatever DOM happens to
            // be there (that recreates the full-window measurement defect). Abort
            // the session: stay hidden, stay non-interactive, restore the observer.
            console.warn(
              `[popup] content-ready timeout, aborting session (fail closed)`,
              JSON.stringify({ widget: this.id, generation, previewSessionId: previewSessionIdEarly }),
            );
            abort("abort-content-ready-timeout", {});
            return;
          }
          predictedSize = contentReady;
        } else {
          // no session id: fall back to a single committed frame
          await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
          if (generation !== popupTriggerGeneration) return; // superseded trigger
        }

        // Diagnostics-only slow-preparation probe (acceptance mode): widen the
        // window between WebView creation and geometry readiness so the
        // hidden/non-hit-testable state of the bootstrap surface can be
        // observed deterministically. The window is created `visible(false)`
        // and `show()` only runs after the final rect is validated, so the
        // probe proves the window stays hidden and non-interactive throughout.
        const slowMs = Number((customArgs as Record<string, unknown> | undefined)?.slowPreparationMs ?? 0);
        if (slowMs > 0) {
          await new Promise<void>((resolve) => setTimeout(resolve, slowMs));
          if (generation !== popupTriggerGeneration) return;
        }

        const targetMonitor = desiredPosition ? monitorAt(desiredPosition.x, desiredPosition.y) : null;
        const injectedScale = Number(
          (customArgs as { geometry?: { scaleFactor?: number } } | undefined)?.geometry?.scaleFactor ?? 0,
        );
        const targetDpr =
          (Number.isFinite(injectedScale) && injectedScale > 0 ? injectedScale : targetMonitor?.scaleFactor) ||
          globalThis.devicePixelRatio || 1;

        let frame = null as null | ReturnType<typeof snapshotFrame>;
        if (this.autoSize.enabled) {
          this.autoSize.targetScaleFactor = targetDpr;
          // The content-ready handshake carried the layout model's predicted popup
          // size (CSS px). Use it as the authoritative content size for the native
          // rect — the layout model knows the exact bounded popup size, while a DOM
          // measurement of a window-filling container is unreliable.
          if (predictedSize) {
            this.autoSize.overrideMeasuredSize = predictedSize;
          }
          // measure → absolute placement → native apply → synchronous local
          // frame update, all before the window becomes visible
          frame = await this.executeAutoSize().catch((error) => {
            abort("abort-autosize-failed", { error: String(error) });
            return null;
          });
          if (generation !== popupTriggerGeneration) return;
          logPopupTrace(`[popup] autosize pass`, {
            widget: this.id,
            generation,
            anchor: this.autoSize.anchor ?? null,
            targetDpr,
            frame,
          });
        } else if (desiredPosition) {
          await this.adjustAndSetPosition(desiredPosition.x, desiredPosition.y, alignX, alignY).catch((error) => {
            abort("abort-position-failed", { error: String(error) });
          });
          if (generation !== popupTriggerGeneration) return;
          frame = await OPTIMISTIC_FRAME.runExclusive(snapshotFrame);
        }
        if (generation !== popupTriggerGeneration) return;

        // Hard invariant: never show an unresolved rectangle; never substitute
        // (0,0) for an unknown frame.
        if (!frame || !isOptimisticFrameValid(frame)) {
          console.warn(
            `[popup] frame not ready, keeping hidden`,
            JSON.stringify({ widget: this.id, generation, frame }),
          );
          abort("abort-frame-not-ready", { frame });
          return;
        }

        // Reject a bogus full-monitor measurement: when the content-ready signal
        // confirmed a real popup container exists, a frame that fills the whole
        // monitor is the empty/viewport root being mis-measured, not real content.
        // Stay hidden and non-interactive rather than show a giant overlay.
        if (previewSessionIdEarly) {
          const monitor = targetMonitor ?? monitorAt(frame.x, frame.y);
          logPopupTrace(`[popup] full-monitor gate eval`, {
            widget: this.id,
            generation,
            frame: { x: frame.x, y: frame.y, width: frame.width, height: frame.height },
            monitor: monitor
              ? {
                left: monitor.rect.left,
                top: monitor.rect.top,
                right: monitor.rect.right,
                bottom: monitor.rect.bottom,
              }
              : null,
          });
          if (monitor) {
            const monitorW = monitor.rect.right - monitor.rect.left;
            const monitorH = monitor.rect.bottom - monitor.rect.top;
            const fillsMonitor = frame.width >= monitorW - 2 && frame.height >= monitorH - 2;
            if (fillsMonitor) {
              console.warn(
                `[popup] measurement filled the whole monitor, rejecting (bogus root measurement)`,
                JSON.stringify({
                  widget: this.id,
                  generation,
                  frame,
                  monitor: { width: monitorW, height: monitorH },
                }),
              );
              abort("abort-full-monitor", { frame });
              return;
            }
          }
        }

        // Predicted-vs-measured gate: the content-ready signal carried the layout
        // model's predicted popup size (CSS px). The measured frame is physical
        // (CSS × targetDpr). Convert and compare within tolerance (4 CSS px or 2%, the
        // larger per axis). A finite measurement that wildly disagrees with the
        // layout model is a measurement error — reject it, stay hidden.
        if (predictedSize) {
          const dprForGate = targetDpr;
          const measuredCssW = frame.width / dprForGate;
          const measuredCssH = frame.height / dprForGate;
          const tolW = Math.max(4, predictedSize.width * 0.02);
          const tolH = Math.max(4, predictedSize.height * 0.02);
          const widthOk = Math.abs(measuredCssW - predictedSize.width) <= tolW;
          const heightOk = Math.abs(measuredCssH - predictedSize.height) <= tolH;
          if (!widthOk || !heightOk) {
            console.warn(
              `[popup] predicted-vs-measured mismatch, rejecting (measurement error)`,
              JSON.stringify({
                widget: this.id,
                generation,
                predicted: predictedSize,
                measuredCss: { width: measuredCssW, height: measuredCssH },
                dprForGate,
                tolerance: { width: tolW, height: tolH },
              }),
            );
            abort("abort-predicted-vs-measured", {
              predicted: predictedSize,
              measuredCss: { width: measuredCssW, height: measuredCssH },
            });
            return;
          }
        }

        // ── OS readback + verification WHILE HIDDEN (before any visible frame) ──
        // `executeAutoSize` already moved/sized the native HWND atomically via
        // `SetWindowPos`, updating `this.frame`. Avoid an extra pre-show rAF +
        // dual IPC roundtrip when `this.frame` already holds a valid rect; only
        // query OS position/size when `this.frame` is empty.
        const dpr = targetDpr;
        let nativeBeforeShow = { ...this.frame };
        if (nativeBeforeShow.width <= 0 || nativeBeforeShow.height <= 0) {
          const [beforePos, beforeSize] = await Promise.all([
            this.window.outerPosition().catch(() => ({ x: 0, y: 0 })),
            this.window.outerSize().catch(() => ({ width: 0, height: 0 })),
          ]);
          nativeBeforeShow = { ...beforePos, ...beforeSize };
          if (generation !== popupTriggerGeneration) return;
        }
        const onMonitor = (targetMonitor ?? monitorAt(frame.x, frame.y) ?? null) !== null;
        const geometryVerified = isOptimisticFrameValid(frame) && onMonitor;

        // hidden-preparation duration of this exact session: from the trigger
        // dispatch until the moment the validated rect is made visible
        const hiddenWindowUs = Math.max(0, Math.round((performance.now() - tStart) * 1000));

        // deterministic evidence bridge into the widget's own frontend: the
        // widget (if it defines the hook) folds this into its atomic trace
        const previewSessionId = (customArgs as Record<string, unknown> | undefined)?.previewSessionId ?? null;
        const pushEvidence = (cursorEnabledAfterGeometryVerification: boolean, nativeRect: unknown) => {
          const scope = globalThis as typeof globalThis & {
            __SLU_ON_POPUP_FRAME?: (e: Record<string, unknown>) => void;
          };
          scope.__SLU_ON_POPUP_FRAME?.({
            previewSessionId,
            dpr,
            geometryVerified,
            hiddenWindowUs,
            initialIgnoreCursorEvents: true,
            cursorEnabledAfterGeometryVerification,
            nativeAfterShow: nativeRect,
          });
        };

        if (!geometryVerified) {
          console.warn(
            `[popup] geometry not verified (pre-show), keeping hidden + non-interactive`,
            JSON.stringify({ widget: this.id, generation, frame, nativeBeforeShow, dpr }),
          );
          abort("abort-geometry-not-verified", { frame, nativeBeforeShow });
          pushEvidence(false, nativeBeforeShow);
          return; // never shown, never interactive
        }

        // Geometry verified while hidden. If the popup is currently visible on a
        // DIFFERENT monitor (cross-monitor handover), hide it briefly so moving
        // across DPI boundaries never flashes the stale frame on the old monitor.
        const prevMonitor = monitorAt(nativeBeforeShow.x + 1, nativeBeforeShow.y + 1);
        const destMonitor = targetMonitor ?? monitorAt(frame.x + 1, frame.y + 1);
        if (prevMonitor && destMonitor && prevMonitor.id !== destMonitor.id) {
          const currentlyVisible = await this.window.isVisible().catch(() => false);
          if (currentlyVisible) {
            await this.window.hide().catch(() => {});
            if (generation !== popupTriggerGeneration) return;
          }
          await this.setPosition({
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
          }).catch(() => {});
          if (generation !== popupTriggerGeneration) return;
        }

        // Keep the ResizeObserver suspended across show() and setPosition() so
        // moving to a new-DPI monitor cannot clobber the anchored frame mid-show.
        await this.show().catch((error) => {
          abort("abort-show-failed", { error: String(error) });
        });
        if (generation !== popupTriggerGeneration) return;

        // Only force a second setPosition right after show() on cross-monitor
        // moves or when pre-show rect did not already match `frame`; same-monitor
        // triggers already committed the exact frame in `executeAutoSize` and the
        // verification pass below still repairs any DPI drift.
        const crossMonitor = !!(prevMonitor && destMonitor && prevMonitor.id !== destMonitor.id);
        if (
          crossMonitor ||
          Math.abs(nativeBeforeShow.x - frame.x) > 2 ||
          Math.abs(nativeBeforeShow.y - frame.y) > 2 ||
          Math.abs(nativeBeforeShow.width - frame.width) > 2 ||
          Math.abs(nativeBeforeShow.height - frame.height) > 2
        ) {
          await this.setPosition({
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
          }).catch((error) => {
            abort("abort-position-failed", { error: String(error) });
          });
          if (generation !== popupTriggerGeneration) return;
        }

        const inTolerance = (a: number, b: number, tol: number) => Math.abs(a - b) <= tol;
        const readNativeState = async () => {
          await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
          if (generation !== popupTriggerGeneration) return null;
          const [afterPos, afterSize, visible] = await Promise.all([
            this.window.outerPosition().catch(() => nativeBeforeShow),
            this.window.outerSize().catch(() => nativeBeforeShow),
            this.window.isVisible().catch(() => false),
          ]);
          return { nativeAfterShow: { ...afterPos, ...afterSize }, visible };
        };

        let readState = await readNativeState();
        if (!readState || generation !== popupTriggerGeneration) return;

        // On cross-DPI transitions (e.g. 2.25 <-> 2.0), WM_DPICHANGED can settle
        // one frame after show() and rescale the window once. If out of tolerance,
        // re-apply the anchored frame once after DPI settled before gating.
        const matchesFrame = (r: { x: number; y: number; width: number; height: number }) =>
          Number.isFinite(r.x) && Number.isFinite(r.y) &&
          Number.isFinite(r.width) && Number.isFinite(r.height) &&
          inTolerance(r.x, frame.x, 5) &&
          inTolerance(r.y, frame.y, 5) &&
          inTolerance(r.width, frame.width, 5) &&
          inTolerance(r.height, frame.height, 5);

        if (readState.visible && !matchesFrame(readState.nativeAfterShow)) {
          await this.setPosition({
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
          }).catch(() => {});
          readState = await readNativeState();
          if (!readState || generation !== popupTriggerGeneration) return;
        }

        releaseObserver();

        const { nativeAfterShow, visible } = readState;
        if (!visible || globalThis.document.documentElement.hasAttribute("data-widget-hidden")) {
          abort("abort-not-visible", { nativeAfterShow, visible });
          return;
        }

        const nativeOk = matchesFrame(nativeAfterShow);
        if (!nativeOk) {
          console.warn(
            `[popup] post-show native rect does not match expected frame, hiding + staying non-interactive`,
            JSON.stringify({ widget: this.id, generation, frame, nativeAfterShow, visible }),
          );
          pushEvidence(false, nativeAfterShow);
          abort("abort-post-show-geometry", { frame, nativeAfterShow });
          return; // never enabled input
        }

        await this.window.setIgnoreCursorEvents(false).catch((error) => {
          abort("abort-input-enable-failed", { error: String(error) });
        });
        if (generation !== popupTriggerGeneration) return;
        // Acknowledgement means the current session is actually visible AND
        // hit-testable, not just that show() resolved (possibly superseded).
        reportOutcome("shown", {
          frame: { x: frame.x, y: frame.y, width: frame.width, height: frame.height },
          nativeBeforeShow,
          nativeAfterShow,
          visible: true,
          interactive: true,
        });
        pushEvidence(true, nativeAfterShow);

        // temporary first-frame diagnostics, mirrored to the runtime logger via
        // ConsoleWrapper so they are capturable outside DevTools. Only emit at
        // info on opt-in trace, acceptance runs, or slow/geometry violations.
        const firstFramePayload = {
          widget: this.id,
          generation,
          previewSessionId,
          hiddenWindowUs,
          dpr,
          geometryVerified,
          // value just applied by setIgnoreCursorEvents(false): the surface is
          // interactive, so "ignore cursor" is false
          ignoreCursorAfterEnable: false,
          frameInitiallyValid: frame.initialized,
          measured: { width: frame.width, height: frame.height },
          anchor: desiredPosition ?? null,
          finalPhysicalRect: { x: frame.x, y: frame.y, w: frame.width, h: frame.height },
          nativeBeforeShow,
          nativeAfterShow,
        };
        if (popupTraceEnabled || !geometryVerified || hiddenWindowUs > 250_000) {
          console.info(`[popup] first-frame trace`, JSON.stringify(firstFramePayload));
        } else {
          console.debug(`[popup] first-frame trace`, JSON.stringify(firstFramePayload));
        }

        // A popup does not need keyboard foreground to render or receive pointer
        // events. Its configured dismissal policy remains in control; no focus().
        invoke(SeelenCommand.RecordBootStage, { stage: "popup.show.done" }).catch(() => {});
      } finally {
        releaseObserver();
      }
    });

    // Backend-initiated dismissal (native popup coordinator): outside-click on a
    // system panel, or supersession by another panel in the same exclusive group.
    // Runs the full `hide()` lifecycle so the generation and hide state stay
    // consistent with the shared popup preset — never a raw native hide.
    this.onDismiss((reason) => {
      console.debug(
        `[popup] backend dismiss requested`,
        JSON.stringify({ widget: this.id, reason }),
      );
      void this.hide().catch((error) => console.error("[popup] failed to hide dismissed popup", error));
    });
  }

  /**
   * Wait for the widget's rendered popup content to signal readiness for this
   * exact session. The rendered component (e.g. the preview card grid) sets
   * `globalThis.__SLU_POPUP_CONTENT_READY[sessionId] = { width, height }` (the
   * predicted layout size) once its real container exists in the DOM. Returns the
   * predicted size when the signal arrived (the entry is consumed so a stale entry
   * can't let a future session skip render synchronization), or `null` on timeout
   * or supersession — the caller must fail closed (abort the session) rather than
   * measure whatever DOM happens to exist.
   */
  private async waitForPopupContentReady(
    sessionId: string,
    generation: number,
  ): Promise<{ width: number; height: number } | null> {
    const scope = globalThis as typeof globalThis & {
      __SLU_POPUP_CONTENT_READY?: Record<string, { width: number; height: number }>;
    };
    const deadline = performance.now() + 500; // bounded grace, not a fixed layout delay
    while (performance.now() < deadline) {
      if (generation !== popupTriggerGeneration) return null; // superseded
      const signal = scope.__SLU_POPUP_CONTENT_READY?.[sessionId];
      if (signal) {
        // one committed frame after the signal so layout/paint settle
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
        if (generation !== popupTriggerGeneration) return null;
        // consume the entry so a stale entry can't let a future session skip
        // render synchronization
        if (scope.__SLU_POPUP_CONTENT_READY) {
          delete scope.__SLU_POPUP_CONTENT_READY[sessionId];
        }
        return signal;
      }
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    }
    return null; // timed out: content never signaled ready
  }

  private hideOnFocusLoss(): void {
    // The popup is non-focusable (WS_EX_NOACTIVATE): it never takes keyboard
    // focus, so `wasFocused` would never become true and the old guard never
    // dismissed it. Instead, track whether the popup is currently visible, and
    // hide it when global focus moves to any window that is not the popup itself
    // (or its owner). This is the standard click-outside-to-dismiss behavior for
    // a non-focusable popup.
    let visible = false;
    // Per-trigger opt-out: openers that own the dismissal lifecycle (e.g. the
    // dock's hard-gated menus) pass `customArgs.hideOnFocusLoss === false`.
    let dismissOnFocusLoss = true;

    // `GlobalFocusChanged` is NOT a pure foreground-switch event: the backend
    // re-emits it for the already-focused window on title changes
    // (ObjectNameChange) and on throttled move/resize (location change). A
    // browser tab title update or a terminal title tick therefore used to count
    // as "focus loss" and randomly dismissed visible popups. Only a change of
    // the foreground HWND is a focus loss; same-HWND re-emissions are ignored.
    let lastForegroundHwnd: number | null = null;
    invoke(SeelenCommand.GetFocusedApp)
      .then((focused) => {
        lastForegroundHwnd ??= focused.hwnd;
      })
      .catch(() => {});

    const hideDelayed = debounce(() => {
      this.hide();
      visible = false;
    }, 100);

    // Mark visible when the popup shows so the next outside focus dismisses it.
    this.onTrigger(({ customArgs }) => {
      visible = true;
      dismissOnFocusLoss = (customArgs as Record<string, unknown> | undefined)?.hideOnFocusLoss !== false;
      if (!dismissOnFocusLoss) {
        hideDelayed.cancel();
      }
    });

    subscribe(SeelenEvent.GlobalFocusChanged, ({ payload: focused }) => {
      const foregroundChanged = focused.hwnd !== lastForegroundHwnd;
      lastForegroundHwnd = focused.hwnd;

      const isSelf = focused.hwnd === this.windowId || focused.ownerHwnd === this.windowId;
      if (isSelf) {
        hideDelayed.cancel();
        return;
      }
      if (!foregroundChanged || !dismissOnFocusLoss) {
        return;
      }
      // Focus moved to a different window while the popup is visible → dismiss.
      if (visible) {
        hideDelayed();
      }
    });
  }

  /**
   * Will restore the saved position and size of the widget on start,
   * after that will store the position and size of the widget on change.
   */
  private async persistPositionAndSize(): Promise<void> {
    const storage = globalThis.window.localStorage;

    const [x, y, width, height] = [`x`, `y`, `width`, `height`].map((k) => storage.getItem(`${k}`));

    if (x && y) {
      const frame = await OPTIMISTIC_FRAME.runExclusive((ref) => ({
        x: Number(x),
        y: Number(y),
        width: this.autoSize.enabled ? ref.width : Number(width),
        height: this.autoSize.enabled ? ref.height : Number(height),
      }));

      const safeFrame = fitIntoMonitor(frame);
      await this.setPosition({
        left: safeFrame.x,
        top: safeFrame.y,
        right: safeFrame.x + safeFrame.width,
        bottom: safeFrame.y + safeFrame.height,
      });
    }

    this.onMoved(
      debounce((e) => {
        const { x, y } = e.payload;
        storage.setItem(`x`, x.toString());
        storage.setItem(`y`, y.toString());
        console.info(`Widget position saved: ${x} ${y}`);
      }, 500),
    );

    if (!this.autoSize.enabled) {
      this.onResized(
        debounce((e) => {
          const { width, height } = e.payload;
          storage.setItem(`width`, width.toString());
          storage.setItem(`height`, height.toString());
          console.info(`Widget size saved: ${width} ${height}`);
        }, 500),
      );
    }
  }

  // play with zoom level to reset device pixel ratio to 1:1
  private async normalizeDevicePixelRatio(): Promise<void> {
    // NOTE: intentionally *not* derived from `window.scaleFactor()` (the OS/monitor
    // DPI scale). That value doesn't necessarily match this webview's own unzoomed
    // devicePixelRatio (e.g. `window.scaleFactor()` = 1.5 was observed while the
    // webview's native devicePixelRatio was already 1), so using it as the
    // compensation source made the correction converge on the wrong target and spin
    // forever.
    //
    // Root cause is in tao itself: `Window::scale_factor()` is not a live query, it's
    // a cached field (`window_state.scale_factor`) that tao only ever refreshes from
    // the `WM_DPICHANGED` handler (tao's platform_impl/windows/event_loop.rs). Windows
    // does not reliably deliver `WM_DPICHANGED` to a window moved/resized while
    // hidden, so that cache can go stale and stay wrong indefinitely - unlike our own
    // `WindowsApi::get_monitor_scale_factor` (src/background/windows_api/mod.rs),
    // which calls `GetDpiForMonitor` live on every call. `globalThis.devicePixelRatio`
    // is ground truth for what the webview is actually rendering at regardless of
    // which upstream cache is stale, so we accumulate the correction from that
    // instead, folding the zoom already applied into the next reading.
    let zoom = 1;
    // onScaleChanged / onMoved / onResized / the retest below can all trigger a call
    // while a previous call's setZoom is still in flight. Without serializing them,
    // two calls can race on `zoom` and on the webview's actual zoom factor, so the
    // accumulator here permanently desyncs from what's really applied and the WARN
    // below fires forever. Chain calls onto this promise so only one runs at a time.
    let queue = Promise.resolve();

    let dprWarned = false;
    const normalizeDpr = (retry: number = 0) => {
      queue = queue.then(async () => {
        const dpr = globalThis.devicePixelRatio;
        if (dpr === 1) {
          dprWarned = false;
          return;
        }

        console.debug(`normalizeDpr: dpr = ${dpr}, current zoom = ${zoom}`);

        const nextZoom = zoom / dpr;
        await this.webview.setZoom(nextZoom);
        zoom = nextZoom;
        console.debug(`Zoom compensation set to ${zoom}`);

        // WebView2 commits devicePixelRatio asynchronously; give the renderer
        // a brief beat instead of immediately dividing zoom down to 0.015625.
        await new Promise((r) => setTimeout(r, 32));
        if (globalThis.devicePixelRatio !== 1) {
          if (document.hidden) {
            // Hidden webviews often defer compositor DPR updates until shown.
            return;
          }
          if (retry < 3) {
            normalizeDpr(retry + 1);
          } else if (!dprWarned) {
            dprWarned = true;
            console.warn(
              `DPR normalization failed! dpr = ${globalThis.devicePixelRatio}, zoom applied = ${zoom}`,
            );
          }
        }
      });
      return queue;
    };

    // onScaleChanged relies on WM_DPICHANGED, which is not reliably emitted for a
    // window that is repositioned while hidden (e.g. moved to another monitor before
    // being shown). onMoved/onResized do fire in that case, so re-check the scale
    // factor whenever the window's position or size changes.
    const recheckDpr = debounce(() => {
      if (globalThis.devicePixelRatio !== 1) {
        normalizeDpr();
      }
    }, 33);

    await this.window.onScaleChanged(recheckDpr);
    this.onMoved(recheckDpr);
    this.onResized(recheckDpr);
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) {
        recheckDpr();
      }
    });

    await normalizeDpr();
  }

  /**
   * Will initialize the widget based on the preset and mark it as `pending`, this function won't show the widget.
   * This should be called before any other action on the widget. After this you should call
   * `ready` to mark the widget as ready and show it.
   */
  public async init(options: InitWidgetOptions = {}): Promise<void> {
    if (this.runtimeState.initialized) {
      console.warn(`Widget already initialized`);
      return;
    }

    // the first library call marks the point where the widget module finished
    // evaluating in this webview
    this.runtimeState.initialized = true;
    await invoke(SeelenCommand.RecordBootStage, { stage: "widget.module.loaded" }).catch(() => {});
    await invoke(SeelenCommand.RecordBootStage, { stage: "widget.init.start" }).catch(() => {});

    try {
      await this.prepare();
      this._destroyOnHide = options.closeOnHide ?? this.def.lazy;
      if (options.normalizeDevicePixelRatio) {
        await this.normalizeDevicePixelRatio();
      }
      await initMonitorsState();
      initOptimisticFrame(this);
      if (options.autoSizeByContent) {
        this.setupAutoSizer(options.autoSizeByContent, options.autoSizeFitOnScreen ?? true);
        if (options.strictMeasureRoot) this.autoSize.strictMeasureRoot = true;
      }
      if (options.saveAndRestoreLastRect ?? this.def.preset === WidgetPreset.Desktop) {
        await this.persistPositionAndSize();
      }
      if (options.hideOnFocusLoss ?? this.def.preset === WidgetPreset.Popup) {
        this.hideOnFocusLoss();
      }
      switch (this.def.preset) {
        case WidgetPreset.None:
          break;
        case WidgetPreset.Desktop:
          this.applyDesktopPreset();
          break;
        case WidgetPreset.Overlay:
          this.applyOverlayPreset();
          break;
        case WidgetPreset.Popup:
          this.applyPopupPreset();
          break;
      }
      if (options.useThemes ?? true) await startThemingTool();
      if (options.disableCssAnimations ?? true) {
        await disableAnimationsOnPerformanceMode();
      } else {
        console.trace("Animations won't be disabled because widget configuration");
      }
      console.debug(`boot: ${this.id} Widget.self.init finished`);
      await invoke(SeelenCommand.RecordBootStage, { stage: "widget.init.done" }).catch(() => {});
    } catch (error) {
      this.runtimeState.initialized = false;
      await invoke(SeelenCommand.RecordBootStage, { stage: "widget.init.failed" }).catch(() => {});
      throw error;
    }
  }

  /** Tasks to be executed before the widget be marked as ready */
  public preReadyTasks: Promise<void>[] = [];

  /**
   * Will mark the widget as `ready` and pool pending triggers.
   *
   * If the widget is not lazy this will inmediately show the widget.
   * Lazy widget should be shown on trigger action.
   */
  public async ready(options: ReadyWidgetOptions = {}): Promise<void> {
    if (!this.runtimeState.initialized) {
      throw new Error(`Widget was not initialized before ready`);
    }

    if (this.runtimeState.ready) {
      console.warn(`Widget is already ready`);
      return;
    }
    this.runtimeState.ready = true;
    invoke(SeelenCommand.RecordBootStage, { stage: "widget.ready.start" }).catch(() => {});

    const { show = !this.def.lazy } = options;

    const alreadyVisible = await this.window.isVisible();
    globalThis.document.documentElement.toggleAttribute("data-widget-hidden", !alreadyVisible);
    // pre-compute styles
    globalThis.getComputedStyle(globalThis.document.documentElement).opacity;

    if (this.autoSize.enabled) {
      await this.executeAutoSize();
    }

    for (const task of this.preReadyTasks) {
      await task;
    }

    globalThis.document.documentElement.dataset.widgetReady = "";
    await this.waitTriggerListener();
    // this will mark the widget as ready, and send pending trigger event if exists
    await invoke(SeelenCommand.SetCurrentWidgetStatus, { status: WidgetStatus.Ready });
    invoke(SeelenCommand.RecordBootStage, { stage: "widget.ready.done" }).catch(() => {});
    console.debug(`boot: ${this.id} Widget.self.ready invoked`);

    if (show && !alreadyVisible) {
      await this.show();
    }
  }

  private _attach: { enabled: boolean; suppress?: boolean; unsub?: () => void; rect?: Rect } = {
    enabled: false,
    suppress: false,
  };
  /**
   * If for some reason the widget position is changed (like caused by system on system bars addition)
   * this will reposition the widget to the last declared rectangle.
   *
   * Caution: call this only if you are sure not other parts move/resize the widget or will cause flickering.
   */
  public attachPosition(): void {
    if (this._attach.enabled || this.autoSize.enabled) {
      return;
    }

    this._attach.enabled = true;
    this._attach.unsub = this.onRectChange((actual) => {
      if (this._attach.suppress || !this._attach.rect) return;
      const old = this._attach.rect;
      if (
        old.left !== actual.left ||
        old.top !== actual.top ||
        old.right !== actual.right ||
        old.bottom !== actual.bottom
      ) {
        this.setPosition(old!);
      }
    });
  }

  public clearAttachedRect(): void {
    this._attach.rect = undefined;
  }

  public unattachPosition(): void {
    this._attach.enabled = false;
    this._attach.suppress = false;
    this._attach.unsub?.();
    this._attach.unsub = undefined;
  }

  /**
   * This will adjust the position of the widget based on the current placement and alignX/alignY arguments.
   * This makes the widget fit into the monitor where it was placed, avoiding monitor overflow.
   */
  public async adjustAndSetPosition(
    x: number,
    y: number,
    alignX?: Alignment | null,
    alignY?: Alignment | null,
  ): Promise<void> {
    await OPTIMISTIC_FRAME.runExclusive(async (ref) => {
      const adjusted = adjustPositionByPlacement({
        frame: {
          x,
          y,
          width: ref.width,
          height: ref.height,
        },
        originX: alignX,
        originY: alignY,
        anchor: { x, y },
      });

      const newRect = {
        left: adjusted.x,
        top: adjusted.y,
        right: adjusted.x + adjusted.width,
        bottom: adjusted.y + adjusted.height,
      };
      if (this._attach.enabled) {
        this._attach.rect = { ...newRect };
      }
      this._attach.suppress = true;
      try {
        await Widget.self.__unsafe_setSelfPosition(newRect, ref, "adjustAndSetPosition");
      } finally {
        this._attach.suppress = false;
      }
    });
  }

  public async setPosition(rect: Rect): Promise<void> {
    if (this._attach.enabled) {
      this._attach.rect = { ...rect };
    }
    this._attach.suppress = true;
    try {
      await OPTIMISTIC_FRAME.runExclusive(async (frame) => {
        await this.__unsafe_setSelfPosition(rect, frame, "setPosition");
      });
    } finally {
      this._attach.suppress = false;
    }
  }

  /** Will force foreground the widget */
  public async focus(): Promise<void> {
    if (this.runtimeState.firstFocus) {
      await this.webview.setFocus();
      this.runtimeState.firstFocus = false;
    }
    await invoke(SeelenCommand.RequestFocus, { hwnd: this.windowId }).catch(() => {});
  }

  /**
   * Register a callback that runs when the backend asks this popup to dismiss
   * itself (native popup coordinator: outside-click dismissal or supersession
   * by another popup in the same exclusive session). The handler should call
   * `this.hide()` so the full close lifecycle (generation bump, hide state,
   * animations) runs consistently. Returns an unsubscribe function.
   *
   * Emits received on a non-popup widget (Desktop/Overlay) are ignored.
   */
  public onDismiss(cb: (reason: string) => void): () => void {
    return registerDismiss(cb);
  }

  /**
   * Explicit keyboard-editor focus for input-demanding surfaces (spec §2.4,
   * P0.3): re-requests WebView2 controller focus on EVERY explicit handoff,
   * not only the first focus. This is the reliable "typing lands" path for the
   * N-Pilot composer/flyout and the Apps Launcher search input.
   *
   * Ordering matters for determinism: the native HWND must become the
   * foreground window FIRST, and only then can the WebView2 controller
   * `setFocus()` hand the keyboard to the renderer. Driving the WebView focus
   * before the foreground activation means the OS may still be routing input
   * to the previously-focused HWND when the DOM focus lands, so real
   * keystrokes miss the input.
   *
   * `RequestKeyboardFocus` (not plain `RequestFocus`) is used because
   * Overlay/Desktop widgets are born `WS_EX_NOACTIVATE` (see `webview.rs`
   * `focusable(false)`): a plain focus can *visually* activate them but they
   * can never become the OS keyboard-focus target, so typed keystrokes go
   * elsewhere. The backend command clears the no-activate style (only for
   * allowlisted input overlays such as the Apps Launcher / N-Pilot) before
   * focusing. Deliberately separate from `focus()` so hover previews/popups
   * keep the non-stealing one-shot behavior.
   */
  public async focusEditor(): Promise<void> {
    await invoke(SeelenCommand.RequestKeyboardFocus, { hwnd: this.windowId }).catch(() => {});
    await this.webview.setFocus();
  }
}

/** Monotonic id of the latest popup trigger, used to supersede stale async opens. */
let popupTriggerGeneration = 0;

/** Backend-initiated dismiss callbacks (see `Widget.onDismiss`). Lazy single
 *  Tauri listener feeding a shared callback set — mirrors `2_triggering.ts`. */
let _dismissSubs: Set<(reason: string) => void>;
function registerDismiss(cb: (reason: string) => void): () => void {
  if (!_dismissSubs) {
    _dismissSubs = new Set();
    subscribe(SeelenEvent.WidgetDismissed, ({ payload }) => {
      for (const sub of _dismissSubs) {
        try {
          sub(payload);
        } catch {
          // a misbehaving dismiss handler must not break the rest
        }
      }
    });
  }
  _dismissSubs.add(cb);
  return () => {
    _dismissSubs.delete(cb);
  };
}

function snapshotFrame(frame: {
  initialized: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
}): {
  initialized: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
} {
  return {
    initialized: frame.initialized,
    x: frame.x,
    y: frame.y,
    width: frame.width,
    height: frame.height,
  };
}

type ExtendedGlobalThis = typeof globalThis & {
  __SLU_WIDGET?: IWidget;
  __SLU_WIDGET_INSTANCE?: Widget;
};

export const SeelenSettingsWidgetId: WidgetId = "@seelen/settings" as WidgetId;
export const SeelenPopupWidgetId: WidgetId = "@seelen/dialog" as WidgetId;
export const SeelenWegWidgetId: WidgetId = "@seelen/weg" as WidgetId;
export const SeelenToolbarWidgetId: WidgetId = "@seelen/fancy-toolbar" as WidgetId;
export const SeelenWindowManagerWidgetId: WidgetId = "@seelen/window-manager" as WidgetId;
export const SeelenWallWidgetId: WidgetId = "@seelen/wallpaper-manager" as WidgetId;

function getDecodedWebviewLabel(): [WidgetId, string | undefined] {
  const encondedLabel = getCurrentWebview().label;
  const decodedLabel = new TextDecoder().decode(decodeBase64Url(encondedLabel));
  const [id, query] = decodedLabel.split("?");
  if (!id) {
    throw new Error("Missing widget id on webview label");
  }
  return [id as WidgetId, query];
}

function getDefinitionDefaultValues(definition: WidgetConfigDefinition): Record<string, unknown> {
  const config: Record<string, unknown> = {};

  // Check if it's a group (has "group" property)
  if ("group" in definition) {
    // Recursively process all items in the group
    for (const item of definition.group.items) {
      Object.assign(config, getDefinitionDefaultValues(item));
    }
  } else {
    // It's a setting item, extract key and defaultValue
    const item = definition as WidgetSettingItem;
    if ("key" in item && "defaultValue" in item) {
      config[item.key] = item.defaultValue;
    }
  }

  return config;
}
