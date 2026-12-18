import { assertEquals } from "@std/assert";
import { Alignment, type MonitorId, type PhysicalMonitor } from "@seelen-ui/types";
import { adjustPositionByPlacement, fitIntoMonitor, monitorAt, monitors } from "./positioning.ts";

const PRIMARY_MONITOR: PhysicalMonitor = {
  id: "\\\\.\\DISPLAY1" as MonitorId,
  name: "Primary",
  rect: { left: 0, top: 0, right: 3840, bottom: 2160 },
  scaleFactor: 2.25,
  isPrimary: true,
};

const SECONDARY_LEFT_MONITOR: PhysicalMonitor = {
  id: "\\\\.\\DISPLAY2" as MonitorId,
  name: "Secondary Left",
  rect: { left: -3840, top: 0, right: 0, bottom: 2160 },
  scaleFactor: 2.0,
  isPrimary: false,
};

function withMonitors(list: PhysicalMonitor[], fn: () => void): void {
  const previous = monitors.value;
  monitors.value = list;
  try {
    fn();
  } finally {
    monitors.value = previous;
  }
}

Deno.test("adjustPositionByPlacement keeps popup clamped to secondary negative-X monitor when shifted top-left crosses left edge", () => {
  withMonitors([PRIMARY_MONITOR, SECONDARY_LEFT_MONITOR], () => {
    const anchor = { x: -3700, y: 2040 };
    const placed = adjustPositionByPlacement({
      frame: { x: anchor.x, y: anchor.y, width: 1920, height: 1248 },
      originX: Alignment.Center,
      originY: Alignment.End,
      anchor,
    });

    // Shifted top-left x = -3700 - 960 = -4660 (outside [-3840, 0)),
    // so it must clamp to -3840 on Monitor 2, NOT fall back to primary (x = 0).
    assertEquals(placed, {
      x: -3840,
      y: 792,
      width: 1920,
      height: 1248,
    });
  });
});

Deno.test("adjustPositionByPlacement keeps popup clamped to primary monitor when shifted top-left crosses into negative-X secondary monitor", () => {
  withMonitors([PRIMARY_MONITOR, SECONDARY_LEFT_MONITOR], () => {
    const anchor = { x: 100, y: 2040 };
    const placed = adjustPositionByPlacement({
      frame: { x: anchor.x, y: anchor.y, width: 2160, height: 1404 },
      originX: Alignment.Center,
      originY: Alignment.End,
      anchor,
    });

    // Shifted top-left x = 100 - 1080 = -980 lies inside Monitor 2,
    // but the anchor is on Primary (0..3840), so it must clamp to x = 0 on Primary.
    assertEquals(placed, {
      x: 0,
      y: 636,
      width: 2160,
      height: 1404,
    });
  });
});

Deno.test("fitIntoMonitor uses anchor monitor when shifted rect starts outside monitor bounds", () => {
  withMonitors([PRIMARY_MONITOR, SECONDARY_LEFT_MONITOR], () => {
    const fitted = fitIntoMonitor(
      { x: -4200, y: 800, width: 1920, height: 1248 },
      { x: -3600, y: 2048 },
    );
    assertEquals(fitted, {
      x: -3840,
      y: 800,
      width: 1920,
      height: 1248,
    });
  });
});

Deno.test("monitorAt and targetDpr calculation match secondary 2.0 DPR vs primary 2.25 DPR", () => {
  withMonitors([PRIMARY_MONITOR, SECONDARY_LEFT_MONITOR], () => {
    const secondary = monitorAt(-1920, 2040);
    assertEquals(secondary?.id, SECONDARY_LEFT_MONITOR.id);
    assertEquals(secondary?.scaleFactor, 2.0);

    const predictedCss = { width: 960, height: 624 };
    const targetDpr = secondary?.scaleFactor ?? 1;
    const physical = {
      width: Math.ceil(predictedCss.width * targetDpr),
      height: Math.ceil(predictedCss.height * targetDpr),
    };
    assertEquals(physical, { width: 1920, height: 1248 });

    // Gate dividing physical by targetDpr (2.0) recovers 960x624 exactly,
    // whereas primary DPR (2.25) would miscompute 853.33x554.67 and reject.
    const measuredCssAtTargetDpr = {
      width: physical.width / targetDpr,
      height: physical.height / targetDpr,
    };
    assertEquals(measuredCssAtTargetDpr, predictedCss);

    const primary = monitorAt(1920, 2040);
    assertEquals(primary?.scaleFactor, 2.25);
    const wrongCssAtPrimaryDpr = physical.width / (primary?.scaleFactor ?? 1);
    assertEquals(Math.abs(wrongCssAtPrimaryDpr - predictedCss.width) > 100, true);
  });
});
