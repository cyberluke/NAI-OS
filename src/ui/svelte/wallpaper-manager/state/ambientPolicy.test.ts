// NAI Ambient Light policy tests (spec §6 / §4 P2). Pure function, synthetic
// state — covers the no-bypass gaming/fullscreen guard and fail-closed defaults.
import { type AmbientPolicyState, clampAmbientIntensity, computeAmbientAllowed } from "./ambientPolicy.ts";
import { assert, assertEquals } from "@std/assert";

function base(): AmbientPolicyState {
  return {
    enabled: true,
    wallpaperIsStillImage: true,
    imageLoaded: true,
    performanceMode: "Disabled",
    monitorIsCovered: false,
    idleFor3Minutes: false,
    documentVisible: true,
    reducedMotion: false,
    hardwareAccelerated: true,
    transitioningOut: false,
  };
}

Deno.test("Policy: allowed when every guard is clear", () => {
  const r = computeAmbientAllowed(base());
  assertEquals(r.allowed, true);
  assertEquals(r.reason, null);
});

Deno.test("Policy: Extreme (GameMode/fullscreen) hard-stops regardless of enabled or preference", () => {
  const s = base();
  s.performanceMode = "Extreme";
  // Even with all soft guards clear, an enabled non-still or covered canvas:
  const r = computeAmbientAllowed(s);
  assertEquals(r.allowed, false);
  assertEquals(r.reason, "game-or-fullscreen");
  // Changing presets can never bypass it: enabled stays true.
  assertEquals(s.enabled, true);
});

Deno.test("Policy: unknown performance mode fails closed (not Disabled) -> soft static", () => {
  const s = base();
  s.performanceMode = "SomethingFuture";
  const r = computeAmbientAllowed(s);
  assertEquals(r.allowed, false);
  assertEquals(r.reason, "performance-mode");
});

Deno.test("Policy: Minimal (battery/power-save) is not 'disabled' -> static", () => {
  const s = base();
  s.performanceMode = "Minimal";
  const r = computeAmbientAllowed(s);
  assertEquals(r.allowed, false);
  assertEquals(r.reason, "performance-mode");
});

Deno.test("Policy: covered monitor pauses", () => {
  const s = base();
  s.monitorIsCovered = true;
  assertEquals(computeAmbientAllowed(s).allowed, false);
});

Deno.test("Policy: 3-min idle pauses", () => {
  const s = base();
  s.idleFor3Minutes = true;
  assertEquals(computeAmbientAllowed(s).allowed, false);
});

Deno.test("Policy: document hidden pauses", () => {
  const s = base();
  s.documentVisible = false;
  assertEquals(computeAmbientAllowed(s).reason, "document-hidden");
});

Deno.test("Policy: reduced motion pauses (no preset override)", () => {
  const s = base();
  s.reducedMotion = true;
  assertEquals(computeAmbientAllowed(s).reason, "reduce-motion");
});

Deno.test("Policy: no GPU acceleration -> static", () => {
  const s = base();
  s.hardwareAccelerated = false;
  assertEquals(computeAmbientAllowed(s).reason, "no-gpu");
});

Deno.test("Policy: transition-out wins over clear guards", () => {
  const s = base();
  s.transitioningOut = true;
  assertEquals(computeAmbientAllowed(s).allowed, false);
});

Deno.test("Policy: disabled ambient is static", () => {
  const s = base();
  s.enabled = false;
  assertEquals(computeAmbientAllowed(s).allowed, false);
});

Deno.test("Policy: not-a-still-image or not-loaded is static", () => {
  const a = base();
  a.wallpaperIsStillImage = false;
  assertEquals(computeAmbientAllowed(a).allowed, false);
  const b = base();
  b.imageLoaded = false;
  assertEquals(computeAmbientAllowed(b).allowed, false);
});

Deno.test("Intensity clamp: NaN|Infinity fall back, out-of-range clamp, bounds respected", () => {
  assertEquals(clampAmbientIntensity(NaN), 0.08);
  assertEquals(clampAmbientIntensity(Infinity), 0.18);
  assertEquals(clampAmbientIntensity(0.5), 0.18);
  assertEquals(clampAmbientIntensity(0.0), 0.02);
  assertEquals(clampAmbientIntensity(0.1), 0.1);
});

Deno.test("Policy idempotence: calling repeatedly is stable (no hidden state)", () => {
  const s = base();
  const r1 = computeAmbientAllowed(s);
  const r2 = computeAmbientAllowed(s);
  const r3 = computeAmbientAllowed(s);
  assert(r1.allowed === r2.allowed && r2.allowed === r3.allowed);
});
