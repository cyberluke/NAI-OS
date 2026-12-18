import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
import { Alert, Button, Input, InputNumber, Select, Skeleton, Switch, Tag } from "antd";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import cs from "./ToolbarWidgetsComposer.module.css";

const asArray = <T,>(value: unknown): T[] => (Array.isArray(value) ? (value as T[]) : []);

interface WidgetSizing {
  minWidth: number;
  preferredWidth: number;
  priority: number;
  collapsible: boolean;
}

interface WidgetValue {
  state: string;
  sampledAt: number;
  source: string;
  label: string;
  detail?: string;
  messages?: string[];
}

interface WidgetTicker {
  source: string;
  select: string;
  fields: string[];
  template: string;
  maxItems: number;
  maxChars: number;
  refreshMs: number;
  staleAfterMs: number;
}

interface WidgetAction {
  id: string;
  label: string;
  kind: "open-dashboard" | "open-module";
  target: string;
}

interface WidgetDescriptor {
  id: string;
  provider: string;
  title: string;
  description: string;
  category: string;
  presentation: string[];
  channels: string[];
  primaryChannel: string;
  sizing: WidgetSizing;
  source: string;
  moduleId?: string;
  moduleType?: string;
  ticker?: WidgetTicker;
  actions?: WidgetAction[];
  available: boolean;
  unavailableReason?: string;
  value?: WidgetValue;
}

interface WidgetSnapshot {
  schema: string;
  generatedAt: number;
  source: string;
  lattice?: {
    available: boolean;
    stale: boolean;
    controlPort: number | null;
    dashboardUrl: string | null;
    error: string | null;
  };
  widgets: WidgetDescriptor[];
}

interface LatticeWidgetPref {
  widgetId: string;
  presentation: string;
  kind: "info" | "cta";
  density: "full" | "tickered";
  width?: number | null;
  visible: boolean;
}

interface LatticePrefs {
  widgets: LatticeWidgetPref[];
  tickerMode: "static" | "ticker" | "rotate" | "adaptive";
  tickerSpeed: "slow" | "normal" | "fast";
  collapsed: boolean;
  overflowExpanded: boolean;
}

const DEFAULT_PREFS: LatticePrefs = {
  widgets: [
    { widgetId: "hardware.cpu", presentation: "metric", kind: "info", density: "full", width: null, visible: true },
    { widgetId: "hardware.memory", presentation: "metric", kind: "info", density: "full", width: null, visible: true },
    { widgetId: "hardware.gpu.dedicated", presentation: "metric", kind: "info", density: "full", width: null, visible: true },
    { widgetId: "hardware.npu", presentation: "metric", kind: "info", density: "full", width: null, visible: true },
    { widgetId: "inference.lusi", presentation: "status", kind: "info", density: "full", width: null, visible: true },
    {
      // Lattice module widget (host-owned spec). The user can change its
      // presentation to `ticker`; the host applies the ticker template.
      widgetId: "nai.lattice.lusi-aiops.status",
      presentation: "status",
      kind: "info",
      density: "full",
      width: null,
      visible: true,
    },
  ],
  tickerMode: "adaptive",
  tickerSpeed: "normal",
  collapsed: false,
  overflowExpanded: false,
};

const PRESENTATIONS = ["auto", "metric", "status", "ticker", "sparkline", "counter"] as const;

const WIDGET_SNAPSHOT = TerminalCommand.NaiLatticeWidgetSnapshot;
const WIDGET_CATALOG = TerminalCommand.NaiLatticeWidgetCatalog;

function normalizePrefs(raw: unknown): LatticePrefs {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return DEFAULT_PREFS;
  const value = raw as Record<string, unknown>;
  const widgetsRaw = Array.isArray(value["widgets"]) ? value["widgets"] : [];
  const seen = new Set<string>();
  const widgets: LatticeWidgetPref[] = [];
  for (const entry of widgetsRaw) {
    if (entry === null || typeof entry !== "object" || Array.isArray(entry)) continue;
    const record = entry as Record<string, unknown>;
    const widgetId = record["widgetId"];
    if (typeof widgetId !== "string" || widgetId.length === 0 || seen.has(widgetId)) continue;
    seen.add(widgetId);
    const presentation = typeof record["presentation"] === "string" &&
        (PRESENTATIONS as readonly string[]).includes(record["presentation"])
      ? record["presentation"]
      : "auto";
    widgets.push({
      widgetId,
      presentation,
      kind: record["kind"] === "cta" ? "cta" : "info",
      density: record["density"] === "tickered" ? "tickered" : "full",
      width: typeof record["width"] === "number" && Number.isFinite(record["width"])
        ? Math.min(480, Math.max(24, Math.trunc(record["width"])))
        : null,
      visible: record["visible"] !== false,
    });
  }
  const mode = value["tickerMode"];
  const speed = value["tickerSpeed"];
  return {
    widgets,
    tickerMode: mode === "static" || mode === "ticker" || mode === "rotate" || mode === "adaptive" ? mode : "adaptive",
    tickerSpeed: speed === "slow" || speed === "fast" ? speed : "normal",
    collapsed: value["collapsed"] === true,
    overflowExpanded: value["overflowExpanded"] === true,
  };
}

function toneOf(widget: WidgetDescriptor | undefined): string {
  const state = widget?.value?.state;
  if (state === "measured") return "ok";
  if (state === "estimated" || state === "stale") return "warn";
  if (state === "error") return "bad";
  return "dim";
}

function displayOf(widget: WidgetDescriptor | undefined): string {
  if (widget === undefined) return "—";
  const messages = widget.value?.messages ?? [];
  if (messages.length > 0) return messages[0] ?? "—";
  return widget.value?.label?.trim() ? widget.value.label : "—";
}

function presentationLabelKey(value: string): string {
  return `nai.toolbar_presentation_${value}`;
}

export function ToolbarWidgetsComposer() {
  const { t } = useTranslation();
  const [prefs, setPrefs] = useState<LatticePrefs>(DEFAULT_PREFS);
  const [catalog, setCatalog] = useState<WidgetDescriptor[] | null>(null);
  const [snapshot, setSnapshot] = useState<WidgetSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savedAt, setSavedAt] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importText, setImportText] = useState("");
  const [importError, setImportError] = useState<string | null>(null);
  const unsubscribeRef = useRef<(() => void) | null>(null);
  const generationRef = useRef(0);
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;

  async function loadCatalog() {
    try {
      const value = await terminalBus.invoke<WidgetSnapshot>(WIDGET_CATALOG, {});
      setCatalog(Array.isArray(value.widgets) ? value.widgets : []);
      if (value.lattice !== undefined) setSnapshot((prior) => prior ?? value);
      setCatalogError(null);
    } catch (caught) {
      setCatalog([]);
      setCatalogError(caught instanceof Error ? caught.message : String(caught));
    }
  }

  async function loadPrefs() {
    try {
      const raw = (await terminalBus.invoke(TerminalCommand.NaiPrefsGet)) as Record<string, unknown>;
      setPrefs(normalizePrefs(raw?.["lattice"]));
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    }
  }

  async function refreshSnapshot() {
    const ids = prefsRef.current.widgets.map((widget) => widget.widgetId);
    if (ids.length === 0) {
      setSnapshot(null);
      return;
    }
    const generation = ++generationRef.current;
    try {
      const value = await terminalBus.invoke<WidgetSnapshot>(WIDGET_SNAPSHOT, { ids });
      if (generation === generationRef.current) {
        setSnapshot(value);
        setError(null);
      }
    } catch (caught) {
      if (generation === generationRef.current) {
        setError(caught instanceof Error ? caught.message : String(caught));
      }
    }
  }

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      setLoading(true);
      await Promise.all([loadPrefs(), loadCatalog()]);
      if (!cancelled) setLoading(false);
      if (!cancelled) void refreshSnapshot();
      const unsubscribe = await terminalBus
        .subscribe(TerminalEvent.NaiPrefsChanged, (event) => {
          const payload = event.payload as Record<string, unknown>;
          setPrefs(normalizePrefs(payload?.["lattice"]));
        })
        .catch(() => null);
      if (cancelled) {
        unsubscribe?.();
      } else {
        unsubscribeRef.current = unsubscribe;
      }
    })();
    const timer = setInterval(() => {
      if (!document.hidden) void refreshSnapshot();
    }, 2_500);
    const catalogTimer = setInterval(() => {
      if (!document.hidden) void loadCatalog();
    }, 30_000);
    return () => {
      cancelled = true;
      clearInterval(timer);
      clearInterval(catalogTimer);
      unsubscribeRef.current?.();
      unsubscribeRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void refreshSnapshot();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prefs.widgets.map((widget) => widget.widgetId).join(",")]);

  async function save(next: LatticePrefs) {
    const previous = prefsRef.current;
    const normalized = normalizePrefs(next);
    setPrefs(normalized);
    setSaving(true);
    setError(null);
    try {
      const raw = (await terminalBus.invoke(TerminalCommand.NaiPrefsSet, {
        patch: { lattice: normalized },
      })) as Record<string, unknown>;
      const saved = normalizePrefs(raw?.["lattice"]);
      setPrefs(saved);
      setSavedAt(Date.now());
    } catch (caught) {
      setPrefs(previous);
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setSaving(false);
    }
  }

  const selectedIds = new Set(asArray<{ widgetId: string }>(prefs.widgets).map((widget) => widget.widgetId));
  const catalogList = asArray<WidgetDescriptor>(catalog);
  const catalogById = new Map(catalogList.map((widget) => [widget.id, widget]));
  const snapshotById = new Map(asArray<WidgetDescriptor>(snapshot?.widgets).map((widget) => [widget.id, widget]));
  const descriptorFor = (id: string): WidgetDescriptor | undefined => snapshotById.get(id) ?? catalogById.get(id);
  const available = catalogList.filter((widget) => !selectedIds.has(widget.id));
  const lattice = snapshot?.lattice ?? null;
  const source = snapshot?.source ?? "idle";

  function addWidget(widgetId: string) {
    if (selectedIds.has(widgetId)) return;
    void save({
      ...prefs,
      widgets: [
        ...prefs.widgets,
        {
          widgetId,
          presentation: "auto",
          kind: "info",
          density: "full",
          width: null,
          visible: true,
        },
      ],
    });
  }

  async function openAction(action: WidgetAction) {
    try {
      await terminalBus.invoke(TerminalCommand.OpenLatticeDashboard, {
        target: action.target,
      });
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    }
  }

  function removeWidget(widgetId: string) {
    void save({
      ...prefs,
      widgets: prefs.widgets.filter((widget) => widget.widgetId !== widgetId),
    });
  }

  function moveWidget(widgetId: string, direction: -1 | 1) {
    const index = prefs.widgets.findIndex((widget) => widget.widgetId === widgetId);
    const target = index + direction;
    if (index < 0 || target < 0 || target >= prefs.widgets.length) return;
    const widgets = [...prefs.widgets];
    const [moved] = widgets.splice(index, 1);
    if (moved === undefined) return;
    widgets.splice(target, 0, moved);
    void save({ ...prefs, widgets });
  }

  function patchWidget(widgetId: string, patch: Partial<LatticeWidgetPref>) {
    void save({
      ...prefs,
      widgets: prefs.widgets.map((widget) => widget.widgetId === widgetId ? { ...widget, ...patch } : widget),
    });
  }

  function applyImport() {
    try {
      if (importText.length > 64 * 1024) {
        throw new Error(t("nai.toolbar_import_invalid"));
      }
      const parsed = JSON.parse(importText) as unknown;
      if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
        throw new Error(t("nai.toolbar_import_invalid"));
      }
      const record = parsed as Record<string, unknown>;
      const rawWidgets = Array.isArray(record["widgets"]) ? record["widgets"] : [];
      const widgets: LatticeWidgetPref[] = [];
      const seen = new Set<string>();
      for (const entry of rawWidgets) {
        if (entry === null || typeof entry !== "object" || Array.isArray(entry)) continue;
        const item = entry as Record<string, unknown>;
        const widgetId = item["widgetId"];
        if (typeof widgetId !== "string" || widgetId.length === 0 || seen.has(widgetId)) continue;
        seen.add(widgetId);
        const presentation = typeof item["presentation"] === "string" &&
            (PRESENTATIONS as readonly string[]).includes(item["presentation"])
          ? item["presentation"]
          : "auto";
        const width = typeof item["width"] === "number" && Number.isFinite(item["width"])
          ? Math.min(480, Math.max(24, Math.trunc(item["width"])))
          : null;
        widgets.push({
          widgetId,
          presentation,
          kind: item["kind"] === "cta" ? "cta" : "info",
          density: item["density"] === "tickered" ? "tickered" : "full",
          width,
          visible: item["visible"] !== false,
        });
      }
      if (widgets.length === 0) throw new Error(t("nai.toolbar_import_invalid"));
      const ticker = record["ticker"] !== null &&
          typeof record["ticker"] === "object" &&
          !Array.isArray(record["ticker"])
        ? (record["ticker"] as Record<string, unknown>)
        : {};
      const next = normalizePrefs({
        widgets,
        tickerMode: ticker["mode"] ?? record["tickerMode"],
        tickerSpeed: ticker["speed"] ?? record["tickerSpeed"],
      });
      void save(next);
      setImportOpen(false);
      setImportText("");
      setImportError(null);
    } catch (caught) {
      setImportError(caught instanceof Error ? caught.message : t("nai.toolbar_import_invalid"));
    }
  }

  if (loading) {
    return <Skeleton active paragraph={{ rows: 4 }} />;
  }

  return (
    <div className={cs.composer}>
      <div className={cs.header}>
        <div>
          <h2>{t("nai.toolbar_widgets")}</h2>
          <p className={cs.description}>{t("nai.toolbar_widgets_desc")}</p>
        </div>
        <div className={cs.status}>
          <Button size="small" onClick={() => setImportOpen((open) => !open)}>
            {t("nai.toolbar_import")}
          </Button>
          <Tag color={lattice?.available ? "green" : "default"}>
            {lattice?.available ? t("nai.toolbar_lattice_online") : t("nai.toolbar_lattice_offline")}
          </Tag>
          <span className={cs.statusText}>
            {source === "native"
              ? t("nai.toolbar_native_fallback")
              : savedAt !== null
              ? `${t("nai.toolbar_saved")} · ${new Date(savedAt).toLocaleTimeString()}`
              : saving
              ? t("nai.toolbar_saving")
              : ""}
          </span>
        </div>
      </div>

      {importOpen && (
        <div className={cs.importBox}>
          <Input.TextArea
            rows={4}
            value={importText}
            onChange={(event) => setImportText((event.target as HTMLTextAreaElement | null)?.value ?? "")}
            placeholder={t("nai.toolbar_import_placeholder")}
          />
          <div className={cs.importActions}>
            <Button size="small" type="primary" onClick={applyImport}>
              {t("nai.toolbar_import_apply")}
            </Button>
            {importError !== null && <span className={cs.importError}>{importError}</span>}
          </div>
        </div>
      )}

      {(error ?? catalogError) !== null && (
        <Alert
          type="warning"
          showIcon
          message={error ?? catalogError}
          className={cs.alert}
        />
      )}

      <div className={cs.preview} aria-label={t("nai.toolbar_preview")}>
        <span className={cs.previewLabel}>{t("nai.toolbar_preview")}</span>
        <div className={cs.previewRow}>
          <span className={cs.previewAnchor} aria-hidden="true">
            ◈
          </span>
          {prefs.widgets.length === 0 && <span className={cs.empty}>{t("nai.toolbar_no_widgets")}</span>}
          {prefs.widgets.map((pref) => {
            const widget = descriptorFor(pref.widgetId);
            return (
              <span
                key={pref.widgetId}
                className={cs.previewChip}
                data-tone={toneOf(widget)}
                title={widget?.description ?? pref.widgetId}
              >
                <b>{widget?.title ?? pref.widgetId}</b>
                <span>{displayOf(widget)}</span>
              </span>
            );
          })}
        </div>
      </div>

      <div className={cs.columns}>
        <section className={cs.panel}>
          <h3>{t("nai.toolbar_selected")}</h3>
          {prefs.widgets.length === 0 && <p className={cs.empty}>{t("nai.toolbar_no_widgets")}</p>}
          <div className={cs.rows}>
            {prefs.widgets.map((pref, index) => {
              const widget = descriptorFor(pref.widgetId);
              const action = widget?.actions?.[0];
              return (
                <div key={pref.widgetId} className={cs.row}>
                  <div className={cs.rowMain}>
                    <b>{widget?.title ?? pref.widgetId}</b>
                    <code>{pref.widgetId}</code>
                    {widget?.value && (
                      <span className={cs.rowValue}>
                        {widget.value.state} · {displayOf(widget)}
                      </span>
                    )}
                    {widget?.moduleType && <Tag color="blue">{widget.moduleType}</Tag>}
                    {widget?.ticker && (
                      <span className={cs.rowValue} title={widget.ticker.template}>
                        ticker {widget.ticker.source}/{widget.ticker.select} · {widget.ticker.refreshMs} ms
                      </span>
                    )}
                    {action && (
                      <Button size="small" onClick={() => void openAction(action)}>
                        {action.label}
                      </Button>
                    )}
                  </div>
                  <div className={cs.rowControls}>
                    <Select
                      size="small"
                      value={pref.presentation}
                      className={cs.select}
                      onChange={(value) => patchWidget(pref.widgetId, { presentation: value })}
                      options={[
                        { value: "auto", label: t("nai.toolbar_presentation_auto") },
                        ...asArray<string>(widget?.presentation).map((mode) => ({
                          value: mode,
                          label: t(presentationLabelKey(mode)),
                        })),
                      ]}
                    />
                    <Select
                      size="small"
                      value={pref.kind}
                      className={cs.selectSmall}
                      onChange={(value) => patchWidget(pref.widgetId, { kind: value as "info" | "cta" })}
                      options={[
                        { value: "info", label: t("nai.toolbar_kind_info") },
                        { value: "cta", label: t("nai.toolbar_kind_cta") },
                      ]}
                    />
                    <Select
                      size="small"
                      value={pref.density}
                      disabled={pref.kind === "cta"}
                      className={cs.selectSmall}
                      onChange={(value) =>
                        patchWidget(pref.widgetId, {
                          density: value as "full" | "tickered",
                        })}
                      options={[
                        { value: "full", label: t("nai.toolbar_density_full") },
                        { value: "tickered", label: t("nai.toolbar_density_tickered") },
                      ]}
                    />
                    <InputNumber
                      size="small"
                      min={24}
                      max={480}
                      value={pref.width ?? null}
                      placeholder={t("nai.toolbar_auto")}
                      onChange={(value) =>
                        patchWidget(pref.widgetId, {
                          width: typeof value === "number" ? value : null,
                        })}
                      className={cs.width}
                    />
                    <Switch
                      size="small"
                      checked={pref.visible}
                      onChange={(checked) => patchWidget(pref.widgetId, { visible: checked })}
                      aria-label={t("nai.toolbar_visible")}
                    />
                    <Button
                      size="small"
                      disabled={index === 0}
                      onClick={() => moveWidget(pref.widgetId, -1)}
                      aria-label={t("nai.toolbar_up")}
                    >
                      ↑
                    </Button>
                    <Button
                      size="small"
                      disabled={index === prefs.widgets.length - 1}
                      onClick={() => moveWidget(pref.widgetId, 1)}
                      aria-label={t("nai.toolbar_down")}
                    >
                      ↓
                    </Button>
                    <Button
                      size="small"
                      danger
                      onClick={() => removeWidget(pref.widgetId)}
                      aria-label={t("nai.toolbar_remove")}
                    >
                      ✕
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        <section className={cs.panel}>
          <h3>{t("nai.toolbar_available")}</h3>
          <div className={cs.availableGrid}>
            {available.map((widget) => (
              <div key={widget.id} className={cs.availableCard}>
                <div className={cs.availableHead}>
                  <b>{widget.title}</b>
                  <Tag>{widget.category}</Tag>
                  {widget.moduleType && <Tag color="blue">{widget.moduleType}</Tag>}
                </div>
                <p>{widget.description}</p>
                {widget.ticker && (
                  <p className={cs.provider}>
                    ticker {widget.ticker.source}/{widget.ticker.select} · {widget.ticker.refreshMs} ms · stale {widget.ticker.staleAfterMs} ms
                  </p>
                )}
                <div className={cs.availableFoot}>
                  <span className={cs.provider}>
                    {widget.provider}
                    {!widget.available && ` · ${t("nai.toolbar_unavailable")}`}
                  </span>
                  <Button
                    size="small"
                    type="primary"
                    disabled={!widget.available && widget.source === "lattice"}
                    onClick={() => addWidget(widget.id)}
                  >
                    {t("nai.toolbar_add")}
                  </Button>
                </div>
              </div>
            ))}
            {available.length === 0 && <p className={cs.empty}>{t("nai.toolbar_all_selected")}</p>}
          </div>
        </section>
      </div>

      <section className={cs.tickerSettings}>
        <label>
          <span>{t("nai.toolbar_ticker_mode")}</span>
          <Select
            value={prefs.tickerMode}
            onChange={(value) => void save({ ...prefs, tickerMode: value })}
            options={[
              { value: "adaptive", label: t("nai.toolbar_mode_adaptive") },
              { value: "static", label: t("nai.toolbar_mode_static") },
              { value: "ticker", label: t("nai.toolbar_mode_ticker") },
              { value: "rotate", label: t("nai.toolbar_mode_rotate") },
            ]}
          />
        </label>
        <label>
          <span>{t("nai.toolbar_ticker_speed")}</span>
          <Select
            value={prefs.tickerSpeed}
            onChange={(value) => void save({ ...prefs, tickerSpeed: value })}
            options={[
              { value: "slow", label: t("nai.toolbar_speed_slow") },
              { value: "normal", label: t("nai.toolbar_speed_normal") },
              { value: "fast", label: t("nai.toolbar_speed_fast") },
            ]}
          />
        </label>
      </section>
    </div>
  );
}
