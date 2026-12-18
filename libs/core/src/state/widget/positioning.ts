import { Alignment, type Frame, type PhysicalMonitor } from "@seelen-ui/types";
import { invoke, subscribe } from "../../handlers/mod.ts";
import { SeelenCommand } from "../../handlers/commands.ts";
import { SeelenEvent } from "../../handlers/events.ts";

interface args {
  frame: Frame;
  originX?: Alignment | null;
  originY?: Alignment | null;
  anchor?: { x: number; y: number } | null;
}

export const monitors: { value: PhysicalMonitor[] } = {
  value: [],
};

export async function initMonitorsState(): Promise<void> {
  monitors.value = await invoke(SeelenCommand.SystemGetMonitors);
  subscribe(SeelenEvent.SystemMonitorsChanged, ({ payload }) => {
    monitors.value = payload;
  });
}

function monitorFromPoint(x: number, y: number): PhysicalMonitor | undefined {
  return monitors.value.find(
    (m) => m.rect.left <= x && x < m.rect.right && m.rect.top <= y && y < m.rect.bottom,
  );
}

function primaryMonitor(): PhysicalMonitor | undefined {
  return monitors.value.find((m) => m.isPrimary);
}

export function adjustPositionByPlacement({
  frame: { x, y, width, height },
  originX,
  originY,
  anchor,
}: args): Frame {
  const anchorPoint = anchor ?? { x, y };

  if (originX === Alignment.Center) {
    x -= width / 2;
  } else if (originX === Alignment.End) {
    x -= width;
  }

  if (originY === Alignment.Center) {
    y -= height / 2;
  } else if (originY === Alignment.End) {
    y -= height;
  }

  const newFrame = fitIntoMonitor({ x, y, width, height }, anchorPoint);
  return {
    x: Math.round(newFrame.x),
    y: Math.round(newFrame.y),
    width: Math.round(newFrame.width),
    height: Math.round(newFrame.height),
  };
}

/** Monitor containing a point (or the primary monitor as fallback). */
export function monitorAt(x: number, y: number): PhysicalMonitor | undefined {
  return monitorFromPoint(Math.round(x), Math.round(y)) || primaryMonitor();
}

export function fitIntoMonitor(
  { x, y, width, height }: Frame,
  anchor?: { x: number; y: number } | null,
): Frame {
  const monitor = (anchor ? monitorFromPoint(Math.round(anchor.x), Math.round(anchor.y)) : undefined) ||
    monitorFromPoint(Math.round(x), Math.round(y)) ||
    primaryMonitor();
  if (monitor) {
    width = Math.min(width, monitor.rect.right - monitor.rect.left);
    height = Math.min(height, monitor.rect.bottom - monitor.rect.top);

    const x2 = x + width;
    const y2 = y + height;

    // check left edge
    if (x < monitor.rect.left) {
      x = monitor.rect.left;
    }

    // check top edge
    if (y < monitor.rect.top) {
      y = monitor.rect.top;
    }

    // check right edge
    if (x2 > monitor.rect.right) {
      x = monitor.rect.right - width;
    }

    // check bottom edge
    if (y2 > monitor.rect.bottom) {
      y = monitor.rect.bottom - height;
    }
  }

  return {
    x,
    y,
    width,
    height,
  };
}
