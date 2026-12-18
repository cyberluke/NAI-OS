// ===== Dock activation feedback (PD-Frontend, 2026-10-30) =====
// Solves the "clicked a sleeping app and it looks dead" flow:
//
//  1. NO FEEDBACK: when Windows put an app (or its tabs) to sleep, bringing
//     it to focus/maximize can take seconds — the dock click looks broken.
//     The dock now shows an "activating" spinner from the click until the
//     target window is REALLY foreground (GlobalFocusChanged) or a safety
//     timeout elapses (requestActivation / activationState.activatingHwnd).
//
//  2. DOUBLE-CLICK MINIMIZE: the 2nd click lands while the app is already
//     foreground but still frozen, so the toggle minimizes it — "3 clicks to
//     show". Within a grace window after an activation request, a click on
//     the same window re-activates instead of minimizing
//     (wasRecentlyActivated).

import { focused } from "./getters.svelte.ts";

/// Window after an activation request during which a click must re-activate
/// (never toggle-minimize): the app can be foreground but still frozen.
const GRACE_MS = 2500;
/// How long the "activating" visual may stay up before it silently clears
/// (the app is taking unusually long or the activation failed).
const TIMEOUT_MS = 10000;

interface Pending {
  at: number;
  timer: ReturnType<typeof setTimeout>;
}

const pending = new Map<number, Pending>();
let _activatingHwnd = $state<number | null>(null);

function clearPending(hwnd: number): void {
  const p = pending.get(hwnd);
  if (!p) return;
  clearTimeout(p.timer);
  pending.delete(hwnd);
  if (_activatingHwnd === hwnd) _activatingHwnd = null;
}

/** Record an activation request for `hwnd` and show the visual clue. */
export function requestActivation(hwnd: number): void {
  clearPending(hwnd);
  _activatingHwnd = hwnd;
  const timer = setTimeout(() => clearPending(hwnd), TIMEOUT_MS);
  pending.set(hwnd, { at: Date.now(), timer });
}

function resolveFor(hwnd: number): void {
  if (pending.has(hwnd)) clearPending(hwnd);
}

// Resolve the clue the moment the target window really takes foreground.
$effect.root(() => {
  $effect(() => {
    const hwnd = focused.value?.hwnd;
    if (hwnd != null) resolveFor(hwnd);
  });
});

class ActivationState {
  /** The window whose activation is currently in flight (visual clue). */
  get activatingHwnd(): number | null {
    return _activatingHwnd;
  }

  /**
   * True when `hwnd` was activated within the grace window: a click on it
   * must re-activate, never toggle-minimize.
   */
  wasRecentlyActivated(hwnd: number): boolean {
    const p = pending.get(hwnd);
    return p !== undefined && Date.now() - p.at < GRACE_MS;
  }
}

export const activationState = new ActivationState();
