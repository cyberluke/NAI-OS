/** Layout stays in CSS pixels; only the native popup boundary applies DPR. */
export function previewCssBounds(
  maxWidth: number,
  maxHeight: number,
  monitor: { rect: { left: number; top: number; right: number; bottom: number }; scaleFactor: number },
): { width: number; height: number } {
  const scale = monitor.scaleFactor > 0 ? monitor.scaleFactor : 1;
  return {
    width: Math.max(1, Math.min(Math.round(maxWidth), Math.floor((monitor.rect.right - monitor.rect.left) / scale))),
    height: Math.max(1, Math.min(Math.round(maxHeight), Math.floor((monitor.rect.bottom - monitor.rect.top) / scale))),
  };
}

export function previewCardChrome(showTitles: boolean, twoLines: boolean, orderingControls = false): number {
  // 6px card padding on both sides, topbar, and 6px gap (weg-preview.scss).
  return 12 + (showTitles || orderingControls ? (showTitles && twoLines ? 36 : 20) + 6 : 0);
}

/**
 * Largest card width that still fits `columns` cards inside the popup's inner
 * width. A configured `maxWidth` that cannot hold full-size cards must shrink
 * the cards; capping the frame while keeping the grid at the configured card
 * width clips the last column (the "3rd card is cut" bug with the default
 * 960 px / 3 × 320 px / 6 px gap combination).
 */
export function fitCardWidthToColumns(
  innerWidth: number,
  columns: number,
  gap: number,
  cardWidth: number,
  minCardWidth = 64,
): number {
  if (columns <= 0) return cardWidth;
  const available = innerWidth - Math.max(0, columns - 1) * gap;
  const fitted = Math.floor(available / columns);
  if (fitted >= cardWidth) return cardWidth;
  return Math.max(minCardWidth, fitted);
}

/**
 * Thickness of the preview grid scrollbar in CSS px.
 *
 * THE CONTRACT: the frame reserves exactly this gutter on the CROSS axis when an
 * axis scrolls, so the scrollbar itself can never shrink the content box enough
 * to overflow the other axis. Keep in sync with the theme's global
 * `::-webkit-scrollbar` width (8px) and with `.weg-item-preview-list` in
 * `themes/default/styles/weg-preview.scss`.
 */
export const PREVIEW_SCROLLBAR_CSS_PX = 8;

export type PreviewScrollAxis = "none" | "x" | "y" | "xy";

export interface PreviewFrame {
  /** Which axes must scroll. */
  scrollable: PreviewScrollAxis;
  /** Frame width in CSS px (content + any reserved cross-axis gutter). */
  popupWidth: number;
  /** Frame height in CSS px (content + any reserved cross-axis gutter). */
  popupHeight: number;
}

/**
 * Resolve the scroll axes and the frame size for a content box.
 *
 * A grid sized exactly to the frame's inner width plus a vertical scrollbar
 * overflows horizontally by the scrollbar width — and CSS computes
 * `overflow-x: auto` as soon as only `overflow-y` is set. That produced a
 * horizontal scrollbar on a grouped dock icon purely because the grid scrolled
 * vertically. Reserving the gutter keeps cards at their exact model size and
 * makes the frame large enough for the bar.
 *
 * `forced` carries constraints the content box cannot express (a `maxRows` cap
 * or `singleRow` mode already decided the axis).
 *
 * The loop is a two-pass fixed point: adding a gutter can be the difference
 * between fitting and not fitting at the configured bound.
 */
export function resolvePreviewFrame(
  requiredW: number,
  requiredH: number,
  maxW: number,
  maxH: number,
  forced: { x?: boolean; y?: boolean } = {},
  gutter = PREVIEW_SCROLLBAR_CSS_PX,
): PreviewFrame {
  let needsX = requiredW > maxW || Boolean(forced.x);
  let needsY = requiredH > maxH || Boolean(forced.y);
  let popupWidth = 0;
  let popupHeight = 0;
  for (let pass = 0; pass < 2; pass += 1) {
    const gutterX = needsY ? gutter : 0;
    const gutterY = needsX ? gutter : 0;
    popupWidth = Math.min(maxW, requiredW + gutterX);
    popupHeight = Math.min(maxH, requiredH + gutterY);
    const clippedX = requiredW + gutterX > popupWidth;
    const clippedY = requiredH + gutterY > popupHeight;
    const nextX = needsX || clippedX;
    const nextY = needsY || clippedY;
    if (nextX === needsX && nextY === needsY) break;
    needsX = nextX;
    needsY = nextY;
  }
  return {
    scrollable: needsX && needsY ? "xy" : needsX ? "x" : needsY ? "y" : "none",
    popupWidth,
    popupHeight,
  };
}
