// NAI Ambient Light policy — pure, synthetic-testable (NAI Ambient Light spec §3).
//
// One consolidated `ambientAllowed` value derived from explicit inputs; no
// duplicate independent flag paths. Missing/unknown runtime state fails closed
// to static (allow = false). This module has NO Svelte reactivity/imports so it
// can be unit-tested with plain synthetic state.

export type AmbientPerformanceMode = "Disabled" | "Minimal" | "Extreme";

export interface AmbientPolicyState {
  enabled: boolean;
  wallpaperIsStillImage: boolean;
  imageLoaded: boolean;
  performanceMode: AmbientPerformanceMode | string;
  monitorIsCovered: boolean;
  idleFor3Minutes: boolean;
  documentVisible: boolean;
  reducedMotion: boolean;
  hardwareAccelerated: boolean;
  transitioningOut: boolean;
}

export interface AmbientPolicyResult {
  allowed: boolean;
  reason: string | null;
}

/**
 * Pure ambient-allowed policy.
 *
 * Hard stops (cannot be bypassed by any preset, always pause) take precedence:
 *  - `performanceMode === "Extreme"` — covers GameMode, MixedReality and
 *    fullscreen apps (the native detector maps all three to Extreme).
 *  - document hidden.
 * Soft stops:
 *  - `performanceMode !== "Disabled"` — includes Minimal (battery/power save).
 *  - monitor covered, 3-min idle, reduced motion, no GPU, transition-out.
 *
 * `performanceMode` is typed as a string so an unknown future mode fails closed
 * (it will not equal "Disabled", so the soft stop triggers) — a lossy but safe
 * default per the spec: "fail closed when authoritative runtime state is
 * unknown at boot or after reconnection."
 */
export function computeAmbientAllowed(state: AmbientPolicyState): AmbientPolicyResult {
  // Gates that must all be true before any lighting is permitted.
  const base = state.enabled &&
    state.wallpaperIsStillImage &&
    state.imageLoaded &&
    !state.transitioningOut;

  if (!base) return { allowed: false, reason: "not-enabled-or-not-ready" };

  // Hard stops.
  if (state.performanceMode === "Extreme") return { allowed: false, reason: "game-or-fullscreen" };
  if (!state.documentVisible) return { allowed: false, reason: "document-hidden" };

  // Soft stops.
  if (state.performanceMode !== "Disabled") return { allowed: false, reason: "performance-mode" };
  if (state.monitorIsCovered) return { allowed: false, reason: "monitor-covered" };
  if (state.idleFor3Minutes) return { allowed: false, reason: "idle" };
  if (state.reducedMotion) return { allowed: false, reason: "reduce-motion" };
  if (!state.hardwareAccelerated) return { allowed: false, reason: "no-gpu" };

  return { allowed: true, reason: null };
}

export function clampAmbientIntensity(v: number, min = 0.02, max = 0.18): number {
  // NaN has no meaningful magnitude, so it falls back to the safe default.
  // ±Infinity is merely out of range and clamps like any other value — treating
  // it as "no value" silently dimmed a "maximum brightness" request to 0.08.
  if (Number.isNaN(v)) return 0.08;
  return Math.min(max, Math.max(min, v));
}
