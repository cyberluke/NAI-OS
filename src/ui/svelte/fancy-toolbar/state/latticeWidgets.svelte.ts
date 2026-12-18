/**
 * NAI Lattice toolbar widget store.
 *
 * Single source of truth for Lattice toolbar composition, collapse/expand
 * state, overflow expansion, and live widget snapshots. Warm-starts from
 * localStorage for zero-flash first paint, subscribes to NaiPrefsChanged
 * BEFORE hydrating from workspace-hub, and retries initial prefs load if the
 * workspace daemon is still booting.
 */
import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
import {
  filterRedundantLatticeWidgets,
  formatThroughputTps,
  type LatticeToolbarPrefs,
  type LatticeWidgetDescriptor,
  type LatticeWidgetSnapshot,
  normalizeLatticePrefs,
} from "../domain/lattice-widgets.ts";
import { toolbarTicker } from "./toolbarTicker.ts";

type LatticeMeta = NonNullable<LatticeWidgetSnapshot["lattice"]>;

const LOCAL_PREFS_CACHE_KEY = "nai.lattice.toolbar.prefs.v1";

function readCachedProfile(): LatticeToolbarPrefs {
  try {
    const raw = globalThis.localStorage?.getItem(LOCAL_PREFS_CACHE_KEY);
    if (raw) return normalizeLatticePrefs(JSON.parse(raw));
  } catch {
    // ignore storage errors
  }
  return normalizeLatticePrefs(null);
}

function writeCachedProfile(next: LatticeToolbarPrefs): void {
  try {
    globalThis.localStorage?.setItem(LOCAL_PREFS_CACHE_KEY, JSON.stringify(next));
  } catch {
    // ignore storage errors
  }
}

let catalog = $state<LatticeWidgetDescriptor[]>([]);
let catalogSource = $state<string>("none");
let snapshot = $state<LatticeWidgetSnapshot | null>(null);
let profile = $state<LatticeToolbarPrefs>(readCachedProfile());
let lattice = $state<LatticeMeta | null>(null);
let loading = $state(true);
let error = $state<string | null>(null);
let catalogError = $state<string | null>(null);
let lastSuccessAt = $state(0);

let initPromise: Promise<void> | null = null;
let initDone = false;
let prefsSyncedFromBackend = false;
let prefsUnsubscribe: (() => void) | null = null;
let pollTimer: ReturnType<typeof setTimeout> | null = null;
let pollGeneration = 0;
let visibleIds: string[] = [];
let polling = false;

const WIDGET_SNAPSHOT = TerminalCommand.NaiLatticeWidgetSnapshot;
const WIDGET_CATALOG = TerminalCommand.NaiLatticeWidgetCatalog;

const POLL_FAST_MS = 1_500;
const POLL_NATIVE_MS = 2_500;
const POLL_ERROR_MS = 5_000;
const POLL_IDLE_MS = 8_000;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function snapshotWidgets(source: LatticeWidgetSnapshot | null): LatticeWidgetDescriptor[] {
  const widgets = source?.widgets;
  return Array.isArray(widgets) ? widgets : [];
}

function mergeWithCatalog(source: LatticeWidgetSnapshot | null): LatticeWidgetDescriptor[] {
  const snapshotById = new Map(snapshotWidgets(source).map((widget) => [widget.id, widget]));
  const catalogById = new Map(catalog.map((widget) => [widget.id, widget]));
  const out: LatticeWidgetDescriptor[] = [];
  for (const pref of profile.widgets) {
    if (!pref.visible) continue;
    const current = snapshotById.get(pref.widgetId);
    const descriptor = current ?? catalogById.get(pref.widgetId);
    if (descriptor === undefined) continue;
    out.push(descriptor);
  }
  return filterRedundantLatticeWidgets(out);
}

function delayFor(source: LatticeWidgetSnapshot | null): number {
  if (visibleIds.length === 0) return POLL_IDLE_MS;
  if (error !== null) return POLL_ERROR_MS;
  if (source?.source === "native") return POLL_NATIVE_MS;
  return POLL_FAST_MS;
}

function schedule(delay?: number): void {
  if (!initDone) return;
  if (pollTimer !== null) clearTimeout(pollTimer);
  pollTimer = setTimeout(() => {
    pollTimer = null;
    void poll();
  }, delay ?? delayFor(snapshot));
}

async function patchLusiFromLiveStatus(snap: LatticeWidgetSnapshot): Promise<void> {
  if (!Array.isArray(snap.widgets)) return;
  const lusiWidget = snap.widgets.find((w) => w.id === "inference.lusi");
  if (!lusiWidget?.value) return;
  try {
    const raw = (await terminalBus.invoke("nai_lusi_status" as never, {})) as Record<string, unknown> | null;
    if (!raw || typeof raw !== "object") return;
    const tps =
      typeof raw.throughputTps === "number" && Number.isFinite(raw.throughputTps) && raw.throughputTps >= 0
        ? raw.throughputTps
        : null;
    const devRaw = typeof raw.device === "string" ? raw.device.trim().toUpperCase() : "";
    const dev = devRaw.includes("NPU")
      ? "NPU"
      : devRaw.includes("GPU")
      ? "GPU"
      : devRaw.includes("CPU")
      ? "CPU"
      : "";
    const model =
      typeof raw.chatModel === "string" && raw.chatModel.trim()
        ? raw.chatModel.trim()
        : typeof raw.activeModel === "string" && raw.activeModel.trim()
        ? raw.activeModel.trim()
        : "";

    const channels = { ...(lusiWidget.value.channels ?? {}) };
    if (tps !== null) {
      const label = formatThroughputTps(tps);
      lusiWidget.value.value = tps;
      lusiWidget.value.label = label;
      channels["inference.lusi.throughput_tps"] = {
        value: tps,
        unit: "tok/s",
        state: "measured",
      };
    }
    if (dev) {
      channels["inference.lusi.active_device"] = {
        value: dev,
        state: "measured",
      };
    }
    if (model) {
      channels["inference.lusi.active_model"] = {
        value: model,
        state: "measured",
      };
    }
    lusiWidget.value.channels = channels;
  } catch {
    // Keep snapshot value when nai_lusi_status is unavailable
  }
}

async function poll(): Promise<void> {
  if (polling) return;
  polling = true;
  const generation = ++pollGeneration;
  try {
    if (!prefsSyncedFromBackend) await loadPrefs();
    const enabledIds = profile.widgets.filter((w) => w.visible).map((w) => w.widgetId);
    const catalogIds = new Set(catalog.map((w) => w.id));
    const missingFromCatalog = enabledIds.some((id) => !catalogIds.has(id));
    // Re-fetch catalog whenever empty, still on cold-boot native fallback, or
    // missing any widget enabled in Settings (e.g. NAI-Lattice booted after restart).
    if (catalog.length === 0 || catalogSource !== "lattice" || missingFromCatalog) {
      await loadCatalog();
    }
    const ids = [...new Set([...enabledIds, ...visibleIds, "lattice.summary"])];
    if (ids.length > 0) {
      const next = await terminalBus.invoke<LatticeWidgetSnapshot>(WIDGET_SNAPSHOT, { ids });
      if (ids.includes("inference.lusi")) {
        await patchLusiFromLiveStatus(next);
      }
      if (generation === pollGeneration) {
        snapshot = next;
        lattice = next.lattice ?? null;
        error = null;
        lastSuccessAt = Date.now();
        toolbarTicker.setSpeed(profile.tickerSpeed);
        toolbarTicker.setEnabled(profile.tickerMode !== "static");
        if (next.source === "lattice" && catalogSource !== "lattice") {
          await loadCatalog();
        }
      }
    } else if (snapshot !== null) {
      snapshot = null;
    }
  } catch (caught) {
    if (generation === pollGeneration) {
      error = caught instanceof Error ? caught.message : "NAI Lattice widget snapshot failed";
    }
  } finally {
    polling = false;
    if (generation === pollGeneration) schedule();
  }
}

async function loadCatalog(): Promise<void> {
  try {
    const next = await terminalBus.invoke<LatticeWidgetSnapshot>(WIDGET_CATALOG, {});
    const widgets = Array.isArray(next.widgets) ? next.widgets : [];
    catalog = widgets;
    catalogSource = typeof next.source === "string" && next.source.length > 0 ? next.source : "native";
    if (next.lattice !== undefined) lattice = next.lattice;
    catalogError = null;
  } catch (caught) {
    catalogError = caught instanceof Error ? caught.message : "NAI Lattice widget catalog is unavailable";
  }
}

async function loadPrefs(): Promise<void> {
  try {
    const raw = (await terminalBus.invoke(TerminalCommand.NaiPrefsGet)) as unknown;
    const record = asRecord(raw);
    // Cold-boot guard: bridge returns {} before nai-workspace-service finishes booting.
    // Never overwrite the remembered cached profile with defaults until real prefs arrive.
    if (record?.["lattice"] !== undefined) {
      const normalized = normalizeLatticePrefs(record["lattice"]);
      profile = normalized;
      writeCachedProfile(normalized);
      prefsSyncedFromBackend = true;
    }
  } catch (caught) {
    error = caught instanceof Error ? caught.message : "NAI prefs could not be read";
  }
}

async function init(): Promise<void> {
  if (initPromise !== null) return initPromise;
  initPromise = (async () => {
    // Subscribe BEFORE initial fetch so concurrent updates from other monitors/Settings are never lost.
    prefsUnsubscribe = await terminalBus
      .subscribe(TerminalEvent.NaiPrefsChanged, (event) => {
        const record = asRecord(event.payload);
        if (record?.["lattice"] !== undefined) {
          const normalized = normalizeLatticePrefs(record["lattice"]);
          profile = normalized;
          writeCachedProfile(normalized);
          prefsSyncedFromBackend = true;
          toolbarTicker.setSpeed(profile.tickerSpeed);
          toolbarTicker.setEnabled(profile.tickerMode !== "static");
          schedule(0);
        }
      })
      .catch(() => null);
    await Promise.all([loadPrefs(), loadCatalog()]);
    initDone = true;
    toolbarTicker.setSpeed(profile.tickerSpeed);
    toolbarTicker.setEnabled(profile.tickerMode !== "static");
    loading = false;
    schedule(0);
  })();
  return initPromise;
}

async function setProfile(next: LatticeToolbarPrefs): Promise<void> {
  const previous = profile;
  const normalized = normalizeLatticePrefs(next);
  profile = normalized;
  writeCachedProfile(normalized);
  toolbarTicker.setSpeed(profile.tickerSpeed);
  toolbarTicker.setEnabled(profile.tickerMode !== "static");
  schedule(0);
  try {
    const raw = (await terminalBus.invoke(TerminalCommand.NaiPrefsSet, {
      patch: { lattice: normalized },
    })) as unknown;
    const record = asRecord(raw);
    if (record?.["lattice"] !== undefined) {
      const saved = normalizeLatticePrefs(record["lattice"]);
      profile = saved;
      writeCachedProfile(saved);
      prefsSyncedFromBackend = true;
    } else if (record?.["ok"] === false) {
      throw new Error(String(record["message"] ?? "NAI Lattice profile could not be saved"));
    }
    await loadCatalog();
  } catch (caught) {
    // Keep localStorage & optimistic UI if workspace daemon was transiently restarting; only revert on explicit rejection.
    if (previous !== profile && caught instanceof Error && /not installed/i.test(caught.message)) {
      error = caught.message;
    } else {
      profile = previous;
      writeCachedProfile(previous);
      toolbarTicker.setSpeed(profile.tickerSpeed);
      toolbarTicker.setEnabled(profile.tickerMode !== "static");
      error = caught instanceof Error ? caught.message : "NAI Lattice profile could not be saved";
    }
  }
}

async function setCollapsed(nextCollapsed: boolean): Promise<void> {
  const next: LatticeToolbarPrefs = {
    ...profile,
    collapsed: nextCollapsed,
    overflowExpanded: nextCollapsed ? false : profile.overflowExpanded,
  };
  await setProfile(next);
}

async function setOverflowExpanded(nextExpanded: boolean): Promise<void> {
  const next: LatticeToolbarPrefs = {
    ...profile,
    overflowExpanded: nextExpanded,
  };
  await setProfile(next);
}

function setVisibleIds(ids: string[]): void {
  const next = [...new Set([...ids, "lattice.summary"])];
  const changed = next.length !== visibleIds.length || next.some((id, index) => id !== visibleIds[index]);
  if (!changed) return;
  visibleIds = next;
  schedule(0);
}

function openDashboard(target?: string): void {
  void terminalBus
    .invoke<void>(TerminalCommand.OpenLatticeDashboard, {
      target: target ?? null,
    })
    .catch((caught) => {
      error = caught instanceof Error ? caught.message : "NAI Lattice dashboard could not open";
    });
}

class LatticeWidgetsState {
  get catalog(): LatticeWidgetDescriptor[] {
    return catalog;
  }
  get snapshot(): LatticeWidgetSnapshot | null {
    return snapshot;
  }
  get profile(): LatticeToolbarPrefs {
    return profile;
  }
  get lattice(): LatticeMeta | null {
    return lattice;
  }
  get loading(): boolean {
    return loading;
  }
  get error(): string | null {
    return error;
  }
  get catalogError(): string | null {
    return catalogError;
  }
  get lastSuccessAt(): number {
    return lastSuccessAt;
  }
  get merged(): LatticeWidgetDescriptor[] {
    return mergeWithCatalog(snapshot);
  }
  init(): Promise<void> {
    return init();
  }
  setProfile(next: LatticeToolbarPrefs): Promise<void> {
    return setProfile(next);
  }
  setCollapsed(collapsed: boolean): Promise<void> {
    return setCollapsed(collapsed);
  }
  setOverflowExpanded(overflowExpanded: boolean): Promise<void> {
    return setOverflowExpanded(overflowExpanded);
  }
  setVisibleIds(ids: string[]): void {
    setVisibleIds(ids);
  }
  openDashboard(target?: string): void {
    openDashboard(target);
  }
  refresh(): Promise<void> {
    return loadCatalog();
  }
}

export const latticeWidgets = new LatticeWidgetsState();
