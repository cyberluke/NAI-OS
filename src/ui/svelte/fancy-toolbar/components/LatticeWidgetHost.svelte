<script lang="ts">
  import { onMount } from "svelte";
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import {
    Alignment,
    FancyToolbarSide,
    type ContextMenu,
    type ContextMenuItem,
    type ResourceId,
  } from "@seelen-ui/lib/types";
  import { settingsState } from "../state/settings.svelte.ts";
  import {
    compactLabel,
    fitLatticeHostRow,
    isLusiWidget,
    lusiHasVoicePe,
    lusiWidgetClickArgs,
    lusiWidgetHudMenuEntries,
    lusiWidgetOpenArgs,
    primaryNumeric,
    resolvePresentation,
    widgetLabel,
    widgetTone,
    type LatticeWidgetDescriptor,
    type LatticeWidgetKind,
    type LatticeWidgetPref,
    type LusiWidgetTab,
    type WidgetPresentation,
  } from "../domain/lattice-widgets.ts";
  import { latticeWidgets } from "../state/latticeWidgets.svelte.ts";
  import { toolbarTicker } from "../state/toolbarTicker.ts";
  import { t } from "../i18n/index.ts";

  const ANCHOR_WIDTH = 30;
  const FOLD_WIDTH = 18;
  const ROW_GAP = 6;
  const HOST_GAP = 6;
  const OVERFLOW_CHIP_WIDTH = 32;
  const RESERVED_WIDTH = ANCHOR_WIDTH + FOLD_WIDTH + 2 * HOST_GAP;
  const MAX_HISTORY = 32;
  const CTA_MIN_WIDTH = 78;
  const TICKER_MAX_WIDTH = 260;
  const TELEMETRY_MIN_WIDTH = 44;
  const TELEMETRY_MAX_WIDTH = 132;
  const CHIP_FONT = '600 12px "72", "SAP 72", "Segoe UI Variable Text", "Segoe UI", sans-serif';
  const TITLE_FONT = '600 9px "72", "SAP 72", "Segoe UI Variable Text", "Segoe UI", sans-serif';

  interface VisibleEntry {
    widget: LatticeWidgetDescriptor;
    width: number;
    kind: LatticeWidgetKind;
    mode: WidgetPresentation;
    label: string;
    telemetry: boolean;
  }

  interface WidgetGroup {
    telemetry: boolean;
    entries: VisibleEntry[];
  }

  let root: HTMLDivElement;
  let available = $state(0);
  let history = $state<Record<string, number[]>>({});
  let rotateIndex = $state(0);
  let iconFailed = $state(false);
  // Single source of truth: collapse & overflow state always derive directly from the persisted store.
  const collapsed = $derived(latticeWidgets.profile.collapsed);
  const overflowExpanded = $derived(latticeWidgets.profile.overflowExpanded);

  const merged = $derived(latticeWidgets.merged);
  const rotateMode = $derived(latticeWidgets.profile.tickerMode === "rotate");
  const displayWidgets = $derived.by(() => {
    if (!rotateMode) return merged;
    if (merged.length === 0) return [];
    const only = merged[rotateIndex % merged.length];
    return only === undefined ? [] : [only];
  });

  function preferenceFor(widgetId: string): LatticeWidgetPref | undefined {
    return latticeWidgets.profile.widgets.find((pref) => pref.widgetId === widgetId);
  }

  function kindFor(widget: LatticeWidgetDescriptor): LatticeWidgetKind {
    return preferenceFor(widget.id)?.kind === "cta" ? "cta" : "info";
  }

  function modeFor(widget: LatticeWidgetDescriptor): WidgetPresentation {
    const mode = resolvePresentation(widget, preferenceFor(widget.id));
    if (mode === "ticker" && latticeWidgets.profile.tickerMode === "static") {
      return widget.presentation.includes("status") ? "status" : "metric";
    }
    return mode;
  }

  function chipLabel(widget: LatticeWidgetDescriptor): string {
    return preferenceFor(widget.id)?.density === "tickered"
      ? compactLabel(widget)
      : widgetLabel(widget);
  }

  /**
   * Telemetry cells reserve one column width across the cluster. An absent
   * sensor must not stretch every cell with a sentence-long "unavailable"
   * label: keep the instrument grammar ("—" / "ERR") and leave the exact
   * reason in the chip tooltip (`widgetTitle`).
   */
  function telemetryLabel(widget: LatticeWidgetDescriptor): string {
    const state = widget.value?.state;
    if (widget.value === undefined || state === "unavailable") return "—";
    if (state === "error") return "ERR";
    return chipLabel(widget);
  }

  function widgetTitle(widget: LatticeWidgetDescriptor): string {
    const detail = widget.value?.detail ?? widget.unavailableReason ?? "";
    const ticker = widget.ticker
      ? `ticker ${widget.ticker.source}/${widget.ticker.select} · ${widget.ticker.refreshMs} ms refresh · ${widget.ticker.staleAfterMs} ms stale`
      : "";
    const suffix = [detail, ticker].filter((part) => part.length > 0).join(" · ");
    return suffix ? `${widget.title} — ${suffix}` : widget.title;
  }

  function tickerHasMessages(widget: LatticeWidgetDescriptor): boolean {
    return (widget.value?.messages?.length ?? 0) > 0;
  }

  function tickerText(widget: LatticeWidgetDescriptor): string {
    const messages = widget.value?.messages ?? [];
    if (messages.length > 0) return messages.join("   ·   ");
    return widgetLabel(widget);
  }

  let measureCanvas: HTMLCanvasElement | null = null;
  function textWidth(text: string, font: string): number {
    if (measureCanvas === null) measureCanvas = document.createElement("canvas");
    const context = measureCanvas.getContext("2d");
    if (context === null) return text.length * 6.4;
    context.font = font;
    return context.measureText(text).width;
  }

  /**
   * `.widget-title` renders uppercase with `letter-spacing: 0.08em` (~0.72px per
   * character at 9px), which Canvas `measureText` does not include.
   */
  function titleWidth(title: string): number {
    return textWidth(title, TITLE_FONT) + Math.max(0, title.length - 1) * 0.75;
  }

  function lusiDeviceBadge(widget: LatticeWidgetDescriptor): string {
    const ch = widget.value?.channels?.["inference.lusi.active_device"]?.value;
    if (typeof ch === "string" && ch.trim().length > 0) return ch.trim().toUpperCase();
    return "";
  }

  function lusiHasTts(widget: LatticeWidgetDescriptor): boolean {
    return widget.value?.channels?.["inference.lusi.tts_ready"]?.value === true;
  }

  function lusiThroughputValue(widget: LatticeWidgetDescriptor): number | null {
    const ch = widget.value?.channels?.["inference.lusi.throughput_tps"]?.value;
    if (typeof ch === "number" && Number.isFinite(ch)) return ch;
    return primaryNumeric(widget);
  }

  function isTelemetryWidget(
    widget: LatticeWidgetDescriptor,
    kind: LatticeWidgetKind,
    mode: WidgetPresentation,
  ): boolean {
    return (
      kind === "info" &&
      mode !== "ticker" &&
      (widget.category === "hardware" || widget.id.startsWith("hardware."))
    );
  }

  function chipWidths(
    widget: LatticeWidgetDescriptor,
    kind: LatticeWidgetKind,
    mode: WidgetPresentation,
  ): { preferred: number; min: number } {
    const pref = preferenceFor(widget.id);
    const compact = compactLabel(widget);
    const title = widget.title.toUpperCase();

    // Hardware telemetry is a two-line instrument cell: caption label over a
    // tabular value. Stacking removes inline label/value duplication, so the
    // cluster stays compact while CPU/RAM/GPU/NPU share one hierarchy.
    if (isTelemetryWidget(widget, kind, mode)) {
      const value = telemetryLabel(widget);
      const text = Math.max(titleWidth(title), textWidth(value, CHIP_FONT));
      const minText = Math.max(titleWidth(title), textWidth(value, CHIP_FONT));
      let preferred = Math.ceil(text) + 24; // 8px inline padding each side + border + breathing
      let min = Math.ceil(minText) + 20;
      if (mode === "status") preferred += 9;
      if (mode === "sparkline") preferred += 34;
      if (typeof pref?.width === "number" && Number.isFinite(pref.width)) {
        preferred = Math.min(TELEMETRY_MAX_WIDTH, Math.max(24, Math.trunc(pref.width)));
      }
      preferred = Math.min(TELEMETRY_MAX_WIDTH, Math.max(TELEMETRY_MIN_WIDTH, preferred));
      return { preferred, min: Math.max(TELEMETRY_MIN_WIDTH - 4, Math.min(preferred, min)) };
    }

    if (isLusiWidget(widget)) {
      const full = widgetLabel(widget);
      const dev = lusiDeviceBadge(widget);
      const devWidth = dev ? textWidth(dev, TITLE_FONT) + 22 : 0;
      const voiceWidth = lusiHasVoicePe(widget) || lusiHasTts(widget) ? 16 : 0;
      const w = Math.max(
        118,
        Math.ceil(16 + titleWidth(title) + devWidth + voiceWidth + textWidth(full, CHIP_FONT) + 28),
      );
      return { preferred: w, min: Math.min(w, 128) };
    }

    const compactWidth = Math.ceil(
      titleWidth(title) +
        4 +
        textWidth(compact, CHIP_FONT) +
        (mode === "status" ? 9 : 0) +
        (mode === "sparkline" ? 34 : 0) +
        24,
    );
    if (kind === "info" && pref?.density === "tickered") {
      const width = typeof pref.width === "number" && Number.isFinite(pref.width)
        ? Math.min(480, Math.max(24, Math.trunc(pref.width)))
        : compactWidth;
      return { preferred: width, min: compactWidth };
    }
    if (kind === "cta") {
      const width = Math.max(
        CTA_MIN_WIDTH,
        Math.ceil(
          titleWidth(title) +
            4 +
            textWidth(compact, CHIP_FONT) +
            16 +
            24,
        ),
      );
      return { preferred: width, min: width };
    }
    const full = widgetLabel(widget);
    let preferred = Math.ceil(
      titleWidth(title) +
        4 +
        textWidth(full, CHIP_FONT) +
        (mode === "status" ? 9 : 0) +
        (mode === "sparkline" ? 34 : 0) +
        24,
    );
    if (mode === "ticker") {
      if (!tickerHasMessages(widget)) {
        // Silent/unavailable ticker (e.g. SIGNAL before a feed is populated):
        // render compactly with its title rather than reserving 260px for "—".
        return { preferred: compactWidth, min: compactWidth };
      }
      // A ticker message can be hundreds of characters; cap the viewport and
      // let the shared compositor scroll the whole text inside it.
      preferred = Math.min(preferred, TICKER_MAX_WIDTH);
    }
    if (typeof pref?.width === "number" && Number.isFinite(pref.width)) {
      preferred = Math.min(480, Math.max(24, Math.trunc(pref.width)));
    }
    preferred = Math.max(compactWidth, preferred);
    return { preferred, min: compactWidth };
  }

  const fit = $derived.by(() => {
    const entries = displayWidgets.map((widget) => {
      const kind = kindFor(widget);
      const mode = modeFor(widget);
      const widths = chipWidths(widget, kind, mode);
      return {
        id: widget.id,
        priority: widget.sizing.priority,
        minWidth: widths.min,
        preferredWidth: widths.preferred,
        collapsible: kind === "info",
        telemetry: isTelemetryWidget(widget, kind, mode),
      };
    });

    return fitLatticeHostRow(
      entries,
      available,
      overflowExpanded,
      ROW_GAP,
      OVERFLOW_CHIP_WIDTH,
    );
  });

  const hiddenTitles = $derived.by(() => {
    if (fit.hidden.length === 0) return [];
    const byId = new Map(displayWidgets.map((w) => [w.id, w.title]));
    return fit.hidden.map((id) => byId.get(id) ?? id);
  });

  const visible = $derived.by((): VisibleEntry[] => {
    const byId = new Map(displayWidgets.map((widget) => [widget.id, widget]));
    const out: VisibleEntry[] = [];
    for (const entry of fit.visible) {
      const widget = byId.get(entry.id);
      if (widget === undefined) continue;
      const kind = kindFor(widget);
      const mode = modeFor(widget);
      const telemetry = isTelemetryWidget(widget, kind, mode);
      out.push({
        widget,
        width: entry.width,
        kind,
        mode,
        label: telemetry ? telemetryLabel(widget) : chipLabel(widget),
        telemetry,
      });
    }
    return out;
  });

  /**
   * Contiguous hardware chips render as one graphite instrument rail: cells
   * share a frame and dividers instead of floating as separate boxes. Any
   * non-telemetry chip (LUSI, CTA, ticker) keeps its own inline chip.
   */
  const groups = $derived.by((): WidgetGroup[] => {
    const out: WidgetGroup[] = [];
    for (const entry of visible) {
      const last = out[out.length - 1];
      // Only hardware telemetry collapses into one framed cluster. Every other
      // chip stays a standalone direct child, so the row's 6px gap count and
      // the measured root width stay exact.
      if (entry.telemetry && last?.telemetry === true) {
        last.entries.push(entry);
      } else {
        out.push({ telemetry: entry.telemetry, entries: [entry] });
      }
    }
    return out;
  });

  const rowWidth = $derived.by(() => {
    const widths = fit.visible.map((entry) => entry.width);
    const chips = widths.reduce((sum, width) => sum + width, 0);
    const gaps = groups.length > 1 ? ROW_GAP * (groups.length - 1) : 0;
    const overflow =
      fit.hidden.length > 0 || overflowExpanded
        ? (chips > 0 ? ROW_GAP : 0) + OVERFLOW_CHIP_WIDTH
        : 0;
    return chips + gaps + overflow;
  });

  function toggleCollapsed(): void {
    void latticeWidgets.setCollapsed(!collapsed);
  }

  const iconUrl = $derived(latticeWidgets.lattice?.iconUrl ?? null);
  // The host publishes a STABLE icon URL across restarts, so an image that
  // failed while Lattice was offline would otherwise latch the 4-dot fallback
  // forever. Track availability and re-arm the image when the host returns.
  const latticeOnline = $derived(latticeWidgets.lattice?.available ?? false);
  const summaryWidget = $derived(
    latticeWidgets.snapshot?.widgets?.find((widget) => widget.id === "lattice.summary") ?? null,
  );
  const latticeTone = $derived.by(() => {
    const meta = latticeWidgets.lattice;
    if (meta === null || !meta.available) return "dim";
    if (meta.error !== null) return "warn";
    if (meta.stale) return "warn";
    if (summaryWidget !== null) {
      const tone = widgetTone(summaryWidget);
      if (tone === "bad" || tone === "warn") return tone;
    }
    return "ok";
  });
  const anchorTitle = $derived.by(() => {
    const meta = latticeWidgets.lattice;
    const base = $t("lattice.tooltip");
    if (meta === null) return base;
    if (!meta.available) return `${base} — ${$t("lattice.offline")}`;
    if (meta.stale) return `${base} — ${$t("lattice.stale")}`;
    const detail = summaryWidget?.value?.detail;
    return detail ? `${base} — ${detail}` : base;
  });

  function sparkPoints(widgetId: string): string {
    const values = history[widgetId] ?? [];
    if (values.length < 2) return "";
    let min = Infinity;
    let max = -Infinity;
    for (const value of values) {
      if (value < min) min = value;
      if (value > max) max = value;
    }
    const span = max - min || 1;
    const width = 30;
    const height = 12;
    const step = width / (values.length - 1);
    return values
      .map((value, index) => {
        const x = index * step;
        const y = height - ((value - min) / span) * height;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");
  }

  function registerTicker(node: HTMLElement) {
    const content = node.querySelector<HTMLElement>(".ticker-content");
    if (content === null) return;
    const handle = toolbarTicker.register(node, content);
    const pause = () => handle.setPaused(true);
    const resume = () => handle.setPaused(false);
    node.addEventListener("pointerenter", pause);
    node.addEventListener("pointerleave", resume);
    node.addEventListener("focusin", pause);
    node.addEventListener("focusout", resume);
    return () => {
      node.removeEventListener("pointerenter", pause);
      node.removeEventListener("pointerleave", resume);
      node.removeEventListener("focusin", pause);
      node.removeEventListener("focusout", resume);
      handle.unregister();
    };
  }

  function toggleDensity(widgetId: string): void {
    const pref = preferenceFor(widgetId);
    if (pref === undefined || pref.kind === "cta") return;
    const density = pref.density === "tickered" ? "full" : "tickered";
    void latticeWidgets.setProfile({
      ...latticeWidgets.profile,
      widgets: latticeWidgets.profile.widgets.map((entry) =>
        entry.widgetId === widgetId ? { ...entry, density } : entry,
      ),
    });
  }

  const latticeMenuEvent = `lattice-menu::${crypto.randomUUID()}`;
  const latticeAnchorMenuId = `lattice-anchor::${crypto.randomUUID()}`;

  function openSettingsAt(route: string): void {
    void invoke(SeelenCommand.TriggerWidget, {
      payload: {
        id: "@seelen/settings" as any,
        customArgs: { route },
      },
    });
  }

  $effect(() => {
    let unlisten: (() => void) | undefined;
    const lusiTabByKey: Record<string, LusiWidgetTab> = {
      "open-lusi-hud": "local",
      "open-lusi-local": "local",
      "open-lusi-enterprise": "enterprise",
      "open-lusi-voice": "voice",
      "open-lusi-voice-pe": "voice",
      "open-lusi-services": "services",
    };

    Widget.self.webview
      .listen(latticeMenuEvent, ({ payload }) => {
        const { key } = (payload ?? {}) as { key?: string };
        if (!key) return;
        const lusiTab = lusiTabByKey[key];
        if (key === "open-lattice") {
          openLattice();
        } else if (key.startsWith("open-target:")) {
          openLattice(key.slice("open-target:".length) || undefined);
        } else if (lusiTab) {
          void invoke(SeelenCommand.TriggerWidget, {
            payload: {
              id: "@seelen/lusi-widgets" as ResourceId,
              customArgs: lusiWidgetOpenArgs(lusiTab),
            },
          });
        } else if (key === "open-lusi-studio") {
          openSettingsAt("/agent");
        } else if (key === "open-toolbar-composer") {
          openSettingsAt("/platform");
        } else if (key === "toggle-collapse") {
          toggleCollapsed();
        } else if (key === "refresh-fabric") {
          void latticeWidgets.refresh();
        } else if (key.startsWith("density:")) {
          toggleDensity(key.slice("density:".length));
        } else if (key.startsWith("ticker:")) {
          const tickerMode = key.slice("ticker:".length) as "ticker" | "rotate" | "static";
          void latticeWidgets.setProfile({
            ...latticeWidgets.profile,
            tickerMode,
          });
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => unlisten?.();
  });

  function onChipClick(widget: LatticeWidgetDescriptor): void {
    const target = widget.actions[0]?.target;
    if (isLusiWidget(widget)) {
      void invoke(SeelenCommand.TriggerWidget, {
        payload: {
          id: "@seelen/lusi-widgets" as ResourceId,
          customArgs: lusiWidgetClickArgs("local"),
        },
      });
      return;
    }
    latticeWidgets.openDashboard(target ?? widget.moduleId ?? undefined);
  }

  function openAnchorContextMenu(e: MouseEvent): void {
    e.preventDefault();
    e.stopPropagation();
    const alignY =
      settingsState.position === FancyToolbarSide.Bottom ? Alignment.End : Alignment.Start;
    const mode = latticeWidgets.profile.tickerMode;
    const items: ContextMenuItem[] = [
      {
        type: "Item",
        key: "open-lattice",
        label: $t("lattice.open_dashboard"),
        icon: "PiCirclesFourBold",
        callbackEvent: latticeMenuEvent,
      },
      {
        type: "Item",
        key: "toggle-collapse",
        label: collapsed ? $t("lattice.expand") : $t("lattice.collapse"),
        icon: collapsed ? "TbChevronLeft" : "TbChevronRight",
        callbackEvent: latticeMenuEvent,
      },
      { type: "Separator" },
      {
        type: "Item",
        key: "ticker:ticker",
        label: $t("lattice.ticker_all"),
        checked: mode === "ticker" || mode === "adaptive",
        callbackEvent: latticeMenuEvent,
      },
      {
        type: "Item",
        key: "ticker:rotate",
        label: $t("lattice.ticker_rotate"),
        checked: mode === "rotate",
        callbackEvent: latticeMenuEvent,
      },
      {
        type: "Item",
        key: "ticker:static",
        label: $t("lattice.ticker_static"),
        checked: mode === "static",
        callbackEvent: latticeMenuEvent,
      },
      { type: "Separator" },
      {
        type: "Item",
        key: "refresh-fabric",
        label: $t("lattice.refresh"),
        icon: "TbRefresh",
        callbackEvent: latticeMenuEvent,
      },
      {
        type: "Item",
        key: "open-toolbar-composer",
        label: $t("lattice.configure_widgets"),
        icon: "TbSettings",
        callbackEvent: latticeMenuEvent,
      },
    ];
    const menu: ContextMenu = { identifier: latticeAnchorMenuId, items };
    void invoke(SeelenCommand.TriggerContextMenu, {
      menu: { ...menu, alignX: Alignment.Center, alignY },
      forwardTo: null,
    });
  }

  function openChipContextMenu(e: MouseEvent, widget: LatticeWidgetDescriptor): void {
    e.preventDefault();
    e.stopPropagation();
    const alignY =
      settingsState.position === FancyToolbarSide.Bottom ? Alignment.End : Alignment.Start;
    const target = widget.actions[0]?.target ?? widget.moduleId ?? "";
    const lusi = isLusiWidget(widget);
    const items: ContextMenuItem[] = [];

    if (lusi) {
      for (const entry of lusiWidgetHudMenuEntries(widget)) {
        items.push({
          type: "Item",
          key: entry.key,
          label: entry.label,
          icon: entry.icon,
          callbackEvent: latticeMenuEvent,
        });
      }
      items.push(
        {
          type: "Item",
          key: "open-lusi-studio",
          label: $t("lattice.open_lusi_studio"),
          icon: "PiCpuBold",
          callbackEvent: latticeMenuEvent,
        },
        {
          type: "Item",
          key: `open-target:${target}`,
          label: $t("lattice.open_lusi_dashboard"),
          icon: "PiCirclesFourBold",
          callbackEvent: latticeMenuEvent,
        },
      );
    } else {
      items.push({
        type: "Item",
        key: `open-target:${target}`,
        label: $t("lattice.open_dashboard"),
        icon: "PiCirclesFourBold",
        callbackEvent: latticeMenuEvent,
      });
    }

    if (kindFor(widget) !== "cta") {
      items.push(
        { type: "Separator" },
        {
          type: "Item",
          key: `density:${widget.id}`,
          label: $t("lattice.toggle_density"),
          icon: "TbArrowsHorizontal",
          callbackEvent: latticeMenuEvent,
        },
      );
    }

    items.push(
      { type: "Separator" },
      {
        type: "Item",
        key: "open-toolbar-composer",
        label: $t("lattice.configure_widgets"),
        icon: "TbSettings",
        callbackEvent: latticeMenuEvent,
      },
    );

    const menu: ContextMenu = { identifier: `lattice-chip::${widget.id}`, items };
    void invoke(SeelenCommand.TriggerContextMenu, {
      menu: { ...menu, alignX: Alignment.Center, alignY },
      forwardTo: null,
    });
  }

  function openLattice(target?: string): void {
    latticeWidgets.openDashboard(target);
  }

  /**
   * Measure the full available space across the toolbar (`bar.clientWidth` minus
   * all non-Lattice items in left/center/right and bar/group padding/gaps).
   * Because `item`'s own width is excluded from the subtraction, hiding or
   * revealing chips never feeds back into the budget.
   */
  function isFlowElement(el: Element): boolean {
    const pos = getComputedStyle(el).position;
    return pos !== "absolute" && pos !== "fixed";
  }

  function groupIntrinsicWidth(el: Element, skipItem?: Element): { width: number; count: number } {
    let width = 0;
    let count = 0;
    for (const child of Array.from(el.children)) {
      if (child === skipItem || !isFlowElement(child)) continue;
      width += (child as HTMLElement).getBoundingClientRect().width;
      count += 1;
    }
    const style = getComputedStyle(el);
    const pad =
      (Number.parseFloat(style.paddingLeft) || 0) +
      (Number.parseFloat(style.paddingRight) || 0);
    const gap = Number.parseFloat(style.columnGap || style.gap || "0") || 0;
    const gaps = count > 1 ? gap * (count - 1) : 0;
    return { width: width + pad + gaps, count };
  }

  function measureBudget(): void {
    const item = root?.parentElement;
    const group = item?.parentElement;
    const bar = group?.parentElement;
    if (!item || !group) {
      available = Math.max(0, (root?.clientWidth ?? 0) - RESERVED_WIDTH);
      return;
    }
    const itemStyle = getComputedStyle(item);
    const padding =
      (Number.parseFloat(itemStyle.paddingLeft) || 0) +
      (Number.parseFloat(itemStyle.paddingRight) || 0);

    if (bar && bar.clientWidth > 0) {
      const barStyle = getComputedStyle(bar);
      const barPad =
        (Number.parseFloat(barStyle.paddingLeft) || 0) +
        (Number.parseFloat(barStyle.paddingRight) || 0);
      const barGap = Number.parseFloat(barStyle.columnGap || barStyle.gap || "0") || 0;
      const flowSlots = Array.from(bar.children).filter(isFlowElement);
      let usedWidth = barPad + Math.max(0, flowSlots.length - 1) * barGap;
      for (const slot of flowSlots) {
        if (slot === group) {
          const own = groupIntrinsicWidth(slot, item);
          const slotStyle = getComputedStyle(slot);
          const slotGap = Number.parseFloat(slotStyle.columnGap || slotStyle.gap || "0") || 0;
          usedWidth += own.width + (own.count > 0 ? slotGap : 0);
        } else {
          usedWidth += groupIntrinsicWidth(slot).width;
        }
      }
      const itemBudget = bar.clientWidth - usedWidth - padding;
      available = Math.max(0, Math.floor(itemBudget - RESERVED_WIDTH));
      return;
    }

    const own = groupIntrinsicWidth(group, item);
    const groupStyle = getComputedStyle(group);
    const gap = Number.parseFloat(groupStyle.columnGap || groupStyle.gap || "0") || 0;
    const itemBudget = group.clientWidth - own.width - (own.count > 0 ? gap : 0) - padding;
    available = Math.max(0, Math.floor(itemBudget - RESERVED_WIDTH));
  }

  onMount(() => {
    void latticeWidgets.init();
    const item = root?.parentElement ?? null;
    const group = item?.parentElement ?? null;
    const bar = group?.parentElement ?? null;
    let measureFrame = 0;
    const scheduleMeasureBudget = () => {
      if (measureFrame !== 0) return;
      measureFrame = requestAnimationFrame(() => {
        measureFrame = 0;
        measureBudget();
      });
    };
    const observer = new ResizeObserver(() => scheduleMeasureBudget());
    const observed = new Set<Element>();
    const observeChildren = () => {
      const containers = bar ? Array.from(bar.children) : group ? [group] : [];
      for (const container of containers) {
        if (!observed.has(container)) {
          observer.observe(container);
          observed.add(container);
        }
        for (const child of Array.from(container.children)) {
          if (child === item || observed.has(child)) continue;
          observer.observe(child);
          observed.add(child);
        }
      }
    };
    if (bar !== null) observer.observe(bar);
    else if (group !== null) observer.observe(group);
    observeChildren();
    const mutation = new MutationObserver(() => {
      observeChildren();
      scheduleMeasureBudget();
    });
    if (bar !== null) {
      mutation.observe(bar, { childList: true, subtree: true });
    } else if (group !== null) {
      mutation.observe(group, { childList: true, subtree: false });
    }
    scheduleMeasureBudget();
    const retry250 = setTimeout(() => scheduleMeasureBudget(), 250);
    const retry1000 = setTimeout(() => scheduleMeasureBudget(), 1000);
    return () => {
      cancelAnimationFrame(measureFrame);
      observer.disconnect();
      mutation.disconnect();
      clearTimeout(retry250);
      clearTimeout(retry1000);
    };
  });

  $effect(() => {
    // Always request every widget enabled in Settings (not just those already
    // in cold-boot `merged`) so late-arriving Lattice/NPU/LUSI providers hydrate
    // automatically after restart.
    const enabledIds = latticeWidgets.profile.widgets
      .filter((pref) => pref.visible)
      .map((pref) => pref.widgetId);
    const ids = enabledIds.length > 0 ? enabledIds : merged.map((widget) => widget.id);
    latticeWidgets.setVisibleIds(ids);
  });

  $effect(() => {
    // Re-measure available toolbar budget when widgets hydrate after restart so
    // newly loaded NPU/LUSI/MEM chips are never clipped behind a stale narrow width.
    void merged.length;
    if (root !== undefined) {
      measureBudget();
    }
  });

  let iconRetryTimer: ReturnType<typeof setTimeout> | null = null;

  function retryIconLater(): void {
    iconFailed = true;
    if (!latticeOnline || iconRetryTimer !== null) return;
    // A transient load failure while the host is healthy gets one retry; an
    // offline host does not spin (the availability effect re-arms it).
    iconRetryTimer = setTimeout(() => {
      iconRetryTimer = null;
      iconFailed = false;
    }, 5000);
  }

  $effect(() => {
    // Re-arm on a new icon URL OR when the host comes back online.
    void iconUrl;
    void latticeOnline;
    iconFailed = false;
    return () => {
      if (iconRetryTimer !== null) {
        clearTimeout(iconRetryTimer);
        iconRetryTimer = null;
      }
    };
  });

  $effect(() => {
    // Re-measure available toolbar space immediately and after the 220ms fold
    // animation settles so expanding/collapsing always preserves exact layout & position.
    void collapsed;
    void overflowExpanded;
    measureBudget();
    const settled = setTimeout(() => measureBudget(), 240);
    return () => clearTimeout(settled);
  });

  $effect(() => {
    if (root === undefined) return;
    // Anchor + fold chevron are always visible. The chip row folds to zero
    // width, so the host itself shrinks and the toolbar reflows around it.
    const clampedRow =
      available > 0 && overflowExpanded ? Math.min(rowWidth, available) : rowWidth;
    const width = RESERVED_WIDTH + (collapsed ? 0 : clampedRow);
    root.style.width = `${Math.max(RESERVED_WIDTH, width)}px`;
  });

  $effect(() => {
    if (!rotateMode || merged.length === 0) {
      rotateIndex = 0;
      return;
    }
    const timer = setInterval(() => {
      rotateIndex = (rotateIndex + 1) % Math.max(1, merged.length);
    }, 6_000);
    return () => clearInterval(timer);
  });

  $effect(() => {
    let changed = false;
    const next: Record<string, number[]> = { ...history };
    for (const widget of merged) {
      const value = primaryNumeric(widget);
      if (value === null) continue;
      const prior = next[widget.id] ?? [];
      if (prior.length === 0 || prior[prior.length - 1] !== value) {
        next[widget.id] = [...prior, value].slice(-MAX_HISTORY);
        changed = true;
      }
    }
    if (changed) history = next;
  });
</script>

<div
  class="lattice-host"
  bind:this={root}
  data-source={latticeWidgets.snapshot?.source ?? "idle"}
  data-collapsed={collapsed ? "true" : "false"}
  oncontextmenu={openAnchorContextMenu}
  role="group"
>
  <button
    type="button"
    class="lattice-anchor"
    title={anchorTitle}
    aria-label={anchorTitle}
    onclick={() => openLattice()}
    oncontextmenu={openAnchorContextMenu}
  >
    {#if iconUrl !== null && !iconFailed}
      <img
        class="lattice-icon"
        src={iconUrl}
        alt=""
        draggable="false"
        onerror={retryIconLater}
      />
    {:else}
      <span class="lattice-glyph" aria-hidden="true"><i></i><i></i><i></i><i></i></span>
    {/if}
    <span class="lattice-status" data-tone={latticeTone} aria-hidden="true"></span>
  </button>

  <div
    class="lattice-row"
    style:width={collapsed ? "0px" : `${rowWidth}px`}
    aria-hidden={collapsed ? "true" : undefined}
    inert={collapsed ? true : undefined}
  >
    {#snippet chip(entry: VisibleEntry, stacked: boolean)}
      {@const widget = entry.widget}
      <button
        type="button"
        class="widget-chip"
        data-tone={widgetTone(widget)}
        data-kind={entry.kind}
        data-density={preferenceFor(widget.id)?.density ?? "full"}
        data-presentation={entry.mode}
        data-layout={stacked ? "telemetry" : "inline"}
        data-state={widget.value?.state ?? "unknown"}
        style={`width: ${entry.width}px`}
        title={widgetTitle(widget)}
        onclick={() => onChipClick(widget)}
        oncontextmenu={(e) => openChipContextMenu(e, widget)}
      >
        {#if entry.kind === "cta"}
          <span class="cta-label">{widget.title}</span>
          <span class="cta-value">{entry.label}</span>
          <span class="cta-glyph" aria-hidden="true">↗</span>
        {:else if isLusiWidget(widget)}
          {@const dev = lusiDeviceBadge(widget)}
          {@const tpsVal = lusiThroughputValue(widget)}
          {@const hasVoice = lusiHasVoicePe(widget)}
          {@const hasTts = lusiHasTts(widget)}
          <span class="lusi-orb" data-active={(tpsVal ?? 0) > 0} aria-hidden="true">
            <svg viewBox="0 0 16 16" width="13" height="13">
              <defs>
                <linearGradient id="lusi-orb-grad" x1="0%" y1="0%" x2="100%" y2="100%">
                  <stop offset="0%" stop-color="#22d3ee" />
                  <stop offset="52%" stop-color="#818cf8" />
                  <stop offset="100%" stop-color="#f0c93a" />
                </linearGradient>
              </defs>
              <path
                fill="url(#lusi-orb-grad)"
                d="M8 1.2 9.7 5.7 14.2 7.4 9.7 9.1 8 13.6 6.3 9.1 1.8 7.4 6.3 5.7Z"
              />
              <circle cx="13.1" cy="2.9" r="1.1" fill="#34d399" />
            </svg>
          </span>
          <span class="widget-title lusi-title">{widget.title}</span>
          {#if dev}
            <span class="lusi-dev-pill" data-dev={dev}>
              <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
                <rect x="2.5" y="2.5" width="7" height="7" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.2" />
                <rect x="4.6" y="4.6" width="2.8" height="2.8" rx="0.5" fill="currentColor" />
              </svg>
              <span>{dev}</span>
            </span>
          {/if}
          {#if hasVoice || hasTts}
            <span class="lusi-voice-badge" title={hasVoice ? "Voice PE & TTS live" : "Supertonic TTS ready"} aria-hidden="true">
              <svg viewBox="0 0 14 14" width="11" height="11">
                <rect x="1.5" y="5" width="1.8" height="4" rx="0.9" fill="#f472b6" />
                <rect x="4.5" y="2.5" width="1.8" height="9" rx="0.9" fill="#c084fc" />
                <rect x="7.5" y="3.8" width="1.8" height="6.4" rx="0.9" fill="#38bdf8" />
                <rect x="10.5" y="5.2" width="1.8" height="3.6" rx="0.9" fill="#34d399" />
              </svg>
            </span>
          {/if}
          <span class="lusi-tps-pill" data-hot={(tpsVal ?? 0) > 0}>{entry.label}</span>
        {:else if entry.mode === "ticker"}
          {#if tickerHasMessages(widget)}
            <span
              class="ticker-viewport"
              data-ticker="hold"
              data-ticker-id={widget.id}
              {@attach registerTicker}
            >
              <span class="ticker-content">{tickerText(widget)}</span>
            </span>
          {:else}
            <span class="state-dot" data-tone={widgetTone(widget)} aria-hidden="true"></span>
            <span class="widget-title">{widget.title}</span>
            <span class="widget-label">{telemetryLabel(widget)}</span>
          {/if}
        {:else if stacked}
          <span class="telemetry-top">
            <span class="telemetry-icon" data-widget-id={widget.id} aria-hidden="true">
              {#if widget.id === "hardware.cpu"}
                <svg viewBox="0 0 12 12" width="9" height="9"><rect x="2.5" y="2.5" width="7" height="7" rx="1.4" fill="none" stroke="#38bdf8" stroke-width="1.3"/><rect x="4.6" y="4.6" width="2.8" height="2.8" fill="#38bdf8"/></svg>
              {:else if widget.id === "hardware.memory"}
                <svg viewBox="0 0 12 12" width="9" height="9"><rect x="1.5" y="3.2" width="9" height="5.2" rx="1" fill="none" stroke="#a78bfa" stroke-width="1.3"/><line x1="4" y1="5" x2="4" y2="7" stroke="#a78bfa" stroke-width="1.2"/><line x1="6" y1="5" x2="6" y2="7" stroke="#a78bfa" stroke-width="1.2"/><line x1="8" y1="5" x2="8" y2="7" stroke="#a78bfa" stroke-width="1.2"/></svg>
              {:else if widget.id === "hardware.npu"}
                <svg viewBox="0 0 12 12" width="9" height="9"><path fill="#34d399" d="M6 1 7.4 4.6 11 6 7.4 7.4 6 11 4.6 7.4 1 6 4.6 4.6Z"/></svg>
              {:else if widget.id.startsWith("hardware.gpu")}
                <svg viewBox="0 0 12 12" width="9" height="9"><polygon points="6,1.2 10.6,3.8 10.6,8.2 6,10.8 1.4,8.2 1.4,3.8" fill="none" stroke="#f0c93a" stroke-width="1.3"/><circle cx="6" cy="6" r="1.6" fill="#f0c93a"/></svg>
              {:else if entry.mode === "status"}
                <span class="state-dot" data-tone={widgetTone(widget)} aria-hidden="true"></span>
              {/if}
            </span>
            <span class="widget-title">{widget.title}</span>
          </span>
          <span class="widget-label">{entry.label}</span>
          {#if entry.mode === "sparkline"}
            <svg
              class="spark telemetry-spark"
              viewBox="0 0 30 12"
              preserveAspectRatio="none"
              aria-hidden="true"
            >
              <polyline points={sparkPoints(widget.id)} />
            </svg>
          {/if}
        {:else if entry.mode === "status"}
          <span class="state-dot" data-tone={widgetTone(widget)} aria-hidden="true"></span>
          <span
            class="ticker-viewport"
            data-ticker="hold"
            data-ticker-id={widget.id}
            {@attach registerTicker}
          >
            <span class="ticker-content">
              <span class="widget-title">{widget.title}</span>
              <span class="widget-label">{entry.label}</span>
            </span>
          </span>
        {:else if entry.mode === "sparkline"}
          <span
            class="ticker-viewport"
            data-ticker="hold"
            data-ticker-id={widget.id}
            {@attach registerTicker}
          >
            <span class="ticker-content">
              <span class="widget-title">{widget.title}</span>
              <span class="widget-label">{entry.label}</span>
            </span>
          </span>
          <svg class="spark" viewBox="0 0 30 12" preserveAspectRatio="none" aria-hidden="true">
            <polyline points={sparkPoints(widget.id)} />
          </svg>
        {:else}
          <span
            class="ticker-viewport"
            data-ticker="hold"
            data-ticker-id={widget.id}
            {@attach registerTicker}
          >
            <span class="ticker-content">
              <span class="widget-title">{widget.title}</span>
              <span class="widget-label">{entry.label}</span>
            </span>
          </span>
        {/if}
      </button>
    {/snippet}

    {#each groups as group, index (group.entries[0]?.widget.id ?? index)}
      {#if group.telemetry}
        <div class="telemetry-cluster">
          {#each group.entries as entry (entry.widget.id)}
            {@render chip(entry, true)}
          {/each}
        </div>
      {:else}
        {#each group.entries as entry (entry.widget.id)}
          {@render chip(entry, false)}
        {/each}
      {/if}
    {/each}
    {#if fit.hidden.length > 0}
      <button
        type="button"
        class="widget-chip lattice-overflow-chip"
        style={`width: ${OVERFLOW_CHIP_WIDTH}px`}
        title={`Expand ${fit.hidden.length} more: ${hiddenTitles.join(", ")}`}
        onclick={(e) => {
          e.stopPropagation();
          void latticeWidgets.setOverflowExpanded(true);
        }}
      >
        +{fit.hidden.length}
      </button>
    {:else if overflowExpanded}
      <button
        type="button"
        class="widget-chip lattice-overflow-chip"
        style={`width: ${OVERFLOW_CHIP_WIDTH}px`}
        title="Collapse expanded Lattice widgets"
        onclick={(e) => {
          e.stopPropagation();
          void latticeWidgets.setOverflowExpanded(false);
        }}
      >
        ‹
      </button>
    {/if}
  </div>

  <button
    type="button"
    class="lattice-fold"
    title={collapsed ? $t("lattice.expand") : $t("lattice.collapse")}
    aria-label={collapsed ? $t("lattice.expand") : $t("lattice.collapse")}
    aria-expanded={!collapsed}
    onclick={toggleCollapsed}
  >
    <svg viewBox="0 0 10 10" aria-hidden="true">
      <path d="M6.2 1.5 2.7 5l3.5 3.5" />
    </svg>
  </button>
</div>

<style>
  .lattice-host {
    display: flex;
    align-items: center;
    gap: 6px;
    box-sizing: border-box;
    min-width: 0;
    height: 100%;
    padding: 0;
    overflow: hidden;
    color: inherit;
    transition: width 220ms cubic-bezier(0.22, 0.9, 0.2, 1);
  }

  .lattice-anchor {
    position: relative;
    display: grid;
    place-items: center;
    flex: 0 0 24px;
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: transparent;
    color: inherit;
    cursor: pointer;
  }

  .lattice-anchor:hover {
    background: color-mix(in srgb, currentColor 10%, transparent);
  }

  .lattice-anchor:focus-visible {
    background: color-mix(in srgb, currentColor 10%, transparent);
    outline: 1px solid var(--nai-shell-yellow, #ebc201);
    outline-offset: 1px;
  }

  .lattice-icon {
    width: 20px;
    height: 20px;
    object-fit: contain;
    image-rendering: auto;
  }

  .lattice-glyph {
    display: grid;
    grid-template-columns: repeat(2, 6px);
    grid-template-rows: repeat(2, 6px);
    gap: 2px;
    transform: rotate(-6deg);
  }

  .lattice-glyph i {
    display: block;
    width: 6px;
    height: 6px;
    background: currentColor;
    opacity: 0.9;
  }

  .lattice-glyph i:nth-child(2) {
    opacity: 0.55;
  }

  .lattice-glyph i:nth-child(3) {
    opacity: 0.7;
  }

  .lattice-glyph i:nth-child(4) {
    opacity: 0.4;
  }

  .lattice-status {
    position: absolute;
    right: 1px;
    bottom: 1px;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--color-gray-500, #7d8b8b);
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.45);
  }

  .lattice-status[data-tone='ok'] {
    background: var(--color-green-400, #5dd39e);
  }

  .lattice-status[data-tone='warn'] {
    background: var(--color-yellow-400, #feeb80);
  }

  .lattice-status[data-tone='bad'] {
    background: var(--color-red-400, #ef5368);
  }

  .lattice-status[data-tone='dim'] {
    background: var(--color-gray-500, #7d8b8b);
  }

  .lattice-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 0 1 auto;
    min-width: 0;
    height: 100%;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
    transform-origin: left center;
    transition:
      width 220ms cubic-bezier(0.22, 0.9, 0.2, 1),
      opacity 160ms ease,
      transform 220ms cubic-bezier(0.22, 0.9, 0.2, 1);
  }

  .lattice-row::-webkit-scrollbar {
    display: none;
  }

  .lattice-host[data-collapsed='true'] .lattice-row {
    opacity: 0;
    transform: translateX(-8px);
    pointer-events: none;
  }

  .lattice-fold {
    display: grid;
    place-items: center;
    flex: 0 0 18px;
    width: 18px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: transparent;
    color: var(--nai-shell-ink-muted, #9aa5b6);
    cursor: pointer;
  }

  .lattice-fold:hover {
    color: var(--nai-shell-ink, #e8edf5);
    background: color-mix(in srgb, currentColor 10%, transparent);
  }

  .lattice-fold:focus-visible {
    color: var(--nai-shell-ink, #e8edf5);
    outline: 1px solid var(--nai-shell-yellow, #ebc201);
    outline-offset: 1px;
  }

  .lattice-fold svg {
    width: 10px;
    height: 10px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linecap: round;
    stroke-linejoin: round;
    transition: transform 200ms cubic-bezier(0.22, 0.9, 0.2, 1);
  }

  .lattice-host[data-collapsed='true'] .lattice-fold svg {
    transform: rotate(180deg);
  }

  /* One shared graphite rail for contiguous hardware metrics. Cells sit flush
     (no gap), divided by a champagne-metal hairline; the whole rail carries the
     same inner highlight and shade as the dock's graphite containers. */
  .telemetry-cluster {
    display: inline-flex;
    align-items: stretch;
    flex: 0 0 auto;
    height: 22px;
    min-width: 0;
    overflow: hidden;
    color: var(--nai-shell-ink, #e8edf5);
    background-color: color-mix(in srgb, var(--nai-shell-graphite, #11151c) 88%, transparent);
    background-image: linear-gradient(
      180deg,
      color-mix(in srgb, var(--nai-shell-anthracite, #252a32) 88%, transparent) 0%,
      color-mix(in srgb, var(--nai-shell-graphite, #11151c) 94%, transparent) 100%
    );
    box-shadow:
      inset 0 0 0 1px var(--nai-shell-metal-soft, rgba(212, 190, 138, 0.16)),
      inset 0 1px 0 var(--nai-shell-inner-highlight, rgba(255, 255, 255, 0.09)),
      inset 0 -1px 0 rgba(0, 0, 0, 0.52),
      0 1px 2px rgba(0, 0, 0, 0.32);
  }

  .telemetry-cluster .widget-chip {
    position: relative;
    flex-direction: column;
    align-items: flex-start;
    justify-content: center;
    gap: 1px;
    height: 100%;
    padding: 0 8px;
    border: 0;
    border-radius: 0;
    background: transparent;
    box-shadow: none;
    color: inherit;
  }

  .telemetry-cluster .widget-chip + .widget-chip {
    box-shadow: inset 1px 0 0 var(--nai-shell-metal-soft, rgba(212, 190, 138, 0.16));
  }

  .telemetry-cluster .widget-chip:hover {
    border-color: transparent;
    background: color-mix(in srgb, var(--nai-shell-metal, #d4be8a) 8%, transparent);
  }

  .telemetry-cluster .widget-chip:focus-visible {
    border-color: transparent;
    background: color-mix(in srgb, var(--nai-shell-metal, #d4be8a) 10%, transparent);
    outline: 1px solid var(--nai-shell-yellow, #ebc201);
    outline-offset: -2px;
  }

  .telemetry-cluster .widget-title {
    font: var(--nai-type-shell-label, 600 9px/1 "Segoe UI", sans-serif);
    letter-spacing: var(--nai-tracking-caps, 0.08em);
    text-transform: uppercase;
    color: var(--nai-shell-ink-muted, #9aa5b6);
    opacity: 1;
  }

  .telemetry-cluster .widget-label {
    width: 100%;
    font: var(--nai-type-shell-value, 600 12px/1 "Segoe UI", sans-serif);
    font-variant-numeric: tabular-nums;
    line-height: 1;
    letter-spacing: 0.01em;
    color: var(--nai-shell-ink, #e8edf5);
    text-overflow: ellipsis;
  }

  .telemetry-cluster .widget-chip[data-tone='warn'] .widget-label {
    color: var(--nai-shell-yellow, #ebc201);
  }

  .telemetry-cluster .widget-chip[data-tone='bad'] .widget-label {
    color: var(--color-red-400, #ef5368);
  }

  .telemetry-cluster .widget-chip[data-state='unavailable'] .widget-label,
  .telemetry-cluster .widget-chip[data-state='error'] .widget-label {
    color: var(--nai-shell-ink-muted, #9aa5b6);
  }

  .telemetry-top {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    max-width: 100%;
  }

  .telemetry-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: 0 0 auto;
  }

  .lusi-orb {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: 0 0 auto;
    filter: drop-shadow(0 0 4px rgba(56, 189, 248, 0.45));
  }

  .lusi-orb[data-active='true'] {
    filter: drop-shadow(0 0 6px rgba(240, 201, 58, 0.72));
  }

  .lusi-title {
    color: var(--nai-shell-ink, #f4f1ea);
    font-weight: 700;
  }

  .lusi-dev-pill {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 5px;
    border-radius: 999px;
    font: 700 9px/1 "72", "SAP 72", "Segoe UI", sans-serif;
    letter-spacing: 0.04em;
    color: #38bdf8;
    background: rgba(56, 189, 248, 0.14);
    border: 1px solid rgba(56, 189, 248, 0.34);
  }

  .lusi-dev-pill[data-dev='NPU'] {
    color: #34d399;
    background: rgba(52, 211, 153, 0.14);
    border-color: rgba(52, 211, 153, 0.34);
  }

  .lusi-dev-pill[data-dev='CPU'] {
    color: #fbbf24;
    background: rgba(251, 191, 36, 0.14);
    border-color: rgba(251, 191, 36, 0.34);
  }

  .lusi-voice-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: 0 0 auto;
  }

  .lusi-tps-pill {
    font: 650 11px/1 "72", "SAP 72", "Segoe UI Variable Text", "Segoe UI", sans-serif;
    font-variant-numeric: tabular-nums;
    color: #7dd3fc;
    letter-spacing: 0.01em;
  }

  .lusi-tps-pill[data-hot='true'] {
    color: #f0c93a;
  }

  .telemetry-spark {
    position: absolute;
    right: 6px;
    bottom: 3px;
    width: 24px;
    height: 9px;
    opacity: 0.55;
  }

  .widget-chip {
    flex: 0 0 auto;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    box-sizing: border-box;
    min-width: 0;
    height: 22px;
    padding: 0 7px;
    border: 1px solid color-mix(in srgb, currentColor 14%, transparent);
    border-radius: 0;
    background: color-mix(in srgb, currentColor 5%, transparent);
    color: inherit;
    font: var(--nai-type-shell-value, 600 12px/1 "Segoe UI", sans-serif);
    line-height: 1;
    white-space: nowrap;
    overflow: hidden;
    cursor: pointer;
  }

  .widget-chip:hover {
    border-color: color-mix(in srgb, currentColor 34%, transparent);
    background: color-mix(in srgb, currentColor 10%, transparent);
  }

  .widget-chip:focus-visible {
    border-color: color-mix(in srgb, currentColor 40%, transparent);
    background: color-mix(in srgb, currentColor 10%, transparent);
    outline: 1px solid var(--nai-shell-yellow, #ebc201);
    outline-offset: 1px;
  }

  .widget-chip[data-state='unavailable'],
  .widget-chip[data-state='error'] {
    opacity: 0.55;
  }

  .widget-chip[data-tone='warn'] {
    border-color: color-mix(in srgb, var(--color-yellow-400, #feeb80) 42%, transparent);
  }

  .widget-chip[data-tone='bad'] {
    border-color: color-mix(in srgb, var(--color-red-400, #ef5368) 48%, transparent);
  }

  .widget-chip[data-kind='cta'] {
    border-color: color-mix(in srgb, var(--color-blue-400, #60a5fa) 55%, transparent);
    background: color-mix(in srgb, var(--color-blue-400, #60a5fa) 12%, transparent);
  }

  .widget-title {
    flex: 0 0 auto;
    font: var(--nai-type-shell-label, 600 9px/1 "Segoe UI", sans-serif);
    letter-spacing: var(--nai-tracking-caps, 0.08em);
    text-transform: uppercase;
    color: color-mix(in srgb, currentColor 72%, transparent);
  }

  .widget-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    font: var(--nai-type-shell-value, 600 12px/1 "Segoe UI", sans-serif);
    font-variant-numeric: tabular-nums;
  }

  .state-dot {
    flex: 0 0 5px;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--color-gray-500, #7d8b8b);
  }

  .state-dot[data-tone='ok'] {
    background: var(--color-green-400, #5dd39e);
  }

  .state-dot[data-tone='warn'] {
    background: var(--color-yellow-400, #feeb80);
  }

  .state-dot[data-tone='bad'] {
    background: var(--color-red-400, #ef5368);
  }

  .spark {
    flex: 0 0 30px;
    width: 30px;
    height: 12px;
    overflow: visible;
  }

  .spark polyline {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.2;
    opacity: 0.7;
    vector-effect: non-scaling-stroke;
  }

  .cta-label {
    flex: 0 0 auto;
    font: var(--nai-type-shell-label, 600 9px/1 "Segoe UI", sans-serif);
    letter-spacing: var(--nai-tracking-caps, 0.08em);
    text-transform: uppercase;
    color: color-mix(in srgb, currentColor 82%, transparent);
  }

  .cta-value {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    font-variant-numeric: tabular-nums;
  }

  .cta-glyph {
    flex: 0 0 auto;
    font-size: 11px;
    opacity: 0.8;
  }

  .lattice-overflow-chip {
    justify-content: center;
    padding: 0 4px;
    font-variant-numeric: tabular-nums;
    color: var(--nai-shell-ink-muted, #9aa5b6);
  }

  .ticker-viewport {
    display: block;
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    position: relative;
  }

  .ticker-content {
    display: inline-flex;
    align-items: baseline;
    gap: 4px;
    min-width: max-content;
    white-space: nowrap;
    will-change: transform;
  }

  :global(.ticker-viewport[data-ticker='static']) .ticker-content,
  :global(.ticker-viewport[data-ticker='reduced']) .ticker-content,
  :global(.ticker-viewport[data-ticker='off']) .ticker-content {
    min-width: 0;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  @media (prefers-reduced-motion: reduce) {
    .ticker-content {
      will-change: auto;
    }

    .lattice-host,
    .lattice-row,
    .lattice-fold svg {
      transition: none;
    }
  }
</style>
