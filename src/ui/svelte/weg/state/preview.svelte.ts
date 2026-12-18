import { invoke, SeelenCommand } from "@seelen-ui/lib";
import { SeelenWegSide, type UserAppWindow } from "@seelen-ui/lib/types";
import { settingsState } from "./settings.svelte.ts";

import { fitCardWidthToColumns, previewCardChrome, previewCssBounds, resolvePreviewFrame } from "./previewGeometry.ts";

export interface PreviewLayout {
  columns: number;
  rows: number;
  cardWidth: number;
  /** thumbnail box height (CSS px) */
  cardHeight: number;
  /** title/topbar strip height (CSS px), 0 when titles are hidden */
  titleStrip: number;
  /** full card row height = cardHeight + titleStrip (the grid row pitch) */
  cardRowHeight: number;
  popupWidth: number;
  popupHeight: number;
  gap: number;
  padding: number;
  borderRadius: number;
  /** Which axes scroll. "xy" only when the content genuinely exceeds BOTH bounds. */
  scrollable: "none" | "x" | "y" | "xy";
  scaleFactor: number;
}

export interface RawPreviewSettings {
  trigger?: "Hover" | "Click" | "HoverAndClick";
  /// keep the grouped popup aligned to the hovered dock icon regardless of card size
  anchorToIcon?: boolean;
  cardWidth?: number;
  cardHeight?: number;
  aspectRatioMode?: "SourceWindow" | "Fixed";
  aspectRatioNum?: number;
  aspectRatioDen?: number;
  autoGrid?: boolean;
  singleRow?: boolean;
  preferredColumns?: number;
  minColumns?: number;
  maxColumns?: number;
  maxRows?: number;
  maxWidth?: number;
  maxHeight?: number;
  gap?: number;
  padding?: number;
  borderRadius?: number;
  animated?: boolean;
  animationDuration?: number;
  showTitles?: boolean;
  titleLines?: "OneLine" | "TwoLines";
  compactTitles?: boolean;
  titleTooltip?: boolean;
  applicationAwareTitles?: boolean;
  ordering?:
    | "Manual"
    | "Stable"
    | "Mru"
    | "Alphabetical"
    | "ApplicationDefined"
    | "Hybrid";
  hoverOpenDelay?: number;
  /// Legacy (schema-compat only): the preview is hard-gated and never closes on
  /// pointer leave, so these three timing/grace knobs have no runtime effect.
  /// Dismissal happens only through explicit actions (see dockPopups.svelte.ts).
  hoverCloseDelay?: number;
  pointerGraceRegion?: number;
  keepOpenOnTraversal?: boolean;
  cacheEnabled?: boolean;
  cacheMemoryBudget?: number;
  staleWhileRefresh?: boolean;
  prewarmView?: boolean;
  nearestFirstProjection?: boolean;
  groupedClickAction?: "OpenPreview" | "ActivateLastUsed" | "MinimizeRestoreGroup";
  /// While the grouped preview is open, re-capture the shown windows'
  /// thumbnails at this cadence (ms) so the sneak peek stays live. 0 disables.
  liveRefreshMs?: number;
}

const FALLBACK: Required<RawPreviewSettings> = {
  trigger: "Click",
  anchorToIcon: true,
  cardWidth: 320,
  cardHeight: 0,
  aspectRatioMode: "SourceWindow",
  aspectRatioNum: 16,
  aspectRatioDen: 9,
  autoGrid: true,
  singleRow: false,
  preferredColumns: 3,
  minColumns: 1,
  maxColumns: 8,
  maxRows: 4,
  maxWidth: 960,
  maxHeight: 640,
  gap: 6,
  padding: 6,
  borderRadius: 4,
  animated: true,
  animationDuration: 150,
  showTitles: true,
  titleLines: "OneLine",
  compactTitles: true,
  titleTooltip: true,
  applicationAwareTitles: true,
  ordering: "Manual",
  hoverOpenDelay: 0,
  hoverCloseDelay: 150,
  pointerGraceRegion: 24,
  keepOpenOnTraversal: true,
  cacheEnabled: true,
  cacheMemoryBudget: 32768,
  staleWhileRefresh: true,
  prewarmView: true,
  nearestFirstProjection: false,
  groupedClickAction: "OpenPreview",
  liveRefreshMs: 2000,
};

/// Probe counter; not a `$state` because `previewSettings()` is read inside
/// `$derived` expressions and `state_unsafe_mutation` is triggered otherwise.
let _previewSettingsReads = 0;

/// The backend serializes preview settings with canonical camelCase keys
/// (`maxWidth`, `preferredColumns`, ...), while older settings files and the
/// Settings UI patches use the legacy spellings (`maxPopupWidth`, `columns`,
/// ...). Resolve both into the canonical shape so every consumer sees one
/// consistent model.
function normalizePreview(raw: RawPreviewSettings): Required<RawPreviewSettings> {
  const legacy = raw as Record<string, unknown>;
  const merged: Required<RawPreviewSettings> = { ...FALLBACK, ...raw };
  const pick = (canonical: number | undefined, oldKey: string, fallback: number): number => {
    if (typeof canonical === "number") return canonical;
    const legacyValue = legacy[oldKey];
    if (typeof legacyValue === "number") return legacyValue;
    return fallback;
  };
  merged.maxWidth = pick(raw.maxWidth, "maxPopupWidth", FALLBACK.maxWidth);
  merged.maxHeight = pick(raw.maxHeight, "maxPopupHeight", FALLBACK.maxHeight);
  merged.preferredColumns = pick(raw.preferredColumns, "columns", FALLBACK.preferredColumns);
  return merged;
}

export function previewSettings(): Required<RawPreviewSettings> {
  _previewSettingsReads += 1;
  const raw = (settingsState.value as any)?.preview as RawPreviewSettings | undefined;
  if (!raw) {
    return FALLBACK;
  }
  return normalizePreview(raw);
}

export function previewSettingsReads(): number {
  return _previewSettingsReads;
}

// ------------------- layout engine -------------------

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

export function computePreviewLayout(
  count: number,
  monitor: { rect: { left: number; top: number; right: number; bottom: number }; scaleFactor: number },
  side?: SeelenWegSide,
): PreviewLayout {
  const s = previewSettings();
  const scale = monitor.scaleFactor || 1;

  // The model emits CSS px (webview CSS == logical px), while the native popup
  // frame is physical px and the popup preset clamps it to the monitor
  // (fitIntoMonitor). Cap the configured bounds to the monitor's CSS size so a
  // `maxHeight * scale` larger than the monitor (e.g. 560 * 2 = 1120 CSS on a
  // 1080-CSS-tall 4K@200% monitor, which happens as soon as the grid grows to
  // fill the bound — 14 grouped windows is enough) can never produce a
  // predicted size the placement must clamp: the predicted-vs-measured gate
  // would then compare the clamped frame against the unclamped prediction and
  // abort the session (abort-predicted-vs-measured), keeping the preview
  // hidden forever.
  // Settings and DOM dimensions are CSS pixels. The native autosizer applies
  // DPR exactly once; multiplying here as well inflated the window at 200% DPI.
  const { width: maxPopupW, height: maxPopupH } = previewCssBounds(s.maxWidth, s.maxHeight, monitor);
  const gap = Math.round(s.gap);
  const padding = Math.round(s.padding);
  const borderRadius = Math.round(s.borderRadius);
  // Card chrome in CSS px, mirroring weg-preview.scss exactly:
  //   .weg-item-preview padding (6px) top+bottom
  //   + topbar (20px buttons / one text line, 2 lines when TwoLines)
  //   + flex gap (6px) between topbar and image.
  // The grid row pitch is cardHeight + titleStrip; the native popup frame is
  // sized from the same numbers, so the predicted size equals the DOM size.
  const titleStrip = previewCardChrome(
    s.showTitles,
    s.titleLines === "TwoLines",
    count > 1 && (s.ordering === "Manual" || s.ordering === "Hybrid"),
  );

  const baseW = Math.round(s.cardWidth);
  const ratio = s.aspectRatioMode === "Fixed" && s.aspectRatioDen > 0 ? s.aspectRatioNum / s.aspectRatioDen : 16 / 9;

  let cardWidth = Math.max(baseW, 64);
  let cardHeight = s.cardHeight > 0 ? Math.round(s.cardHeight) : Math.round(cardWidth / ratio);

  const innerW = Math.max(maxPopupW - padding * 2, 64);
  const innerH = Math.max(maxPopupH - padding * 2, cardHeight + titleStrip);

  // Orientation-first: the dock side is the layout constraint of record.
  // Left/Right docks have a vertical primary axis -> single column, grow rows,
  // scroll vertically. Top/Bottom docks keep the adaptive width-driven grid.
  const vertical = side === SeelenWegSide.Left || side === SeelenWegSide.Right;

  let columns: number;
  if (s.singleRow) {
    // Single-line mode: one row on a horizontal dock, one column on a vertical
    // dock, always along the dock axis. Overrides autoGrid/maxRows entirely;
    // the popup scrolls along the dock axis when the content exceeds the
    // configured popup bounds.
    columns = vertical ? 1 : Math.max(count, 1);
  } else if (vertical) {
    columns = 1;
  } else if (!s.autoGrid || s.ordering !== "Manual") {
    columns = Math.min(Math.max(1, count), clamp(s.preferredColumns, s.minColumns, s.maxColumns));
  } else {
    columns = clamp(
      Math.floor((innerW + gap) / (cardWidth + gap)),
      s.minColumns,
      Math.min(s.maxColumns, Math.max(count, 1)),
    );
  }

  let rows = Math.ceil(count / columns);
  let scrollable: PreviewLayout["scrollable"] = "none";

  // The configured maxWidth is a bound, not a licence to clip: shrink the
  // cards so the chosen column count fits. Single-row mode deliberately keeps
  // full-size cards and scrolls horizontally, so it is excluded.
  if (!s.singleRow) {
    const fitted = fitCardWidthToColumns(innerW, columns, gap, cardWidth);
    if (fitted < cardWidth) {
      cardWidth = fitted;
      if (s.cardHeight <= 0) {
        cardHeight = Math.round(cardWidth / ratio);
      }
    }
  }
  if (s.singleRow) {
    // single-line content scrolls once it exceeds the popup bounds
    const requiredW = columns * cardWidth + (columns - 1) * gap + padding * 2;
    const requiredH = rows * (cardHeight + titleStrip) + Math.max(0, rows - 1) * gap + padding * 2;
    if (vertical && requiredH > maxPopupH) {
      scrollable = "y";
    } else if (!vertical && requiredW > maxPopupW) {
      scrollable = "x";
    }
  } else if (rows > s.maxRows) {
    scrollable = "y";
    rows = s.maxRows;
  }

  // Fit cards into the popup height; never in single-column mode, where the
  // whole point is a full-height column that scrolls instead of shrinking.
  if (!(s.singleRow && vertical)) {
    while (rows * (cardHeight + titleStrip) + (rows - 1) * gap > innerH && cardHeight > 40) {
      cardHeight = Math.max(40, Math.round(cardHeight * 0.92));
    }
  }

  const contentW = columns * cardWidth + (columns - 1) * gap;
  const visibleRows = Math.max(1, Math.ceil(Math.min(count, 999) / columns));
  const contentH = visibleRows * (cardHeight + titleStrip) + Math.max(0, visibleRows - 1) * gap;

  // Resolve the scroll axes and the frame size in ONE pure, unit-tested place
  // (`resolvePreviewFrame`). A scrollbar must reserve its gutter on the CROSS
  // axis, otherwise the bar itself creates an overflow on the other axis — the
  // reason a grouped dock icon showed a horizontal scrollbar just because the
  // grid scrolled vertically.
  const frame = resolvePreviewFrame(
    contentW + padding * 2,
    contentH + padding * 2,
    maxPopupW,
    maxPopupH,
    { x: scrollable === "x", y: scrollable === "y" },
  );
  scrollable = frame.scrollable;
  const popupWidth = frame.popupWidth;
  const popupHeight = frame.popupHeight;

  return {
    columns,
    rows,
    cardWidth,
    cardHeight,
    titleStrip,
    cardRowHeight: cardHeight + titleStrip,
    popupWidth,
    popupHeight,
    gap,
    padding,
    borderRadius,
    scrollable,
    scaleFactor: scale,
  };
}

// ------------------- group identity (mirrors the native identity core) -------------------

/** VS Code can report different (or missing) AUMIDs for the same channel. */
export function vscodeGroupKey(umid: string | null | undefined, path: string | null | undefined): string | null {
  const normalizedPath = path?.trim().replace(/^"|"$/g, "").toLowerCase() ?? "";
  const executable = normalizedPath.split(/[\\/]/).pop();
  const appId = umid?.toLowerCase() ?? "";
  if (
    executable !== "code.exe" && executable !== "code - insiders.exe" &&
    !appId.startsWith("microsoft.visualstudiocode")
  ) return null;
  return executable === "code - insiders.exe" || appId.includes("insiders") || normalizedPath.includes("insiders")
    ? "vscode-insiders"
    : "code";
}

/// Mirrors `identity.rs` application-key normalization so all surfaces use
/// ONE semantic identity model. Keep in sync with
/// `src/background/modules/weg_core/identity.rs`.
export function appKeyOf(w: UserAppWindow): string {
  // Provider-owned identity (installed PWA) wins over the browser that hosts
  // the process; the backend publishes the same key in `app_key`.
  if (w.appKey) return w.appKey.toLowerCase();
  const umid = w.umid?.toLowerCase().replace(/ /g, ".") ?? "";
  const stem = (w.process?.path?.toLowerCase().split(/[\\/]/).pop() ?? "")
    .replace(/\.exe$/, "");
  const path = w.process?.path?.toLowerCase() ?? "";
  const app = w.appName?.toLowerCase() ?? "";

  if (stem.startsWith("msedge") || stem === "edge" || umid.startsWith("microsoft.edge")) {
    if (stem.endsWith("_beta") || umid.endsWith(".beta") || path.includes("edge beta")) {
      return "edge-beta";
    }
    if (stem.endsWith("_dev") || umid.endsWith(".dev") || path.includes("edge dev")) {
      return "edge-dev";
    }
    if (stem.endsWith("_canary") || umid.endsWith(".canary") || path.includes("edge canary")) {
      return "edge-canary";
    }
    return "edge-stable";
  }
  const codeGroup = vscodeGroupKey(w.umid, w.process?.path);
  if (codeGroup) return codeGroup;
  if (stem === "wt" || umid.startsWith("microsoft.windowsterminal")) {
    if (umid.endsWith(".canary") || path.includes("canary")) return "wt-canary";
    return "wt";
  }
  return umid || stem || app;
}

// ------------------- hover timing (stage model) -------------------

interface StageModel {
  t0Date: number;
  init: number;
  metadata: number;
  layout: number;
  thumbnail: number;
}

let stages: StageModel | null = null;

/// Snapshot of the live stage model (for the atomic acceptance trace).
export function stagesSnapshot(): StageModel | null {
  return stages;
}

/// t0Date comes from the dock webview `Date.now()` at pointer enter.
/// This module runs in the preview webview; cross-context deltas are based on
/// `performance.timeOrigin` (epoch ms) and intra-context on `performance.now()`.
export function startTiming(t0Date: number | undefined): void {
  if (!t0Date) {
    return;
  }
  stages = { t0Date, init: performance.now(), metadata: 0, layout: 0, thumbnail: 0 };
}

export function markMetadata(): void {
  if (stages && !stages.metadata) {
    stages.metadata = performance.now();
  }
}

export function markLayout(): void {
  if (stages && !stages.layout) {
    stages.layout = performance.now();
  }
}

export function markThumbnail(): void {
  if (stages && !stages.thumbnail) {
    stages.thumbnail = performance.now();
  }
}

function epochMs(pnow: number): number {
  return performance.timeOrigin + pnow;
}

export function reportFirstPaint(cacheHit: boolean): void {
  if (!stages) {
    return;
  }
  const t0 = stages.t0Date;
  const paint = performance.now();
  // One time domain: every stage is converted to epoch ms with
  // `performance.timeOrigin + performance.now()` before deltas are taken,
  // so duplicated epoch offsets cannot appear.
  const latency = {
    metadataReadyUs: Math.max(
      0,
      Math.round((epochMs(stages.metadata || stages.init) - t0) * 1000),
    ),
    layoutReadyUs: Math.max(
      0,
      Math.round((epochMs(stages.layout || stages.init) - t0) * 1000),
    ),
    thumbnailReadyUs: Math.max(
      0,
      Math.round((epochMs(stages.thumbnail || stages.init) - t0) * 1000),
    ),
    firstPaintUs: Math.max(0, Math.round((epochMs(paint) - t0) * 1000)),
    cacheHit,
  };
  invoke(SeelenCommand.WegReportPreviewLatency, { latency }).catch(() => {});
  stages = null;
}
