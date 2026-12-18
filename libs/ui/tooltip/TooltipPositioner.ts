/**
 * TooltipPositioner — Strategy: resolves a `TooltipDescriptor` into a
 * concrete `TooltipPlacement`.
 *
 * Placement policy (canonical):
 *   - An axis WITHOUT an explicit origin follows the mouse cursor. The
 *     backend substitutes the live cursor position for `AXIS_UNSET`.
 *   - Following axes get a small offset so the tooltip floats next to the
 *     cursor instead of covering it. The offset direction derives from the
 *     alignment (Start → right/below, End → left/above, Center → centered).
 *   - An axis WITH an explicit origin is anchored there (e.g. the dock pins
 *     both axes so its tooltips stay next to the item).
 */
import { Alignment } from "@seelen-ui/lib/types";
import type { TooltipDescriptor, TooltipPlacement } from "./types.ts";

/** Mirrors `i32::MIN` on the backend: marks an axis as unset so it falls back
 * to the current cursor position while the other axis keeps its given value. */
export const AXIS_UNSET = -2147483648;

/** Horizontal cursor gap for following tooltips (physical px). */
const FOLLOW_OFFSET_X = 14;
/** Vertical cursor gap for following tooltips (physical px). */
const FOLLOW_OFFSET_Y = 14;

export class TooltipPositioner {
  place(descriptor: TooltipDescriptor): TooltipPlacement {
    const followX = descriptor.originX === null;
    const followY = descriptor.originY === null;

    return {
      position: {
        x: followX ? AXIS_UNSET : descriptor.originX as number,
        y: followY ? AXIS_UNSET : descriptor.originY as number,
      },
      alignX: descriptor.alignX,
      alignY: descriptor.alignY,
      followX,
      followY,
      offsetX: followX ? this.axisOffset(descriptor.alignX, FOLLOW_OFFSET_X) : 0,
      offsetY: followY ? this.axisOffset(descriptor.alignY, FOLLOW_OFFSET_Y) : 0,
    };
  }

  /** Positive when the tooltip grows away from the cursor along the axis. */
  private axisOffset(align: Alignment, size: number): number {
    if (align === Alignment.Start) {
      return size;
    }
    if (align === Alignment.End) {
      return -size;
    }
    return 0;
  }
}
