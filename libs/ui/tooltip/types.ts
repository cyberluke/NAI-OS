/**
 * Canonical tooltip domain types (SOLID: shared contracts for the tooltip
 * subsystem). Every layer of the tooltip architecture speaks these types, so
 * the trigger side, the positioner and the presenter never couple to each
 * other's internals.
 */
import type { Alignment } from "@seelen-ui/lib/types";

/**
 * What a tooltip source element declares via `data-tooltip*` attributes.
 * `originX`/`originY` are explicit anchors in physical screen px; a `null`
 * axis means "follow the mouse cursor on that axis".
 */
export interface TooltipDescriptor {
  /** Tooltip text (never empty when present). */
  text: string;
  /** Horizontal alignment of the tooltip relative to its anchor point. */
  alignX: Alignment;
  /** Vertical alignment of the tooltip relative to its anchor point. */
  alignY: Alignment;
  /** Explicit anchor on the X axis, or `null` to follow the cursor. */
  originX: number | null;
  /** Explicit anchor on the Y axis, or `null` to follow the cursor. */
  originY: number | null;
}

/**
 * Resolved placement for one tooltip trigger. `position` uses `AXIS_UNSET`
 * on following axes so the backend substitutes the live cursor position.
 */
export interface TooltipPlacement {
  /** Anchor point in physical screen px (`AXIS_UNSET` on following axes). */
  position: { x: number; y: number };
  alignX: Alignment;
  alignY: Alignment;
  /** Whether the X axis follows the cursor. */
  followX: boolean;
  /** Whether the Y axis follows the cursor. */
  followY: boolean;
  /** Cursor offset applied on the X axis when following (physical px). */
  offsetX: number;
  /** Cursor offset applied on the Y axis when following (physical px). */
  offsetY: number;
}

/** Complete request sent over the wire to the tooltip presenter. */
export interface TooltipShowRequest extends TooltipPlacement {
  text: string;
  /** Identifies one hover session; same-session requests only reposition. */
  session: string;
}
