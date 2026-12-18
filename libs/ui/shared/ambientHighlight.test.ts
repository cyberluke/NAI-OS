/// <reference lib="deno.ns" />

import { assert, assertEquals } from "@std/assert";
import { computeHighlightStrength, extractHighlightMapData } from "./ambientHighlight.ts";

Deno.test("ambientHighlight: broad warm gold ribbons extract while dark areas and thin warm/cool logos stay protected", () => {
  const w = 48;
  const h = 48;
  const src = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    const o = i * 4;
    // Deep midnight navy background
    src[o] = 10;
    src[o + 1] = 15;
    src[o + 2] = 28;
    src[o + 3] = 255;
  }
  // Broad warm gold ribbon highlights on right side (cols 32..46, rows 6..42)
  for (let y = 6; y <= 42; y++) {
    for (let x = 32; x <= 46; x++) {
      const o = (y * w + x) * 4;
      src[o] = 248;
      src[o + 1] = 204;
      src[o + 2] = 126;
      src[o + 3] = 255;
    }
  }
  // Thin 2px warm-ivory letter stroke at bottom center (must NOT bleed gold!)
  for (let x = 14; x <= 22; x++) {
    for (let y = 38; y <= 39; y++) {
      const o = (y * w + x) * 4;
      src[o] = 250;
      src[o + 1] = 232;
      src[o + 2] = 200;
      src[o + 3] = 255;
    }
  }

  const warm = extractHighlightMapData(src, w, h, true);
  // Top-left dark corner (0,0) stays completely untouched (alpha === 0)
  assertEquals(warm[3], 0);

  // Thin letter stroke (18,38) must NOT bleed champagne gold!
  const logoCenter = (38 * w + 18) * 4;
  assertEquals(warm[logoCenter + 3], 0);

  // Right-side broad warm gold ribbon (39,24) extracts smoothly with warm champagne tint
  const hi = (24 * w + 39) * 4;
  assert(warm[hi + 3]! > 80, `expected warm ribbon highlight alpha > 80, got ${warm[hi + 3]}`);
  assert(warm[hi]! >= warm[hi + 1]! && warm[hi + 1]! > warm[hi + 2]!, "expected warm champagne R >= G > B");

  // Subtle preset shifts cooler than warm Golden Silk
  const cool = extractHighlightMapData(src, w, h, false);
  assert(
    cool[hi + 2]! > warm[hi + 2]! && cool[hi]! <= warm[hi]!,
    `expected cool silver (${cool[hi]},${cool[hi + 2]}) cooler than warm (${warm[hi]},${warm[hi + 2]})`,
  );
});

Deno.test("ambientHighlight: computeHighlightStrength maps [0.02..0.18] monotonically to [0.35..1.0]", () => {
  assertEquals(Number(computeHighlightStrength(0.02).toFixed(2)), 0.35);
  assertEquals(Number(computeHighlightStrength(0.18).toFixed(2)), 1.0);
  assert(computeHighlightStrength(0.08) > 0.5 && computeHighlightStrength(0.08) < 0.7);
});
