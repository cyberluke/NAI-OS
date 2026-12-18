/// <reference lib="deno.ns" />
import { assertEquals } from "@std/assert";
import {
  PREVIEW_SCROLLBAR_CSS_PX,
  fitCardWidthToColumns,
  previewCardChrome,
  previewCssBounds,
  resolvePreviewFrame,
} from "./previewGeometry.ts";

Deno.test("4K at 200% retains configured CSS bounds instead of double scaling", () => {
  assertEquals(
    previewCssBounds(800, 560, {
      rect: { left: 0, top: 0, right: 3840, bottom: 2160 },
      scaleFactor: 2,
    }),
    { width: 800, height: 560 },
  );
});

Deno.test("secondary negative-origin monitor caps dimensions in CSS pixels", () => {
  assertEquals(
    previewCssBounds(800, 900, {
      rect: { left: -1280, top: -120, right: 0, bottom: 600 },
      scaleFactor: 1.5,
    }),
    { width: 800, height: 480 },
  );
});

Deno.test("card chrome accounts for titles, manual controls and missing-thumbnail rows", () => {
  // constants now match the Y2K specs: .weg-item-preview padding 6px,
  // internal gap 6px, topbar 20px (36px two-line)
  assertEquals(previewCardChrome(false, false), 12);
  assertEquals(previewCardChrome(true, false), 38);
  assertEquals(previewCardChrome(true, true), 54);
  // manual order controls render the 20px topbar even when titles are hidden
  assertEquals(previewCardChrome(false, false, true), 38);
});

// ---------------------------------------------------------------------------
// Width fit contract (grouped dock icon, 3rd column cut)
//
// Regression: the default maxWidth 960 with 3 × 320px cards + 2 × 6px gaps +
// 12px padding needs 984px. The frame was capped at 960 and the grid kept
// 320px cards, clipping the last 24px of the third column instead of resizing.
// ---------------------------------------------------------------------------

Deno.test("cards shrink to fit the configured columns inside maxWidth", () => {
  // default popup: maxWidth 960 - 2 × 6px padding = 948 inner, 3 columns
  assertEquals(fitCardWidthToColumns(948, 3, 6, 320), 312);
  // a wider popup keeps the configured card width
  assertEquals(fitCardWidthToColumns(1200, 3, 6, 320), 320);
  // absurdly narrow popups never shrink below the legibility floor
  assertEquals(fitCardWidthToColumns(100, 3, 6, 320), 64);
});

// ---------------------------------------------------------------------------
// Scrollbar gutter contract (grouped dock icon)
//
// Regression: a grid sized exactly to the frame's inner width plus a vertical
// scrollbar overflowed horizontally by the scrollbar width, and CSS turns the
// unset axis from `visible` into `auto`. The preview therefore showed a
// horizontal scrollbar even though the cards fit. The frame must reserve the
// bar's gutter on the cross axis.
// ---------------------------------------------------------------------------

Deno.test("vertically scrolling preview reserves the gutter instead of overflowing horizontally", () => {
  // 3 columns of 320px cards, 8px gaps, 10px frame padding.
  const requiredW = 3 * 320 + 2 * 8 + 2 * 10;
  const requiredH = 4 * 200 + 3 * 8 + 2 * 10;
  const frame = resolvePreviewFrame(requiredW, requiredH, 1200, 560);
  assertEquals(frame.scrollable, "y");
  assertEquals(frame.popupWidth, requiredW + PREVIEW_SCROLLBAR_CSS_PX);
  assertEquals(frame.popupHeight, 560);
});

Deno.test("horizontally scrolling preview reserves the gutter vertically", () => {
  const frame = resolvePreviewFrame(2000, 300, 900, 560);
  assertEquals(frame.scrollable, "x");
  assertEquals(frame.popupWidth, 900);
  assertEquals(frame.popupHeight, 300 + PREVIEW_SCROLLBAR_CSS_PX);
});

Deno.test("content that fits scrolls on neither axis and gets no gutter", () => {
  assertEquals(resolvePreviewFrame(600, 400, 900, 560), {
    scrollable: "none",
    popupWidth: 600,
    popupHeight: 400,
  });
});

Deno.test("only content that genuinely overflows BOTH bounds scrolls on both axes", () => {
  const frame = resolvePreviewFrame(2000, 1200, 900, 560);
  assertEquals(frame.scrollable, "xy");
  assertEquals(frame.popupWidth, 900);
  assertEquals(frame.popupHeight, 560);
});

Deno.test("a forced axis (maxRows cap) still reserves the cross-axis gutter", () => {
  // Taller than the frame: a maxRows-capped grid whose content is clipped.
  const frame = resolvePreviewFrame(640, 700, 900, 560, { y: true });
  assertEquals(frame.popupWidth, 640 + PREVIEW_SCROLLBAR_CSS_PX);
  assertEquals(frame.popupHeight, 560);
});