/**
 * TooltipTransport — Adapter (Command pattern): the only layer that knows how
 * to reach the single `@seelen/tooltip` presenter through the backend
 * `trigger_widget` IPC. The controller never talks IPC directly.
 *
 * The presenter is a SINGLE widget instance (`instances: Single` in its
 * metadata) — one tooltip for the whole desktop, one mouse cursor.
 */
import { invoke, SeelenCommand } from "@seelen-ui/lib";
import type { WidgetId, WidgetTriggerPayload } from "@seelen-ui/lib/types";
import type { TooltipShowRequest } from "./types.ts";

export const TOOLTIP_WIDGET_ID = "@seelen/tooltip" as WidgetId;

export class TooltipTransport {
  private reportedFailure = false;

  private reportFailure(error: unknown): void {
    if (this.reportedFailure) return;
    this.reportedFailure = true;
    console.warn("Tooltip presenter unavailable", error);
  }
  /** Show a tooltip, or reposition it when the session is already visible. */
  show(request: TooltipShowRequest): void {
    const payload: WidgetTriggerPayload = {
      id: TOOLTIP_WIDGET_ID,
      desiredPosition: request.position,
      alignX: request.alignX,
      alignY: request.alignY,
      customArgs: {
        show: true,
        text: request.text,
        session: request.session,
        followX: request.followX,
        followY: request.followY,
        offsetX: request.offsetX,
        offsetY: request.offsetY,
      },
    };
    invoke(SeelenCommand.TriggerWidget, { payload })
      .then(() => {
        this.reportedFailure = false;
      })
      .catch((error) => this.reportFailure(error));
  }

  /** Hide the tooltip belonging to `session`. */
  hide(session: string): void {
    const payload: WidgetTriggerPayload = {
      id: TOOLTIP_WIDGET_ID,
      customArgs: { show: false, session },
    };
    invoke(SeelenCommand.TriggerWidget, { payload }).catch((error) => this.reportFailure(error));
  }
}
