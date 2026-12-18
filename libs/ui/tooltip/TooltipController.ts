/**
 * TooltipController — Facade + Singleton (Observer pattern): the canonical,
 * system-wide tooltip trigger. ONE instance per webview; it observes the
 * document and drives the single `@seelen/tooltip` presenter through the
 * transport.
 *
 * Every webview (dock, toolbar, settings, popups, ...) loads the shared
 * entry-point which calls `tooltipController.attach()` — so tooltips behave
 * identically everywhere: same visuals, same cursor-follow behavior, same
 * animations, one presenter instance.
 *
 * Responsibilities are delegated per SOLID:
 *   - TooltipSource     → reads `data-tooltip*` declarations (Strategy)
 *   - TooltipPositioner → resolves placement (Strategy)
 *   - TooltipLifecycle  → hover state machine (State)
 *   - TooltipTransport  → presenter IPC (Adapter)
 */
import { TooltipLifecycle } from "./TooltipLifecycle.ts";
import { TooltipPositioner } from "./TooltipPositioner.ts";
import { TooltipSource } from "./TooltipSource.ts";
import { TooltipTransport } from "./TooltipTransport.ts";
import type { TooltipDescriptor } from "./types.ts";

/** Pointer-move throttle while following the cursor (ms). */
const MOVE_THROTTLE_MS = 50;

export class TooltipController {
  private static _instance: TooltipController | null = null;

  /** The single controller per webview (mouse cursor is one). */
  static get instance(): TooltipController {
    return (TooltipController._instance ??= new TooltipController());
  }

  private readonly source = new TooltipSource();
  private readonly positioner = new TooltipPositioner();
  private readonly transport = new TooltipTransport();
  private readonly lifecycle = new TooltipLifecycle(
    {
      onShow: (descriptor, session) => this.sendShow(descriptor, session),
      onHide: (session) => this.transport.hide(session),
    },
    (el) => this.source.read(el),
  );

  private _attached = false;
  private _lastMoveAt = 0;

  private constructor() {}

  /** Install the global document observers. Idempotent; call once per webview. */
  attach(): void {
    if (this._attached) {
      return;
    }
    this._attached = true;
    document.addEventListener("pointerenter", this.onPointerEnter, true);
    document.addEventListener("pointermove", this.onPointerMove, true);
    document.addEventListener("pointerleave", this.onPointerLeave, true);
  }

  /** Release observers and abort any active session (webview teardown). */
  detach(): void {
    if (!this._attached) {
      return;
    }
    this._attached = false;
    this.lifecycle.dispose();
    document.removeEventListener("pointerenter", this.onPointerEnter, true);
    document.removeEventListener("pointermove", this.onPointerMove, true);
    document.removeEventListener("pointerleave", this.onPointerLeave, true);
  }

  private sendShow(descriptor: TooltipDescriptor, session: string): void {
    const placement = this.positioner.place(descriptor);
    this.transport.show({ ...placement, text: descriptor.text, session });
  }

  private readonly onPointerEnter = (e: PointerEvent): void => {
    const target = e.target;
    if (!(target instanceof HTMLElement)) {
      return;
    }
    const descriptor = this.source.read(target);
    if (!descriptor) {
      return;
    }
    this.lifecycle.enter(target, descriptor);
  };

  private readonly onPointerMove = (): void => {
    const now = performance.now();
    if (now - this._lastMoveAt < MOVE_THROTTLE_MS) {
      return;
    }
    this._lastMoveAt = now;
    this.lifecycle.move();
  };

  private readonly onPointerLeave = (e: PointerEvent): void => {
    const target = e.target;
    if (!(target instanceof HTMLElement)) {
      return;
    }
    this.lifecycle.leave(target);
  };
}
