/**
 * NAI Lattice toolbar widget domain types and layout rules.
 *
 * The Lattice host owns descriptors and typed values; this module owns only the
 * desktop-local composition: presentation selection, display text, state tone
 * and the deterministic overflow fit that keeps the toolbar inside its slot.
 */

export type WidgetPresentation = "metric" | "status" | "ticker" | "sparkline" | "counter";

export interface LatticeWidgetSizing {
  minWidth: number;
  preferredWidth: number;
  priority: number;
  collapsible: boolean;
}

export interface LatticeWidgetAction {
  id: string;
  label: string;
  kind: "open-dashboard" | "open-module";
  target: string;
}

/**
 * Host-owned declarative ticker feed. The host applies `select`/`template` and
 * publishes the rendered `messages` in the widget value; the desktop shell only
 * surfaces the spec for Settings and the tooltip.
 */
export interface LatticeTickerSpec {
  source: string;
  select: string;
  fields: string[];
  template: string;
  maxItems: number;
  maxChars: number;
  refreshMs: number;
  staleAfterMs: number;
}

export interface LatticeWidgetDescriptor {
  schema: string;
  id: string;
  provider: string;
  title: string;
  description: string;
  category: string;
  presentation: WidgetPresentation[];
  channels: string[];
  primaryChannel: string;
  sizing: LatticeWidgetSizing;
  actions: LatticeWidgetAction[];
  source: "builtin" | "extension" | "native" | "lattice";
  moduleId?: string;
  /** Host module type for module-owned toolbar widgets (`lusi-aiops`, …). */
  moduleType?: string;
  /** Declarative ticker contract from `/lattice/api/modules`. */
  ticker?: LatticeTickerSpec;
  available: boolean;
  unavailableReason?: string;
  value?: LatticeWidgetValue;
}

export interface LatticeChannelValue {
  value: unknown;
  unit?: string;
  state: string;
  detail?: string;
}

export interface LatticeWidgetValue {
  state: "measured" | "estimated" | "stale" | "unavailable" | "error" | string;
  sampledAt: number;
  source: string;
  label: string;
  value: unknown;
  unit?: string;
  detail?: string;
  channels: Record<string, LatticeChannelValue>;
  messages: string[];
}

export interface LatticeWidgetSnapshot {
  schema: string;
  generatedAt: number;
  source: "lattice" | "native" | "none" | string;
  lattice?: {
    available: boolean;
    stale: boolean;
    controlPort: number | null;
    dashboardUrl: string | null;
    widgetsUrl: string | null;
    iconUrl: string | null;
    error: string | null;
  };
  widgets: LatticeWidgetDescriptor[];
  missing?: string[];
}

export type LatticeWidgetKind = "info" | "cta";
export type LatticeWidgetDensity = "full" | "tickered";

export interface LatticeWidgetPref {
  widgetId: string;
  presentation: "auto" | WidgetPresentation;
  /** `info` = text chip (click toggles density), `cta` = dashboard navigation. */
  kind: LatticeWidgetKind;
  /** `full` = whole value (ticker-scrolled if needed), `tickered` = max 6 chars. */
  density: LatticeWidgetDensity;
  width?: number | null;
  visible: boolean;
}

export interface LatticeToolbarPrefs {
  widgets: LatticeWidgetPref[];
  tickerMode: "static" | "ticker" | "rotate" | "adaptive";
  tickerSpeed: "slow" | "normal" | "fast";
  /** The chip row folds away behind the chevron; the Lattice anchor stays. */
  collapsed: boolean;
  /** Whether hidden overflow chips (+N) are expanded in the toolbar row. */
  overflowExpanded: boolean;
}

export const DEFAULT_LATTICE_PREFS: LatticeToolbarPrefs = {
  widgets: [
    {
      widgetId: "hardware.cpu",
      presentation: "metric",
      kind: "info",
      density: "full",
      visible: true,
    },
    {
      widgetId: "hardware.memory",
      presentation: "metric",
      kind: "info",
      density: "full",
      visible: true,
    },
    {
      widgetId: "hardware.gpu.dedicated",
      presentation: "metric",
      kind: "info",
      density: "full",
      visible: true,
    },
    {
      widgetId: "hardware.npu",
      presentation: "metric",
      kind: "info",
      density: "full",
      visible: true,
    },
    {
      widgetId: "inference.lusi",
      presentation: "status",
      kind: "info",
      density: "full",
      visible: true,
    },
    {
      // Lattice-owned module widget: the new `lusi-aiops` module spec. The
      // descriptor and ticker are served by the fabric host; this is only the
      // default desktop composition.
      widgetId: "nai.lattice.lusi-aiops.status",
      presentation: "status",
      kind: "info",
      density: "full",
      visible: true,
    },
  ],
  tickerMode: "adaptive",
  tickerSpeed: "normal",
  collapsed: false,
  overflowExpanded: false,
};

const PRESENTATIONS: readonly WidgetPresentation[] = [
  "metric",
  "status",
  "ticker",
  "sparkline",
  "counter",
];

const TICKER_MODES = ["static", "ticker", "rotate", "adaptive"] as const;
const TICKER_SPEEDS = ["slow", "normal", "fast"] as const;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asPresentation(value: unknown): "auto" | WidgetPresentation {
  return typeof value === "string" &&
      (value === "auto" || (PRESENTATIONS as readonly string[]).includes(value))
    ? (value as "auto" | WidgetPresentation)
    : "auto";
}

/**
 * Normalizes the persisted profile from prefs. Missing or malformed fields fall
 * back to the default profile; an empty widget list is a valid explicit choice
 * (the icon-only toolbar) and is preserved.
 */
export function normalizeLatticePrefs(raw: unknown): LatticeToolbarPrefs {
  if (!isRecord(raw)) return { ...DEFAULT_LATTICE_PREFS, widgets: [...DEFAULT_LATTICE_PREFS.widgets] };
  const widgetsRaw = raw["widgets"];
  const seen = new Set<string>();
  const widgets: LatticeWidgetPref[] = [];
  if (Array.isArray(widgetsRaw)) {
    for (const entry of widgetsRaw) {
      if (!isRecord(entry)) continue;
      const widgetId = entry["widgetId"];
      if (typeof widgetId !== "string" || widgetId.length === 0 || widgetId.length > 120) continue;
      if (seen.has(widgetId)) continue;
      seen.add(widgetId);
      widgets.push({
        widgetId,
        presentation: asPresentation(entry["presentation"]),
        kind: entry["kind"] === "cta" ? "cta" : "info",
        density: entry["density"] === "tickered" ? "tickered" : "full",
        width: typeof entry["width"] === "number" && Number.isFinite(entry["width"])
          ? Math.min(480, Math.max(24, Math.trunc(entry["width"])))
          : null,
        visible: entry["visible"] !== false,
      });
    }
  } else {
    widgets.push(...DEFAULT_LATTICE_PREFS.widgets);
  }
  const tickerMode = raw["tickerMode"];
  const tickerSpeed = raw["tickerSpeed"];
  return {
    widgets,
    tickerMode: typeof tickerMode === "string" && (TICKER_MODES as readonly string[]).includes(tickerMode)
      ? (tickerMode as LatticeToolbarPrefs["tickerMode"])
      : DEFAULT_LATTICE_PREFS.tickerMode,
    tickerSpeed: typeof tickerSpeed === "string" && (TICKER_SPEEDS as readonly string[]).includes(tickerSpeed)
      ? (tickerSpeed as LatticeToolbarPrefs["tickerSpeed"])
      : DEFAULT_LATTICE_PREFS.tickerSpeed,
    collapsed: raw["collapsed"] === true,
    overflowExpanded: raw["overflowExpanded"] === true,
  };
}

/** The user override wins only when the descriptor actually offers the mode. */
export function resolvePresentation(
  descriptor: LatticeWidgetDescriptor,
  pref: LatticeWidgetPref | undefined,
): WidgetPresentation {
  const requested = pref?.presentation ?? "auto";
  if (requested !== "auto" && descriptor.presentation.includes(requested)) return requested;
  return descriptor.presentation[0] ?? "metric";
}

export function formatThroughputTps(tps: number): string {
  if (!Number.isFinite(tps) || tps < 0) return "0.0 tok/s";
  return tps >= 100 ? `${Math.round(tps)} tok/s` : `${tps.toFixed(1)} tok/s`;
}

export function widgetLabel(descriptor: LatticeWidgetDescriptor): string {
  const value = descriptor.value;
  if (value === undefined) return "—";
  if (descriptor.id === "inference.lusi") {
    const tps = value.channels?.["inference.lusi.throughput_tps"]?.value;
    if (typeof tps === "number" && Number.isFinite(tps)) {
      return formatThroughputTps(tps);
    }
    if (typeof value.value === "number" && Number.isFinite(value.value)) {
      return formatThroughputTps(value.value);
    }
    const lbl = value.label.trim();
    return lbl.length > 0 && !lbl.includes("@standby") ? lbl : "0.0 tok/s";
  }
  if (value.messages.length > 0) {
    return value.messages[0] ?? value.label;
  }
  return value.label.trim().length > 0 ? value.label : "—";
}

/**
 * Compact density is deliberately capped at six characters. Prefer the primary
 * numeric channel (RAM 56%, dGPU 0%, NPU 32%) over a long composite label like
 * "112G/127G"; the full density keeps the complete label and lets the shared
 * ticker scroll it when the chip is narrower.
 */
export function compactLabel(descriptor: LatticeWidgetDescriptor): string {
  const value = descriptor.value;
  if (value === undefined) return "—";
  if (descriptor.id === "inference.lusi") {
    const tps = value.channels?.["inference.lusi.throughput_tps"]?.value;
    if (typeof tps === "number" && Number.isFinite(tps)) {
      return `${tps >= 100 ? Math.round(tps) : tps.toFixed(1)}t/s`;
    }
  }
  const label = value.label.trim();
  if (label.length > 0 && label.length <= 6) return label;
  const primary = value.channels?.[descriptor.primaryChannel];
  if (
    primary !== undefined &&
    typeof primary.value === "number" &&
    Number.isFinite(primary.value)
  ) {
    const text = `${Math.round(primary.value)}${(primary.unit ?? "").replace(/\s+/g, "")}`;
    return text.length <= 6 ? text : text.slice(0, 6);
  }
  if (label.length > 0) return label.slice(0, 6);
  const message = value.messages[0];
  return message !== undefined ? message.slice(0, 6) : "—";
}

export function widgetMessages(descriptor: LatticeWidgetDescriptor): string[] {
  return descriptor.value?.messages ?? [];
}

export function widgetTone(descriptor: LatticeWidgetDescriptor): "ok" | "warn" | "bad" | "dim" {
  const state = descriptor.value?.state ?? "unavailable";
  if (state === "error") return "bad";
  // Lattice attention is a measured condition, not a measurement-provenance
  // problem: a warning stays `measured` but must not be painted healthy.
  const attention = descriptor.value?.channels?.["lattice.attention.level"]?.value;
  if (attention === "critical") return "bad";
  if (attention === "warning") return "warn";
  if (attention === "notice") return "dim";
  if (state === "measured") return "ok";
  if (state === "estimated" || state === "stale") return "warn";
  return "dim";
}

export function isWidgetAvailable(descriptor: LatticeWidgetDescriptor): boolean {
  return descriptor.available || descriptor.value?.state === "measured";
}

/** The primary numeric channel is used by sparklines; never invents a number. */
export function primaryNumeric(descriptor: LatticeWidgetDescriptor): number | null {
  const value = descriptor.value;
  if (value === undefined) return null;
  const primary = value.channels?.[descriptor.primaryChannel];
  if (primary !== undefined && typeof primary.value === "number" && Number.isFinite(primary.value)) {
    return primary.value;
  }
  if (typeof value.value === "number" && Number.isFinite(value.value)) return value.value;
  for (const entry of Object.values(value.channels ?? {})) {
    if (typeof entry.value === "number" && Number.isFinite(entry.value)) return entry.value;
  }
  return null;
}

export interface FitItem {
  id: string;
  priority: number;
  minWidth: number;
  preferredWidth: number;
  collapsible: boolean;
}

export interface FitResult {
  visible: Array<{ id: string; width: number }>;
  hidden: string[];
}

function totalWidth(
  items: FitItem[],
  widths: Map<string, number>,
  gap: number,
): number {
  if (items.length === 0) return 0;
  let total = 0;
  for (const item of items) total += widths.get(item.id) ?? item.minWidth;
  return total + gap * Math.max(0, items.length - 1);
}

/**
 * Deterministic overflow fit. It preserves the full preferred width for the
 * highest-priority widgets and drops lower-priority chips instead of shrinking
 * every chip to an unreadable minimum. A single survivor wider than the slot is
 * clamped; its full text is handled by the shared ticker compositor.
 */
export interface RowFitEntry extends FitItem {
  telemetry: boolean;
}

/**
 * Compute the rendered chip row for `LatticeWidgetHost`.
 *
 * - Collapsed (`overflowExpanded === false`): preserves preferred widths for the
 *   highest-priority chips inside `available` (reserving `overflowChipWidth +
 *   rowGap` when any chip overflows) and hides lower-priority chips into `+N`.
 * - Expanded (`overflowExpanded === true`): NEVER re-hides chips back into `+N`;
 *   every widget stays visible and `hidden` is always `[]` so the `+N` chip
 *   switches cleanly to the `‹` collapse button.
 */
export function fitLatticeHostRow(
  entries: readonly RowFitEntry[],
  available: number,
  overflowExpanded: boolean,
  rowGap = 6,
  overflowChipWidth = 32,
): FitResult {
  if (entries.length === 0) return { visible: [], hidden: [] };

  const byId = new Map(entries.map((entry) => [entry.id, entry]));
  const measureActualRow = (items: readonly { id: string; width: number }[]): number => {
    if (items.length === 0) return 0;
    let width = 0;
    let prevTelemetry: boolean | null = null;
    for (const entry of items) {
      const isTel = byId.get(entry.id)?.telemetry ?? false;
      if (prevTelemetry !== null && !(prevTelemetry && isTel)) {
        width += rowGap;
      }
      width += entry.width;
      prevTelemetry = isTel;
    }
    return width;
  };

  if (overflowExpanded) {
    const work = entries.map((entry) => ({
      id: entry.id,
      width: Math.max(entry.minWidth, entry.preferredWidth),
      minWidth: entry.minWidth,
    }));
    const target = Math.max(0, available - overflowChipWidth - rowGap);
    const actual = measureActualRow(work);
    if (actual > target && target > 0) {
      const totalMin = work.reduce((sum, entry) => sum + entry.minWidth, 0);
      const nonMinOverhead = actual - work.reduce((sum, entry) => sum + entry.width, 0);
      const slack = Math.max(0, target - totalMin - nonMinOverhead);
      const flexTotal = work.reduce((sum, entry) => sum + Math.max(0, entry.width - entry.minWidth), 0);
      if (flexTotal > 0) {
        for (const entry of work) {
          const flex = Math.max(0, entry.width - entry.minWidth);
          if (flex === 0) continue;
          entry.width = Math.max(
            entry.minWidth,
            entry.minWidth + Math.floor((slack * flex) / flexTotal),
          );
        }
      }
    }
    return {
      visible: work.map(({ id, width }) => ({ id, width })),
      hidden: [],
    };
  }

  const work = entries.map((entry) => ({ ...entry }));
  const telemetryCount = work.filter((entry) => entry.telemetry).length;
  const clusterGapSavings = Math.max(0, telemetryCount - 1) * rowGap;
  const totalPreferred =
    work.reduce((sum, entry) => sum + entry.preferredWidth, 0) +
    Math.max(0, work.length - 1) * rowGap;
  const effectiveBudget = available + clusterGapSavings;

  if (totalPreferred > effectiveBudget) {
    const totalMin =
      work.reduce((sum, entry) => sum + entry.minWidth, 0) +
      Math.max(0, work.length - 1) * rowGap;
    const slack = Math.max(0, effectiveBudget - totalMin);
    const flexTotal = work.reduce(
      (sum, entry) => sum + Math.max(0, entry.preferredWidth - entry.minWidth),
      0,
    );
    if (flexTotal > 0) {
      for (const entry of work) {
        const flex = Math.max(0, entry.preferredWidth - entry.minWidth);
        if (flex === 0) continue;
        entry.preferredWidth = Math.max(
          entry.minWidth,
          entry.minWidth + Math.floor((slack * flex) / flexTotal),
        );
      }
    }
  }

  const fitItems: FitItem[] = work.map(({ id, priority, minWidth, preferredWidth, collapsible }) => ({
    id,
    priority,
    minWidth,
    preferredWidth,
    collapsible,
  }));

  const firstPass = fitWidgets(fitItems, effectiveBudget, rowGap);
  const hasHidden = firstPass.hidden.length > 0;
  const targetAvailable = hasHidden
    ? Math.max(0, available - overflowChipWidth - rowGap)
    : available;
  let pass = hasHidden
    ? fitWidgets(fitItems, Math.max(0, effectiveBudget - overflowChipWidth - rowGap), rowGap)
    : firstPass;
  let guard = 0;
  while (measureActualRow(pass.visible) > targetAvailable && guard < work.length) {
    const excess = measureActualRow(pass.visible) - targetAvailable;
    const nextBudget = Math.max(0, targetAvailable - excess);
    pass = fitWidgets(fitItems, nextBudget, rowGap);
    guard += 1;
  }
  return pass;
}

/**
 * Avoid showing both `lattice.activity` (observability alert ticker) and
 * `lattice.summary` (`LATTICE 1` alert counter) side by side on the toolbar:
 * the Lattice anchor dot already reflects `lattice.summary` health/attention,
 * so when `lattice.activity` is visible, `lattice.summary` is redundant.
 */
export function filterRedundantLatticeWidgets(
  widgets: readonly LatticeWidgetDescriptor[],
): LatticeWidgetDescriptor[] {
  const hasActivity = widgets.some((w) => w.id === "lattice.activity");
  if (!hasActivity) return [...widgets];
  return widgets.filter((w) => w.id !== "lattice.summary");
}

export function fitWidgets(
  items: readonly FitItem[],
  availablePx: number,
  gapPx = 6,
): FitResult {
  const available = Math.max(0, Math.floor(availablePx));
  const order = [...items];
  if (order.length === 0) return { visible: [], hidden: [] };
  const widths = new Map<string, number>();
  for (const item of order) {
    widths.set(item.id, Math.max(item.minWidth, item.preferredWidth));
  }
  if (totalWidth(order, widths, gapPx) <= available) {
    return {
      visible: order.map((item) => ({ id: item.id, width: widths.get(item.id) as number })),
      hidden: [],
    };
  }
  // Lowest priority first; on a tie the later widget yields so order stays
  // stable and the leftmost (usually the most important) chip survives.
  const dropOrder = [...order].sort((left, right) => {
    if (left.priority !== right.priority) return left.priority - right.priority;
    return order.indexOf(right) - order.indexOf(left);
  });
  const hidden = new Set<string>();
  for (const item of dropOrder) {
    if (
      totalWidth(
        order.filter((candidate) => !hidden.has(candidate.id)),
        widths,
        gapPx,
      ) <= available
    ) {
      break;
    }
    hidden.add(item.id);
  }
  const visibleItems = order.filter((item) => !hidden.has(item.id));
  if (visibleItems.length === 1 && visibleItems[0] !== undefined) {
    const only = visibleItems[0];
    widths.set(only.id, Math.max(0, Math.min(widths.get(only.id) as number, available)));
  }
  return {
    visible: visibleItems.map((item) => ({ id: item.id, width: widths.get(item.id) as number })),
    hidden: order.filter((item) => hidden.has(item.id)).map((item) => item.id),
  };
}

export function isLusiWidget(widget: LatticeWidgetDescriptor): boolean {
  const id = widget.id.toLowerCase();
  const mod = (widget.moduleType ?? widget.moduleId ?? "").toLowerCase();
  return id.includes("lusi") || mod.includes("lusi") || widget.title.toUpperCase().includes("LUSI");
}

export function lusiHasVoicePe(widget: LatticeWidgetDescriptor): boolean {
  return widget.value?.channels?.["inference.lusi.voice_pe"]?.value === true;
}

export type LusiWidgetTab = "local" | "enterprise" | "voice" | "services";

export function lusiWidgetClickArgs(tab: LusiWidgetTab = "local"): {
  action: "toggle";
  tab: LusiWidgetTab;
} {
  return { action: "toggle", tab };
}

export function lusiWidgetOpenArgs(tab: LusiWidgetTab = "local"): {
  action: "open";
  tab: LusiWidgetTab;
} {
  return { action: "open", tab };
}

export interface LusiContextMenuEntrySpec {
  key:
    | "open-lusi-local"
    | "open-lusi-enterprise"
    | "open-lusi-voice"
    | "open-lusi-voice-pe"
    | "open-lusi-services";
  label: string;
  icon: string;
  tab: LusiWidgetTab;
}

export function lusiWidgetHudMenuEntries(widget: LatticeWidgetDescriptor): LusiContextMenuEntrySpec[] {
  const entries: LusiContextMenuEntrySpec[] = [
    {
      key: "open-lusi-local",
      label: "Runtime",
      icon: "PiCpuBold",
      tab: "local",
    },
    {
      key: "open-lusi-enterprise",
      label: "Enterprise Spot",
      icon: "TbCloud",
      tab: "enterprise",
    },
    {
      key: "open-lusi-voice",
      label: "Voice & Audio",
      icon: "TbAdjustments",
      tab: "voice",
    },
  ];
  if (lusiHasVoicePe(widget)) {
    entries.push({
      key: "open-lusi-voice-pe",
      label: "Voice PE",
      icon: "PiWaveformBold",
      tab: "voice",
    });
  }
  entries.push({
    key: "open-lusi-services",
    label: "Services",
    icon: "TbServer",
    tab: "services",
  });
  return entries;
}
