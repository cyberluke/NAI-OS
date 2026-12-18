/// <reference lib="deno.ns" />
import { assertEquals } from "@std/assert";
import { computeTickerPhase, TICKER_END_HOLD_MS, TICKER_INITIAL_HOLD_MS, tickerVelocity } from "./ticker-phase.ts";

const base = {
  contentWidth: 200,
  viewportWidth: 100,
  velocityPxPerSecond: 100,
  gapPx: 20,
};

Deno.test("static when the content already fits", () => {
  const phase = computeTickerPhase({
    ...base,
    contentWidth: 80,
    elapsedMs: 5_000,
  });
  assertEquals(phase.phase, "static");
  assertEquals(phase.offsetPx, 0);
});

Deno.test("holds, travels and holds at the end on one shared clock", () => {
  const hold = computeTickerPhase({ ...base, elapsedMs: TICKER_INITIAL_HOLD_MS - 1 });
  assertEquals(hold.phase, "hold");
  assertEquals(hold.offsetPx, 0);

  const travelStart = computeTickerPhase({ ...base, elapsedMs: TICKER_INITIAL_HOLD_MS });
  assertEquals(travelStart.phase, "travel");
  assertEquals(travelStart.offsetPx, 0);

  // 200 - 100 = 100 px overflow at 100 px/s = 1.0 s.
  const mid = computeTickerPhase({
    ...base,
    elapsedMs: TICKER_INITIAL_HOLD_MS + 500,
  });
  assertEquals(mid.phase, "travel");
  assertEquals(Math.round(mid.offsetPx), -50);

  const end = computeTickerPhase({
    ...base,
    elapsedMs: TICKER_INITIAL_HOLD_MS + 1_000 + 10,
  });
  assertEquals(end.phase, "end");
  assertEquals(end.offsetPx, -100);

  const wrapped = computeTickerPhase({
    ...base,
    elapsedMs: TICKER_INITIAL_HOLD_MS + 1_000 + TICKER_END_HOLD_MS + 1,
  });
  assertEquals(wrapped.phase, "hold");
  assertEquals(wrapped.offsetPx, 0);
});

Deno.test("the shared cycle is monotonic and bounded", () => {
  const cycle = computeTickerPhase({ ...base, elapsedMs: 0 }).cycleMs;
  assertEquals(cycle, TICKER_INITIAL_HOLD_MS + 1_000 + TICKER_END_HOLD_MS);
  for (let elapsed = 0; elapsed < cycle * 3; elapsed += 37) {
    const phase = computeTickerPhase({ ...base, elapsedMs: elapsed });
    assertEquals(phase.offsetPx <= 0, true);
    assertEquals(phase.offsetPx >= -phase.travelPx, true);
  }
});

Deno.test("speed changes velocity, never the phase contract", () => {
  assertEquals(tickerVelocity("slow") < tickerVelocity("normal"), true);
  assertEquals(tickerVelocity("fast") > tickerVelocity("normal"), true);
  const slow = computeTickerPhase({
    ...base,
    velocityPxPerSecond: tickerVelocity("slow"),
    elapsedMs: TICKER_INITIAL_HOLD_MS,
  });
  const fast = computeTickerPhase({
    ...base,
    velocityPxPerSecond: tickerVelocity("fast"),
    elapsedMs: TICKER_INITIAL_HOLD_MS,
  });
  assertEquals(slow.cycleMs > fast.cycleMs, true);
});

Deno.test("zero velocity is static, not a divide-by-zero loop", () => {
  const phase = computeTickerPhase({
    ...base,
    velocityPxPerSecond: 0,
    elapsedMs: 10_000,
  });
  assertEquals(phase.phase, "static");
  assertEquals(phase.cycleMs, 0);
});
