/**
 * TooltipSource — Strategy: reads tooltip declarations from DOM elements.
 *
 * The canonical contract for any element in ANY webview:
 *   - `data-tooltip` (or legacy `title`)           → text
 *   - `data-tooltip-align-x` / `data-tooltip-align-y` → alignment
 *   - `data-tooltip-origin-x` / `data-tooltip-origin-y` → explicit anchor
 *     (physical screen px); an axis WITHOUT an origin follows the cursor.
 *
 * `title` is migrated into `data-tooltip` so every code path relies on one
 * attribute (CSS, observers, source readers).
 */
import { Alignment } from "@seelen-ui/lib/types";
import type { TooltipDescriptor } from "./types.ts";

const ALIGNMENTS = new Set<Alignment>([Alignment.Start, Alignment.Center, Alignment.End]);

function toAlignment(value: string | undefined, fallback: Alignment): Alignment {
  if (value && ALIGNMENTS.has(value as Alignment)) {
    return value as Alignment;
  }
  return fallback;
}

export class TooltipSource {
  /**
   * Read the tooltip declared by `el`, or `null` when the element declares no
   * tooltip. Also normalizes a legacy `title` into `data-tooltip`.
   *
   * Range sliders with `data-skin` show their LIVE value as the tooltip text
   * (re-read on every pointer move, so dragging keeps the number fresh).
   */
  read(el: HTMLElement): TooltipDescriptor | null {
    this.migrateTitleToDataset(el);
    const text = this.readText(el);
    if (!text) {
      return null;
    }
    return {
      text,
      alignX: toAlignment(el.dataset.tooltipAlignX, Alignment.Start),
      alignY: toAlignment(el.dataset.tooltipAlignY, Alignment.End),
      originX: this.readAxis(el.dataset.tooltipOriginX),
      originY: this.readAxis(el.dataset.tooltipOriginY),
    };
  }

  private readText(el: HTMLElement): string | null {
    const isRange = el instanceof HTMLInputElement && el.type === "range" && !!el.dataset.skin;
    const text = isRange ? el.value : el.dataset.tooltip || el.title;
    return text || null;
  }

  /** `title` is moved into `data-tooltip` so every code path can rely on a single attribute. */
  private migrateTitleToDataset(el: HTMLElement): void {
    if (el.title) {
      const text = el.title;
      el.removeAttribute("title");
      el.dataset.tooltip = text;
    }
  }

  private readAxis(value: string | undefined): number | null {
    if (value === undefined || value === "") {
      return null;
    }
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
}
