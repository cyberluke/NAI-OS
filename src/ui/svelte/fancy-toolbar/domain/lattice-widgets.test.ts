/// <reference lib="deno.ns" />
import { assertEquals } from "@std/assert";
import {
  compactLabel,
  DEFAULT_LATTICE_PREFS,
  filterRedundantLatticeWidgets,
  type FitItem,
  fitLatticeHostRow,
  fitWidgets,
  type LatticeWidgetDescriptor,
  lusiWidgetClickArgs,
  lusiWidgetHudMenuEntries,
  lusiWidgetOpenArgs,
  normalizeLatticePrefs,
  primaryNumeric,
  resolvePresentation,
  type RowFitEntry,
  widgetLabel,
  widgetTone,
} from "./lattice-widgets.ts";

const item = (
  id: string,
  priority: number,
  minWidth: number,
  preferredWidth: number,
  collapsible = true,
): FitItem => ({ id, priority, minWidth, preferredWidth, collapsible });

Deno.test("fit keeps preferred widths when the row fits", () => {
  const result = fitWidgets(
    [item("a", 50, 48, 64), item("b", 40, 56, 84)],
    200,
    6,
  );
  assertEquals(result.hidden, []);
  assertEquals(result.visible, [
    { id: "a", width: 64 },
    { id: "b", width: 84 },
  ]);
});

Deno.test("fit drops a low-priority chip instead of shrinking every chip", () => {
  const result = fitWidgets(
    [item("a", 50, 48, 96), item("b", 40, 56, 96)],
    170,
    6,
  );
  assertEquals(result.hidden, ["b"]);
  assertEquals(result.visible, [{ id: "a", width: 96 }]);
});

Deno.test("fit drops the lowest priority widget next", () => {
  const result = fitWidgets(
    [item("cpu", 90, 48, 64), item("lusi", 40, 64, 96), item("npu", 50, 52, 72)],
    150,
    6,
  );
  assertEquals(result.hidden, ["lusi"]);
  assertEquals(result.visible.map((entry) => entry.id), ["cpu", "npu"]);
  assertEquals(result.visible[0].width + result.visible[1].width + 6 <= 150, true);
});

Deno.test("fit never exceeds the available slot", () => {
  const items = [
    item("a", 90, 60, 120),
    item("b", 80, 60, 120),
    item("c", 70, 60, 120),
    item("d", 60, 60, 120),
  ];
  for (const available of [0, 1, 30, 61, 120, 200, 359, 360, 480]) {
    const result = fitWidgets(items, available, 6);
    const used = result.visible.reduce((sum, entry) => sum + entry.width, 0) +
      Math.max(0, result.visible.length - 1) * 6;
    assertEquals(used <= available, true, `available=${available} used=${used}`);
  }
});

Deno.test("fit preserves the declared order despite priority drops", () => {
  const result = fitWidgets(
    [item("left", 10, 40, 80), item("middle", 99, 40, 80), item("right", 50, 40, 80)],
    130,
    6,
  );
  // Full widths are preserved for the highest-priority survivor; the lower
  // priority chips are dropped instead of shrinking middle to an unreadable
  // minimum.
  assertEquals(result.hidden, ["left", "right"]);
  assertEquals(result.visible.map((entry) => entry.id), ["middle"]);
});

Deno.test("normalization preserves an explicit empty profile and rejects junk", () => {
  const empty = normalizeLatticePrefs({ widgets: [] });
  assertEquals(empty.widgets, []);
  assertEquals(empty.tickerMode, "adaptive");

  const junk = normalizeLatticePrefs({
    widgets: [
      { widgetId: "hardware.cpu", presentation: "hologram", visible: "yes" },
      { widgetId: "hardware.cpu", presentation: "status" },
      { widgetId: "", presentation: "metric" },
      { widgetId: "inference.lusi", presentation: "ticker", width: 9999, visible: false },
    ],
    tickerMode: "nope",
    tickerSpeed: "fast",
  });
  assertEquals(junk.widgets.length, 2);
  assertEquals(junk.widgets[0].presentation, "auto");
  assertEquals(junk.widgets[0].kind, "info");
  assertEquals(junk.widgets[0].density, "full");
  assertEquals(junk.widgets[0].visible, true);
  assertEquals(junk.widgets[1].presentation, "ticker");
  assertEquals(junk.widgets[1].width, 480);
  assertEquals(junk.widgets[1].visible, false);
  assertEquals(junk.tickerMode, DEFAULT_LATTICE_PREFS.tickerMode);
  assertEquals(junk.tickerSpeed, "fast");
});

Deno.test("presentation and label use only declared data", () => {
  const descriptor = {
    schema: "nai.widget.v1",
    id: "hardware.cpu",
    provider: "nai.lattice",
    title: "CPU",
    description: "cpu",
    category: "hardware",
    presentation: ["metric", "sparkline"],
    channels: ["hardware.cpu.utilization"],
    primaryChannel: "hardware.cpu.utilization",
    sizing: { minWidth: 46, preferredWidth: 64, priority: 90, collapsible: true },
    actions: [],
    source: "builtin",
    available: true,
    value: {
      state: "measured",
      sampledAt: 1,
      source: "GetSystemTimes",
      label: "52%",
      value: 52,
      unit: "%",
      channels: {
        "hardware.cpu.utilization": { value: 52, unit: "%", state: "measured" },
      },
      messages: [],
    },
  } as LatticeWidgetDescriptor;
  assertEquals(resolvePresentation(descriptor, undefined), "metric");
  assertEquals(
    resolvePresentation(descriptor, {
      widgetId: "hardware.cpu",
      presentation: "ticker",
      kind: "info",
      density: "full",
      visible: true,
    }),
    "metric",
  );
  assertEquals(
    resolvePresentation(descriptor, {
      widgetId: "hardware.cpu",
      presentation: "sparkline",
      kind: "info",
      density: "full",
      visible: true,
    }),
    "sparkline",
  );
  assertEquals(widgetLabel(descriptor), "52%");
  assertEquals(primaryNumeric(descriptor), 52);
  assertEquals(widgetTone(descriptor), "ok");
});

Deno.test("attention severity colours the chip without faking the provenance state", () => {
  const base = {
    schema: "nai.widget.v1",
    id: "lattice.summary",
    provider: "nai.lattice",
    title: "Lattice",
    description: "attention",
    category: "lattice",
    presentation: ["metric", "status"],
    channels: ["lattice.attention.level"],
    primaryChannel: "lattice.attention.level",
    sizing: { minWidth: 48, preferredWidth: 64, priority: 85, collapsible: false },
    actions: [],
    source: "builtin",
    available: true,
  };
  const tone = (level: string) =>
    widgetTone({
      ...base,
      value: {
        state: "measured",
        sampledAt: 1,
        source: "lattice.summary",
        label: "Storage over budget",
        value: 1,
        channels: {
          "lattice.attention.level": { value: level, state: "measured" },
        },
        messages: [],
      },
    } as LatticeWidgetDescriptor);
  assertEquals(tone("critical"), "bad");
  assertEquals(tone("warning"), "warn");
  assertEquals(tone("notice"), "dim");
  assertEquals(tone("ok"), "ok");
});

Deno.test("compact density caps the value at six characters", () => {
  const memory = {
    schema: "nai.widget.v1",
    id: "hardware.memory",
    provider: "nai.lattice",
    title: "RAM",
    description: "ram",
    category: "hardware",
    presentation: ["metric"],
    channels: ["hardware.memory.percent"],
    primaryChannel: "hardware.memory.percent",
    sizing: { minWidth: 56, preferredWidth: 84, priority: 85, collapsible: true },
    actions: [],
    source: "builtin",
    available: true,
    value: {
      state: "measured",
      sampledAt: 1,
      source: "GlobalMemoryStatusEx",
      label: "112G/127G",
      value: 88,
      unit: "%",
      channels: {
        "hardware.memory.percent": { value: 88, unit: "%", state: "measured" },
      },
      messages: [],
    },
  } as LatticeWidgetDescriptor;
  assertEquals(compactLabel(memory), "88%");
  assertEquals(compactLabel(memory).length <= 6, true);
});

Deno.test("fitLatticeHostRow expands all widgets when overflowExpanded is true without re-hiding into +5", () => {
  const entries: RowFitEntry[] = [
    { ...item("hardware.cpu", 90, 44, 58), telemetry: true },
    { ...item("hardware.gpu.dedicated", 80, 52, 64), telemetry: true },
    { ...item("hardware.npu", 70, 44, 54), telemetry: true },
    { ...item("inference.lusi", 65, 58, 72), telemetry: false },
    { ...item("signal.newswire", 50, 72, 84), telemetry: false },
    { ...item("lattice.activity", 40, 140, 280), telemetry: false },
  ];

  // Tight budget hides 2 widgets into +2.
  const collapsed = fitLatticeHostRow(entries, 360, false, 6, 32);
  assertEquals(collapsed.hidden.length > 0, true);

  // Expanding (+N clicked) must show ALL 6 widgets inline and never re-hide any.
  const expanded = fitLatticeHostRow(entries, 360, true, 6, 32);
  assertEquals(expanded.hidden, []);
  assertEquals(expanded.visible.length, entries.length);
});

Deno.test("filterRedundantLatticeWidgets drops lattice.summary when lattice.activity is present", () => {
  const mk = (id: string): LatticeWidgetDescriptor => ({
    schema: "nai.widget.v1",
    id,
    provider: "nai.lattice",
    title: id,
    description: id,
    category: "lattice",
    presentation: ["metric"],
    channels: [],
    primaryChannel: "",
    sizing: { minWidth: 48, preferredWidth: 64, priority: 50, collapsible: true },
    actions: [],
    source: "builtin",
    available: true,
  });

  const both = filterRedundantLatticeWidgets([mk("hardware.cpu"), mk("lattice.activity"), mk("lattice.summary")]);
  assertEquals(both.map((w) => w.id), ["hardware.cpu", "lattice.activity"]);

  const summaryOnly = filterRedundantLatticeWidgets([mk("hardware.cpu"), mk("lattice.summary")]);
  assertEquals(summaryOnly.map((w) => w.id), ["hardware.cpu", "lattice.summary"]);
});

Deno.test("widgetLabel formats inference.lusi throughput in tok/s instead of standby message strings", () => {
  const lusi: LatticeWidgetDescriptor = {
    schema: "nai.widget.v1",
    id: "inference.lusi",
    provider: "nai.lattice",
    title: "LUSI",
    description: "LUSI",
    category: "inference",
    presentation: ["status", "metric", "ticker"],
    channels: ["inference.lusi.throughput_tps"],
    primaryChannel: "inference.lusi.throughput_tps",
    sizing: { minWidth: 64, preferredWidth: 96, priority: 65, collapsible: true },
    actions: [],
    source: "builtin",
    available: true,
    value: {
      state: "measured",
      sampledAt: 1,
      source: "lusi.telemetry",
      label: "36.4 tok/s",
      value: 36.4,
      unit: "tok/s",
      channels: {
        "inference.lusi.throughput_tps": { value: 36.4, unit: "tok/s", state: "measured" },
      },
      messages: ["browser.offload@standby · chat.interactive@standby"],
    },
  };
  assertEquals(widgetLabel(lusi), "36.4 tok/s");
});

Deno.test("LUSI chip defaults to local, supports explicit compact tabs, and gates Voice PE on voice_pe", () => {
  assertEquals(lusiWidgetClickArgs(), { action: "toggle", tab: "local" });
  assertEquals(lusiWidgetClickArgs("local"), { action: "toggle", tab: "local" });
  assertEquals(lusiWidgetOpenArgs("enterprise"), { action: "open", tab: "enterprise" });
  assertEquals(lusiWidgetOpenArgs("voice"), { action: "open", tab: "voice" });

  const withoutVoicePe: LatticeWidgetDescriptor = {
    schema: "nai.widget.v1",
    id: "inference.lusi",
    provider: "nai.lattice",
    title: "LUSI",
    description: "LUSI",
    category: "inference",
    presentation: ["status", "metric"],
    channels: ["inference.lusi.throughput_tps"],
    primaryChannel: "inference.lusi.throughput_tps",
    sizing: { minWidth: 64, preferredWidth: 96, priority: 65, collapsible: true },
    actions: [],
    source: "builtin",
    available: true,
    value: {
      state: "measured",
      sampledAt: 1,
      source: "lusi.telemetry",
      label: "36.4 tok/s",
      value: 36.4,
      unit: "tok/s",
      channels: {
        "inference.lusi.voice_pe": { value: false, state: "measured" },
      },
      messages: [],
    },
  };

  assertEquals(
    lusiWidgetHudMenuEntries(withoutVoicePe).map((e) => ({ key: e.key, tab: e.tab, label: e.label })),
    [
      { key: "open-lusi-local", tab: "local", label: "Runtime" },
      { key: "open-lusi-enterprise", tab: "enterprise", label: "Enterprise Spot" },
      { key: "open-lusi-voice", tab: "voice", label: "Voice & Audio" },
      { key: "open-lusi-services", tab: "services", label: "Services" },
    ],
  );

  const withVoicePe: LatticeWidgetDescriptor = {
    ...withoutVoicePe,
    value: {
      ...withoutVoicePe.value!,
      channels: {
        "inference.lusi.voice_pe": { value: true, state: "measured" },
      },
    },
  };

  assertEquals(
    lusiWidgetHudMenuEntries(withVoicePe).map((e) => ({ key: e.key, tab: e.tab, label: e.label })),
    [
      { key: "open-lusi-local", tab: "local", label: "Runtime" },
      { key: "open-lusi-enterprise", tab: "enterprise", label: "Enterprise Spot" },
      { key: "open-lusi-voice", tab: "voice", label: "Voice & Audio" },
      { key: "open-lusi-voice-pe", tab: "voice", label: "Voice PE" },
      { key: "open-lusi-services", tab: "services", label: "Services" },
    ],
  );
});
