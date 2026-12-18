/**
 * Canonical tooltip architecture — public API.
 *
 * Usage in any webview:
 *
 *   import { tooltipController } from "libs/ui/tooltip/index.ts";
 *   tooltipController.attach();
 *
 * Elements declare tooltips with `data-tooltip` attributes (see
 * `TooltipSource` for the full contract). The controller then shows ONE
 * presenter instance (`@seelen/tooltip`) that follows the cursor and plays
 * the bubble/sparkle choreography.
 */
export { TooltipController } from "./TooltipController.ts";
export { ARM_DELAY_MS, TooltipLifecycle, type TooltipPhase } from "./TooltipLifecycle.ts";
export { AXIS_UNSET, TooltipPositioner } from "./TooltipPositioner.ts";
export { TooltipSource } from "./TooltipSource.ts";
export { TOOLTIP_WIDGET_ID, TooltipTransport } from "./TooltipTransport.ts";
export type { TooltipDescriptor, TooltipPlacement, TooltipShowRequest } from "./types.ts";

import { TooltipController } from "./TooltipController.ts";

/** The single controller per webview. */
export const tooltipController = TooltipController.instance;
