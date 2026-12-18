/**
 * TooltipLifecycle — State machine (State pattern) for one hover session.
 *
 *   Idle → Arming → Shown → Idle
 *
 * - `Arming`: the pointer entered a tooltip source; the tooltip is shown only
 *   after `ARM_DELAY_MS` so quick cursor sweeps don't spam tooltips.
 * - `Shown`: the tooltip is visible and follows the cursor (`move()`).
 * - `Idle`: pointer left (or the session was superseded/aborted).
 *
 * Each `enter()` starts a NEW session (uuid). The presenter uses the session
 * to distinguish "fresh tooltip" (play the bubble-in animation) from
 * "same tooltip, new position" (just reposition while following the cursor).
 */
import type { TooltipDescriptor } from "./types.ts";

export const ARM_DELAY_MS = 400;

export type TooltipPhase = "idle" | "arming" | "shown";

export interface TooltipLifecycleHooks {
  /** Fired when the tooltip should appear (or move, same session). */
  onShow(descriptor: TooltipDescriptor, session: string): void;
  /** Fired when the visible tooltip should disappear. */
  onHide(session: string): void;
}

export class TooltipLifecycle {
  private _phase: TooltipPhase = "idle";
  private _session: string | null = null;
  private _element: HTMLElement | null = null;
  private _descriptor: TooltipDescriptor | null = null;
  private _armTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly hooks: TooltipLifecycleHooks,
    private readonly read: (el: HTMLElement) => TooltipDescriptor | null,
  ) {}

  get phase(): TooltipPhase {
    return this._phase;
  }

  /** The element that owns the current session (if any). */
  get element(): HTMLElement | null {
    return this._element;
  }

  /** Pointer entered a tooltip source element. */
  enter(el: HTMLElement, descriptor: TooltipDescriptor): void {
    if (this._element === el) {
      return;
    }
    // A missed pointerleave (e.g. element removed from the DOM) must not
    // leave the previous tooltip stranded.
    if (this._phase === "shown" && this._session) {
      this.hooks.onHide(this._session);
    }
    this.cancelArm();

    this._element = el;
    this._descriptor = descriptor;
    this._session = crypto.randomUUID();
    this._phase = "arming";

    this._armTimer = setTimeout(() => {
      this._armTimer = null;
      if (this._phase !== "arming") {
        return;
      }
      this._phase = "shown";
      this.hooks.onShow(descriptor, this._session as string);
    }, ARM_DELAY_MS);
  }

  /** Pointer moved while the tooltip is shown (reposition + live text refresh). */
  move(): void {
    if (this._phase !== "shown" || !this._element || !this._session) {
      return;
    }
    // Re-read the descriptor so live tooltips (e.g. slider values) stay fresh
    // while the pointer keeps moving.
    const fresh = this.read(this._element);
    if (!fresh) {
      return;
    }
    this._descriptor = fresh;
    this.hooks.onShow(fresh, this._session);
  }

  /** Pointer left the element (or a stale element reported a leave). */
  leave(el: HTMLElement): void {
    if (this._element !== el) {
      return;
    }
    this.cancelArm();
    if (this._phase === "shown" && this._session) {
      this.hooks.onHide(this._session);
    }
    this.reset();
  }

  /** Abort everything (webview teardown safety). */
  dispose(): void {
    this.cancelArm();
    if (this._phase === "shown" && this._session) {
      this.hooks.onHide(this._session);
    }
    this.reset();
  }

  private cancelArm(): void {
    if (this._armTimer !== null) {
      clearTimeout(this._armTimer);
      this._armTimer = null;
    }
  }

  private reset(): void {
    this._phase = "idle";
    this._session = null;
    this._element = null;
    this._descriptor = null;
  }
}
