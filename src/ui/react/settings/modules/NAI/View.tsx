import { invoke, SeelenCommand } from "@seelen-ui/lib";
import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
import { process } from "@seelen-ui/lib/tauri";
import { Icon } from "libs/ui/react/components/Icon/index.tsx";
import { Button, Input, InputNumber, Modal, Select, Skeleton, Switch } from "antd";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import cs from "./index.module.css";
import { restartNaiOs } from "../shared/restart.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import { LusiVoicePePanel } from "./LusiVoicePePanel.tsx";
import { ToolbarWidgetsComposer } from "./ToolbarWidgetsComposer.tsx";
import {
  hasPackageLifecycle,
  primaryAction,
  resolveLane,
} from "libs/ui/store-lanes";

const asArray = <T,>(value: unknown): T[] => (Array.isArray(value) ? (value as T[]) : []);

interface NaiApp {
  id: string;
  name: string;
  description?: string;
  kind?: string;
  category?: string;
  path?: string;
  installed?: boolean;
  capabilities?: string[];
  runningPids?: number[];
}

interface StoreEntry {
  id: string;
  name: string;
  description: string;
  publisher?: string;
  distributionType: string;
  /** Explicit lane override from catalog.json (no automated install lane). */
  storeLane?: string;
  sourcePackageId?: string;
  downloadUrl?: string;
  categories?: string[];
  license?: string;
  nonAutomated?: boolean;
}

/** Store status as the backend reports it: the state AND the lane it belongs to. */
interface StoreStatus {
  state: string;
  lane?: string;
}

interface RecentWindow {
  hwnd: number;
  title: string;
  displayTitle: string;
  application: string;
}

interface NpilotPrefs {
  enabled: boolean;
  side: "left" | "center" | "right";
  width: number;
  placeholder: string;
  voiceEnabled: boolean;
  visionEnabled: boolean;
  proactiveEnabled: boolean;
  /** S7 HERO override: force the proactive observer loop active even when the
   *  strict local/loopback model gate would otherwise back it off. */
  proactiveForce?: boolean;
  responseVerbosity: "signal" | "brief" | "balanced" | "detailed" | "narrative";
  proactiveFrequency: "off" | "important" | "adaptive" | "frequent";
  personality: "professional" | "dry" | "playful" | "gossip";
  contextScope: "apps" | "windows" | "semantic";
  model: string;
  maxResults: number;
  /** "auto" | "local" | "kelvin" — wizard backend choice (empty = auto). */
  backend?: string;
  /** Allow the labeled cloud boost rung. */
  cloudEnabled?: boolean;
  /** Preferred Alliance selected in NAI Setup Center or Mastra Settings. */
  preferredAlliance?: string;
  /** N-Pilot Flyout execution mode ("local" | "cloud"). */
  executionMode?: "local" | "cloud";
  /** Active N-Pilot Flyout runtime id ("" = auto). */
  runtime?: string;
  /** Active N-Pilot Flyout reasoning effort ("" = auto). */
  reasoningEffort?: string;
  /** Mastra agent runtime (NP-008/009): off by default until the action-gate
   *  passes; only reachable through this master switch. */
  agent?: NpilotAgentPrefs;
}

interface RuntimeReasoningLevel {
  effort?: string;
  id?: string;
  label?: string;
  description?: string;
}

interface RuntimeCatalogModel {
  id: string;
  label?: string;
  kind?: string;
  description?: string;
  contextWindow?: number;
  defaultReasoningLevel?: string;
  supportedReasoningLevels?: RuntimeReasoningLevel[];
}

interface RuntimeCatalogEntry {
  id: string;
  allianceId?: string;
  label: string;
  kind: "local" | "cloud";
  installed: boolean;
  paired?: boolean;
  desktopInstalled?: boolean;
  cliInstalled?: boolean;
  cliPath?: string | null;
  authPresent?: boolean;
  foundryConfigured?: boolean;
  ready: boolean;
  daemonRunning?: boolean;
  baseUrl?: string | null;
  models: RuntimeCatalogModel[];
}

interface RuntimeCatalogSnapshot {
  schema: number;
  executionMode: "local" | "cloud";
  preferredAlliance: string;
  selectedRuntime: string;
  selectedModel: string;
  selectedReasoningEffort: string;
  apiConfigured: boolean;
  runtimes: RuntimeCatalogEntry[];
}

interface LusiBootstrapModel {
  id: string;
  displayName: string;
  sizeBytes?: number | null;
  estimatedRamMiB?: number | null;
  contextLength?: number | null;
  tools?: boolean;
  thinking?: boolean;
  curatedRank?: number | null;
  installed: boolean;
  active: boolean;
}

interface AllianceDescriptor {
  id: string;
  label: string;
  cliName: string;
  desktopInstalled: boolean;
  cliInstalled: boolean;
  cliPath?: string | null;
  apiConfigured: boolean;
  ready: boolean;
}

interface AllianceStatusSnapshot {
  preferredAlliance: string;
  executionMode: string;
  apiConfigured: boolean;
  alliances: AllianceDescriptor[];
}

/** N-Pilot Mastra agent runtime configuration. The master `enabled` switch and
 *  the tool toggles must be user-exposed — the sidecar stays off otherwise. */
interface NpilotAgentPrefs {
  enabled: boolean;
  /** Explicit single model server base URL (e.g. `http://127.0.0.1:4000/v1` or
   *  the Aion/LUSI box). Drives BOTH the agent brain and the flyout chat — one
   *  endpoint, never two. Empty = auto (LUSI-first). */
  baseUrl?: string;
  model: string;
  youtubeEnabled: boolean;
  webEnabled: boolean;
  mediaEnabled: boolean;
  castEnabled: boolean;
  storeEnabled: boolean;
  visionEnabled: boolean;
  skillsEnabled: boolean;
  mcpEnabled: boolean;
}

/** S2 (Jetpilot): Mastra is ON by default. Tool families stay off until their
 *  underlying source actually works; only the agent runtime master switch flips
 *  the sidecar on. */
const DEFAULT_NPILOT_AGENT: NpilotAgentPrefs = {
  enabled: true,
  baseUrl: "",
  model: "",
  youtubeEnabled: false,
  webEnabled: true,
  mediaEnabled: true,
  castEnabled: true,
  storeEnabled: true,
  visionEnabled: true,
  skillsEnabled: true,
  mcpEnabled: true,
};

/** LUSI Engine local tier reported by `NaiNpilotState` (the PRIMARY N-Pilot
 *  backend: NPU → GPU → CPU on-device models, zero cloud involvement). */
interface NpilotLocalStatus {
  reachable: boolean;
  booting?: boolean;
  baseUrl: string | null;
  models: string[];
  cloudModels: string[];
  vision?: boolean;
  stt?: boolean;
  sttAvailable?: boolean | null;
  sttDetail?: string | null;
  sttDevice?: string | null;
  /** Shared NPU Qwen3 in-process retrieval lane readiness (LUSI fold-in). */
  embeddings?: boolean | null;
  rerank?: boolean | null;
  retrievalDetail?: string | null;
}

/** One lane of the LUSI Engine readiness checklist (from `NaiLusiReadiness` →
 *  gateway `/v1/health.readiness`). `state` is ready|blocked|unknown. */
interface LusiReadinessLane {
  model: string;
  device?: string | null;
  state: "ready" | "blocked" | "unknown";
  ok: boolean;
  detail?: string | null;
}

/** The full LUSI Engine startup readiness envelope (engine + per-lane). */
interface LusiReadiness {
  engine?: {
    state:
      | "ready"
      | "blocked"
      | "unknown"
      | "not-running"
      | "host-required"
      | "starting"
      | "stopping"
      | "updating"
      | "unhealthy"
      | "invalid"
      | "conflict";
    ok: boolean;
    code?: string | null;
    detail?: string | null;
    home?: string | null;
    version?: string | null;
    apiVersion?: number | null;
    contractHash?: string | null;
    modelStore?: boolean;
  };
  lanes?: Record<string, LusiReadinessLane>;
  laneErrors?: Record<string, string>;
  overall?: { state: string; ok: boolean; code?: string | null };
}

/** One finished agentic install-queue job (camelCase mirror of the backend record). */
interface AgenticQueueJob {
  id: number;
  appId: string;
  scope: string;
  phase: string;
  percent?: number | null;
  stepLabel?: string | null;
  detail?: string | null;
  error?: string | null;
  createdAtMs: number;
  finishedAtMs?: number | null;
}

/** G1 — honest per-lane capability matrix from `NaiNpilotCapabilityMatrix`.
 *  Answers "which experience is available on my device" without burying it. */
interface NaitCapabilityMatrix {
  active?: {
    app?: string;
    title?: string;
    activity?: string | null;
    document?: string;
  } | null;
  chat?: boolean;
  vision?: boolean;
  ocr?: boolean;
  agentic_action?: { state?: string; available?: boolean } | null;
  full_app_context?: { state?: string; available?: boolean; detail?: string | null } | null;
  sourced?: boolean;
}

/** S7 HERO — proactive-observer debug envelope: scheduling gate + ownership +
 *  bounded observation ring. Returned by `NaiNpilotAgentDiagnostics`. */
interface ProactiveDiag {
  schema?: number;
  health?: string;
  enabled?: boolean;
  pipePath?: string | null;
  gatewayOwned?: boolean;
  instanceStatus?: [boolean, number, string];
  hero?: {
    enabled?: boolean;
    forceOverride?: boolean;
    gated?: boolean;
    localModelCandidate?: boolean;
    modelId?: string;
    modelBaseUrl?: string;
    cadenceMs?: number;
  };
  observations?: Array<{
    kind?: string;
    title?: string;
    detail?: string;
    ts?: number;
  }>;
}

const DEFAULT_NPILOT: NpilotPrefs = {
  enabled: true,
  side: "center",
  width: 260,
  placeholder: "Ask N-Pilot anything",
  voiceEnabled: true,
  visionEnabled: true,
  proactiveEnabled: true,
  proactiveForce: false,
  responseVerbosity: "balanced",
  proactiveFrequency: "adaptive",
  personality: "playful",
  contextScope: "semantic",
  model: "",
  maxResults: 6,
  executionMode: "local",
  runtime: "",
  reasoningEffort: "",
  agent: DEFAULT_NPILOT_AGENT,
};

const PINNED_KEY = "launcher:pinned";
const AI_SETUP_DEFERRED_KEY = "nai:ai-setup-deferred";

function loadPinned(): string[] {
  try {
    return JSON.parse(localStorage.getItem(PINNED_KEY) || "[]");
  } catch {
    return [];
  }
}

export function NaiLauncher() {
  const { t } = useTranslation();
  const navigate = useNavigate();

  const [apps, setApps] = useState<NaiApp[] | null>(null);
  const [recent, setRecent] = useState<RecentWindow[]>([]);
  const [pinned, setPinned] = useState<string[]>(loadPinned);
  const [filesDialogs, setFilesDialogs] = useState({
    openDialog: false,
    saveDialog: false,
    folderPicker: true,
    legacyDialogs: false,
  });
  const [npilotPrefs, setNpilotPrefs] = useState<NpilotPrefs>(DEFAULT_NPILOT);
  // Draft for the placeholder text input. A controlled input that writes the
  // backend on every keystroke races the async `invoke` (stale-closure merge in
  // `patchNpilot`) and makes Backspace "re-add" a character. So we keep a local
  // edit buffer and commit only on blur — typing is never fought by async writes.
  const [placeholderDraft, setPlaceholderDraft] = useState("");
  // Re-sync the draft when prefs change from outside (load / subscribe / reset).
  useEffect(() => {
    setPlaceholderDraft(npilotPrefs.placeholder ?? "");
  }, [npilotPrefs.placeholder]);
  const [kelvinModels, setKelvinModels] = useState<string[]>([]);
  const [kelvinPaired, setKelvinPaired] = useState(false);
  const [npilotLocal, setNpilotLocal] = useState<NpilotLocalStatus | null>(null);
  const [extraModels, setExtraModels] = useState<{ value: string; label: string }[]>([]);
  // Model-gateway API key (Azure AI Foundry / any OpenAI-compatible endpoint).
  // The value is NEVER read back into the UI: the password input starts empty,
  // and saving writes it to Windows Credential Manager server-side.
  const [modelKeyDraft, setModelKeyDraft] = useState("");
  const [modelKeyConfigured, setModelKeyConfigured] = useState(false);

  useEffect(() => {
    refreshModelKeyStatus();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const [readiness, setReadiness] = useState<LusiReadiness | null>(null);
  const [lusiAutostart, setLusiAutostart] = useState<string | null>(null);
  const [bundledBox, setBundledBox] = useState(false);
  const [probing, setProbing] = useState(false);
  const [queueHistory, setQueueHistory] = useState<AgenticQueueJob[]>([]);
  const [capMatrix, setCapMatrix] = useState<NaitCapabilityMatrix | null>(null);
  const [bootstrapModels, setBootstrapModels] = useState<LusiBootstrapModel[]>([]);
  const [modelProvisioningId, setModelProvisioningId] = useState<string | null>(null);
  const [modelProvisionNotice, setModelProvisionNotice] = useState<string | null>(null);
  const [runtimeProvisioning, setRuntimeProvisioning] = useState(false);
  const [runtimeProvisionNotice, setRuntimeProvisionNotice] = useState<string | null>(null);
  const [allianceStatus, setAllianceStatus] = useState<AllianceStatusSnapshot | null>(null);
  const [runtimeCatalog, setRuntimeCatalog] = useState<RuntimeCatalogSnapshot | null>(null);
  const [runtimeCatalogLoading, setRuntimeCatalogLoading] = useState(false);
  /** AI-after-sign-in setup panel: "configure later" is a local UI preference,
   *  not a pref write (the wizard owns the persisted onboarding decision). */
  const [aiSetupDeferred, setAiSetupDeferred] = useState<boolean>(() => {
    try {
      return localStorage.getItem(AI_SETUP_DEFERRED_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [aiSetupCheckedAt, setAiSetupCheckedAt] = useState<number | null>(null);

  /** S7 HERO — proactive-observer diagnostics from `NaiNpilotAgentDiagnostics`:
   *  gateway ownership, Hero scheduling gate, cadence and the bounded
   *  observation ring (observe/publish decisions). Lets the user see exactly
   *  why proactive has (or hasn't) fired. */
  const [proactiveDiag, setProactiveDiag] = useState<ProactiveDiag | null>(null);
  const [proactiveDiagError, setProactiveDiagError] = useState<string | null>(null);

  async function refreshProactiveDiag() {
    try {
      const value = await terminalBus.invoke<ProactiveDiag>(TerminalCommand.NaiNpilotAgentDiagnostics);
      setProactiveDiag(value);
      setProactiveDiagError(null);
    } catch (e) {
      setProactiveDiag(null);
      setProactiveDiagError(String(e));
    }
  }

  // The full LUSI Engine readiness envelope (engine + per-lane from the
  // gateway `/v1/health.readiness`). Non-spawning, so it never blocks Settings
  // on a box bootstrap.
  async function refreshReadiness() {
    try {
      const value = await terminalBus.invoke<LusiReadiness>(TerminalCommand.NaiLusiReadiness);
      setReadiness(value);
    } catch {
      setReadiness(null);
    }
  }

  // One click, no technical screens: keep the assistant ready when the user
  // signs in. The native command registers the same per-user logon task the
  // LUSI installer owns; no PowerShell is shown.
  useEffect(() => {
    (async () => {
      try {
        const value = await terminalBus.invoke<{
          autostart?: string;
        }>(TerminalCommand.NaiLusiAutostartStatus);
        setLusiAutostart(String(value.autostart ?? "unavailable"));
      } catch {
        // Older builds do not expose the command yet; leave the button hidden
        // until the next update rather than showing a raw error.
        setLusiAutostart(null);
      }
    })();
  }, []);

  async function keepLusiReady() {
    try {
      const value = await terminalBus.invoke<{
        autostart?: string;
      }>(TerminalCommand.NaiLusiAutostartEnsure);
      setLusiAutostart(String(value.autostart ?? "unavailable"));
    } catch {
      setLusiAutostart("unavailable");
    }
  }

  /// G1 — honest per-lane capability matrix: pure read (no spawn), refreshed
  /// alongside readiness so the "what's available" panel stays truthful.
  async function refreshCapMatrix() {
    try {
      const value = await terminalBus.invoke<NaitCapabilityMatrix>(TerminalCommand.NaiNpilotCapabilityMatrix);
      setCapMatrix(value);
    } catch {
      setCapMatrix(null);
    }
  }

  async function refreshQueueHistory() {
    try {
      const snapshot = await terminalBus.invoke<{
        history?: AgenticQueueJob[];
      }>(TerminalCommand.NaiAgenticQueueList, {});
      setQueueHistory(asArray<AgenticQueueJob>(snapshot?.history));
    } catch {
      setQueueHistory([]);
    }
  }

  async function clearQueueHistory() {
    await terminalBus.invoke(TerminalCommand.NaiAgenticQueueClearHistory, {}).catch(() => {});
    setQueueHistory([]);
  }

  async function refreshBootstrapCatalog() {
    try {
      const cat = await terminalBus.invoke<{
        models?: LusiBootstrapModel[];
      }>(TerminalCommand.NaiLusiBootstrapCatalog);
      setBootstrapModels(asArray<LusiBootstrapModel>(cat?.models));
    } catch {
      setBootstrapModels([]);
    }
  }

  async function refreshAllianceStatus() {
    try {
      const snap = await terminalBus.invoke<AllianceStatusSnapshot>(TerminalCommand.NaiAllianceStatus);
      setAllianceStatus(snap ?? null);
      if (snap?.preferredAlliance) {
        setNpilotPrefs((prev) => {
          if (!prev.preferredAlliance) {
            void terminalBus
              .invoke(TerminalCommand.NaiAllianceSetPreferred, {
                alliance: snap.preferredAlliance,
              })
              .catch(() => {});
          }
          return {
            ...prev,
            preferredAlliance: prev.preferredAlliance || snap.preferredAlliance,
          };
        });
      }
    } catch {
      setAllianceStatus(null);
    }
  }

  async function refreshRuntimeCatalog() {
    setRuntimeCatalogLoading(true);
    try {
      const cat = await terminalBus.invoke<RuntimeCatalogSnapshot>(
        TerminalCommand.NaiNpilotRuntimeCatalog,
      );
      if (cat && Array.isArray(cat.runtimes)) {
        setRuntimeCatalog(cat);
      }
    } catch {
      // keep last known catalog
    } finally {
      setRuntimeCatalogLoading(false);
    }
  }

  async function selectPreferredAlliance(alliance: string) {
    setNpilotPrefs((prev) => ({ ...prev, preferredAlliance: alliance }));
    try {
      const snap = await terminalBus.invoke<AllianceStatusSnapshot>(
        TerminalCommand.NaiAllianceSetPreferred,
        { alliance },
      );
      setAllianceStatus(snap ?? null);
      await refreshRuntimeCatalog();
    } catch (err) {
      console.error("failed to persist preferred alliance", err);
    }
  }

  async function selectExecutionMode(mode: "local" | "cloud") {
    const normalized: "local" | "cloud" = mode === "cloud" ? "cloud" : "local";
    const rawRuntime = (npilotPrefs.runtime ?? "").trim();
    const targetRuntimes = (runtimeCatalog?.runtimes ?? []).filter((r) => r.kind === normalized);
    const runtimeStillValid =
      !rawRuntime ||
      rawRuntime === "auto" ||
      targetRuntimes.some((r) => r.id === rawRuntime);
    await patchNpilot({
      executionMode: normalized,
      ...(runtimeStillValid ? {} : { runtime: "", model: "", reasoningEffort: "" }),
    });
    await refreshRuntimeCatalog();
  }

  async function selectRuntime(runtimeId: string) {
    const normalized = runtimeId.trim() === "auto" ? "" : runtimeId.trim();
    const matched = (runtimeCatalog?.runtimes ?? []).find((r) => r.id === normalized);
    const currentModel = (npilotPrefs.model ?? "").trim();
    const keepModel =
      !normalized ||
      (matched ? matched.models.some((m) => m.id === currentModel) : false);
    const nextModel = keepModel ? currentModel : "";
    const nextEffort = keepModel ? (npilotPrefs.reasoningEffort ?? "") : "";
    const nextAlliance =
      matched?.kind === "cloud" && matched.allianceId ? matched.allianceId : undefined;
    await patchNpilot({
      runtime: normalized,
      model: nextModel,
      reasoningEffort: nextEffort,
      ...(nextAlliance ? { preferredAlliance: nextAlliance } : {}),
    });
    if (nextAlliance) {
      try {
        const snap = await terminalBus.invoke<AllianceStatusSnapshot>(
          TerminalCommand.NaiAllianceSetPreferred,
          { alliance: nextAlliance },
        );
        setAllianceStatus(snap ?? null);
      } catch (err) {
        console.error("failed to persist preferred alliance", err);
      }
    }
  }

  async function selectCatalogModel(modelId: string) {
    const normalized = modelId.trim();
    const matched = catalogModelsForActiveRuntime.find((m) => m.id === normalized);
    const supported = matched?.supportedReasoningLevels ?? [];
    const currentEffort = (npilotPrefs.reasoningEffort ?? "").trim();
    const effortStillValid = supported.some(
      (lvl) => (lvl.effort ?? lvl.id ?? "") === currentEffort,
    );
    const nextEffort = effortStillValid
      ? currentEffort
      : (matched?.defaultReasoningLevel ?? "");
    await patchNpilot({
      model: normalized,
      reasoningEffort: nextEffort,
    });
  }

  async function selectAgentModelWithProvisioning(modelId: string) {
    const entry = bootstrapModels.find((m) => m.id === modelId);
    if (entry && (!entry.installed || !entry.active)) {
      setModelProvisioningId(modelId);
      setModelProvisionNotice(
        entry.installed
          ? t("nai.lusi_activating_model", { model: entry.displayName })
          : t("nai.lusi_downloading_model", { model: entry.displayName }),
      );
      try {
        await terminalBus.invoke(TerminalCommand.NaiLusiProvisionModel, { modelId });
        await patchNpilotAgent({ model: modelId });
        await Promise.all([
          refreshBootstrapCatalog(),
          refreshReadiness(),
          probeLusi(),
          refreshRuntimeCatalog(),
        ]);
        setModelProvisionNotice(t("nai.lusi_model_provisioned", { model: entry.displayName }));
      } catch (err) {
        setModelProvisionNotice(String(err));
      } finally {
        setModelProvisioningId(null);
      }
      return;
    }
    setModelProvisionNotice(null);
    await patchNpilotAgent({ model: modelId });
  }

  async function provisionLusiRuntime() {
    setRuntimeProvisioning(true);
    setRuntimeProvisionNotice(t("nai.lusi_provisioning_runtime"));
    try {
      await terminalBus.invoke(TerminalCommand.NaiLusiProvisionRuntime);
      await Promise.all([
        refreshReadiness(),
        refreshBootstrapCatalog(),
        probeLusi(),
        refreshRuntimeCatalog(),
      ]);
      setRuntimeProvisionNotice(t("nai.lusi_provisioning_runtime_done"));
    } catch (err) {
      setRuntimeProvisionNotice(String(err));
    } finally {
      setRuntimeProvisioning(false);
    }
  }

  async function refresh() {
    const [appList, recentWindows] = await Promise.all([
      terminalBus.invoke(TerminalCommand.NaiApps).catch(() => []),
      invoke(SeelenCommand.WegGetRecentWindows, { limit: 8 }).catch(() => []),
    ]);
    setApps(Array.isArray(appList) ? (appList as unknown as NaiApp[]) : []);
    setRecent(Array.isArray(recentWindows) ? (recentWindows as unknown as RecentWindow[]) : []);
  }

  useEffect(() => {
    void refresh();
    terminalBus
      .invoke(TerminalCommand.NaiPrefsGet)
      .then((prefs) => {
        const dialogs = (prefs as { files?: { dialogs?: typeof filesDialogs } }).files?.dialogs;
        if (dialogs) setFilesDialogs(dialogs);
        const npilot = (prefs as { npilot?: Partial<NpilotPrefs> }).npilot;
        if (npilot) setNpilotPrefs({ ...DEFAULT_NPILOT, ...npilot });
      })
      .catch(() => {});
    terminalBus
      .invoke<{
        kelvin?: { paired?: boolean };
        models?: string[];
        local?: NpilotLocalStatus;
        backend?: string;
        cloudEnabled?: boolean;
        bundledBox?: boolean;
      }>(TerminalCommand.NaiNpilotState)
      .then((s) => {
        setKelvinPaired(s.kelvin?.paired ?? false);
        setKelvinModels(asArray<string>(s.models));
        setNpilotLocal(s.local ?? null);
        setBundledBox(s.bundledBox ?? false);
        setNpilotPrefs((prev) => ({ ...prev, backend: s.backend, cloudEnabled: s.cloudEnabled }));
      })
      .catch(() => {});
    refreshQueueHistory();
    refreshReadiness();
    refreshCapMatrix();
    refreshProactiveDiag();
    refreshBootstrapCatalog();
    refreshAllianceStatus();
    refreshRuntimeCatalog();
  }, []);

  // Keep the per-lane capability matrix (incl. the "Agentic actions (Mastra)"
  // row) in sync as the sidecar transitions starting → ready → down. The label
  // must never sit on a stale "Off" captured before the runtime finished
  // connecting. `NaiNpilotAgentStateChanged` fires on every health change.
  useEffect(() => {
    // Symmetric, idempotent subscribe/unsubscribe (Observer pattern): the
    // event listener is registered synchronously by `subscribe`, but the
    // unlisten handle only resolves asynchronously. `disposed` guards the
    // handler so a post-unmount event never calls `refreshCapMatrix`, and the
    // teardown ALWAYS reaches the real unlistener — whether it resolved before
    // unmount (dispose on cleanup) or after (dispose right when it resolves).
    let unlisten: (() => void) | null = null;
    let disposed = false;
    const dispose = () => {
      if (disposed) return;
      disposed = true;
      unlisten?.();
    };
    terminalBus
      .subscribe(TerminalEvent.NaiNpilotAgentStateChanged, () => {
        if (!disposed) {
          refreshCapMatrix();
          refreshProactiveDiag();
          refreshRuntimeCatalog();
        }
      })
      .then((u) => {
        unlisten = u;
        if (disposed) u(); // unmounted before the handle resolved → dispose now
      })
      .catch(() => {
        /* subscribe rejected: nothing to listen to; the effect is inert */
      });
    return dispose;
  }, []);

  async function patchNpilot(patch: Partial<NpilotPrefs>) {
    const next = { ...npilotPrefs, ...patch };
    setNpilotPrefs(next);
    await terminalBus.invoke(TerminalCommand.NaiPrefsSet, { patch: { npilot: next } }).catch(() => {});
  }

  /** Patch just the agent sub-object (sidecar config). Sends the full `npilot`
   *  object so `NaiPrefsSet`'s deep merge keeps the rest of the composer intact. */
  async function patchNpilotAgent(patch: Partial<NpilotAgentPrefs>) {
    const agent = { ...DEFAULT_NPILOT_AGENT, ...npilotPrefs.agent, ...patch };
    await patchNpilot({ agent });
  }

  /** Models advertised by an explicit base URL (`/v1/models`, OpenAI wire).
   *  Display name maps the on-device Aion Instruct (muffinformer) to its product
   *  name; every other id is shown as-is so the user always picks a friendly
   *  model slug. Loopback-only guard mirrors the sidecar's trust check. */
  async function fetchModelsForBaseUrl(baseUrl: string): Promise<
    { value: string; label: string }[]
  > {
    const normalized = baseUrl.trim().replace(/\/+$/, "");
    if (!normalized) return [];
    try {
      // Fetch SERVER-SIDE so the stored model key is applied (Bearer + api-key)
      // and a private remote gateway (Azure AI Foundry) can list its models
      // instead of returning 401. The secret never enters this webview.
      const res = await terminalBus.invoke<{ models?: string[]; error?: string | null }>(
        TerminalCommand.NaiModelServerModels,
        { baseUrl: normalized },
      );
      if (res?.error) return [];
      return asArray<string>(res?.models).map((id) => ({
        value: id,
        label: /muffinformer/i.test(id)
          ? `Aion Instruct (NPU) — ${id}`
          : /differential_sseproxy/i.test(id)
            ? `NAI Edge Proxy — ${id}`
            : id,
      }));
    } catch {
      return [];
    }
  }

  /** Save (or clear) the model-gateway API key. Write-only: the value is stored
   *  in Windows Credential Manager and never returned to the UI. */
  async function saveModelKey(clear = false) {
    const key = clear ? "" : modelKeyDraft.trim();
    if (!clear && !key) return;
    try {
      await terminalBus.invoke(TerminalCommand.NaiModelApiKeySet, { key });
      setModelKeyDraft("");
      await refreshModelKeyStatus();
      // Refresh the model list now that the key can authenticate.
      const url = npilotPrefs.agent?.baseUrl ?? "";
      if (url) setExtraModels(await fetchModelsForBaseUrl(url));
    } catch (err) {
      console.error("failed to store model api key", err);
    }
  }

  async function refreshModelKeyStatus() {
    try {
      const s = await terminalBus.invoke<{ configured?: boolean }>(
        TerminalCommand.NaiModelApiKeyStatus,
        {},
      );
      setModelKeyConfigured(Boolean(s?.configured));
    } catch {
      setModelKeyConfigured(false);
    }
  }

  /** Wizard backend choice (persisted): bundled LUSI default / Kelvin / auto.
   *  Uses the same command the composer calls; the NaiPrefsChanged broadcast
   *  re-renders both surfaces. */
  async function setBackend(backend: "auto" | "local" | "kelvin") {
    setNpilotPrefs((prev) => ({ ...prev, backend }));
    await terminalBus
      .invoke(TerminalCommand.NaiNpilotSetBackend, {
        backend,
        cloudEnabled: npilotPrefs.cloudEnabled ?? false,
      })
      .catch(() => {});
  }

  /** Re-check the external LUSI Host discovery and refresh every status surface
   *  the AI setup panel reads. This is the real "Try again": it never repeats a
   *  blind autostart request, it re-reads discovery + readiness + capability
   *  matrix + gateway key state and surfaces whatever is actually blocking. */
  async function probeLusi() {
    setProbing(true);
    try {
      const result = await terminalBus.invoke<{
        local?: NpilotLocalStatus;
        bundledBox?: boolean;
      }>(TerminalCommand.NaiNpilotBackendProbe);
      setNpilotLocal(result.local ?? null);
      setBundledBox(result.bundledBox ?? false);
      await Promise.all([
        refreshReadiness(),
        refreshCapMatrix(),
        refreshModelKeyStatus(),
        refreshRuntimeCatalog(),
      ]);
      setAiSetupCheckedAt(Date.now());
    } catch {
      // Optional extension unavailable in OSS-only mode
    } finally {
      setProbing(false);
    }
  }

  /** Open the existing Advanced / Diagnostics disclosure and scroll to it. */
  function openAiAdvanced() {
    const runtime = document.getElementById("nai-agent-runtime") as HTMLDetailsElement | null;
    const details = document.getElementById("nai-npilot-advanced") as HTMLDetailsElement | null;
    if (runtime) runtime.open = true;
    if (!details) return;
    details.open = true;
    details.scrollIntoView({ behavior: "smooth", block: "start" });
  }

  function deferAiSetup() {
    setAiSetupDeferred(true);
    try {
      localStorage.setItem(AI_SETUP_DEFERRED_KEY, "1");
    } catch {
      // Private/storage-disabled webview: the in-memory state is enough.
    }
  }

  function reopenAiSetup() {
    setAiSetupDeferred(false);
    try {
      localStorage.removeItem(AI_SETUP_DEFERRED_KEY);
    } catch {
      // ignore
    }
  }

  async function patchFilesDialogs(patch: Partial<typeof filesDialogs>) {
    const next = { ...filesDialogs, ...patch };
    setFilesDialogs(next);
    // NaiPrefsSet re-applies the HKCU CLSID registration when the patch
    // touches the `files` section, so toggles take effect immediately.
    await terminalBus.invoke(TerminalCommand.NaiPrefsSet, { patch: { files: { dialogs: next } } }).catch(() => {});
  }

  function togglePin(id: string) {
    const next = pinned.includes(id) ? pinned.filter((p) => p !== id) : [...pinned, id];
    localStorage.setItem(PINNED_KEY, JSON.stringify(next));
    setPinned(next);
  }

  async function launchApp(id: string) {
    await terminalBus.invoke(TerminalCommand.NaiLaunch, { id }).catch(() => {});
    refresh();
  }

  async function focusWindow(hwnd: number) {
    await invoke(SeelenCommand.WegFocusWindow, { identification: String(hwnd) });
  }

  const pinnedApps = asArray<NaiApp>(apps).filter((app) => pinned.includes(app.id));

  // ---- AI-after-sign-in truth -------------------------------------------------
  // The assistant is optional and must not look broken just because a PC has no
  // NPU. A local LUSI host, a CPU/GPU fallback and an OpenAI-compatible gateway
  // are all valid states; only a missing engine with no gateway is a blocker.
  const engineReachable = Boolean(npilotLocal?.reachable) || readiness?.engine?.state === "ready";
  const lusiStarting = Boolean(npilotLocal?.booting) || readiness?.engine?.state === "starting";
  const lusiInstalled = lusiAutostart !== null && lusiAutostart !== "unavailable";
  const engineInstalled = bundledBox || engineReachable || lusiStarting || lusiInstalled;
  const gatewayConfigured = Boolean(npilotPrefs.agent?.baseUrl?.trim()) || kelvinPaired;
  const engineDevices = [
    ...Object.values(readiness?.lanes ?? {}).flatMap((lane) => (lane.device ? [lane.device] : [])),
    ...(npilotLocal?.sttDevice ? [npilotLocal.sttDevice] : []),
  ];
  const uniqueDevices = Array.from(new Set(engineDevices));
  const hasNpu = uniqueDevices.some((device) => /npu|neural/i.test(device));
  const chatLane = readiness?.lanes?.chat;
  const chatBlocked = Boolean(chatLane && chatLane.state === "blocked" && !chatLane.ok);
  const engineError = readiness?.engine?.ok === false &&
      readiness.engine.state !== "unknown" &&
      readiness.engine.state !== "starting"
    ? readiness.engine.detail || readiness.engine.code || null
    : null;
  const localChatReady = engineReachable && !engineError && !chatBlocked &&
    (Boolean(chatLane?.ok) || (npilotLocal?.models?.length ?? 0) > 0);
  const laneErrorText = readiness?.laneErrors && Object.keys(readiness.laneErrors).length > 0
    ? Object.entries(readiness.laneErrors).map(([key, value]) => `${key}: ${value}`).join(" · ")
    : null;

  let aiSetupBlocker: string | null = null;
  if (!localChatReady && !gatewayConfigured && !lusiStarting) {
    if (engineError) {
      aiSetupBlocker = t("nai.ai_setup_blocker_engine", { detail: engineError });
    } else if (engineReachable && chatBlocked) {
      aiSetupBlocker = t("nai.ai_setup_blocker_chat", {
        detail: chatLane?.detail || t("nai.ready_blocked"),
      });
    } else if (engineReachable) {
      aiSetupBlocker = t("nai.ai_setup_blocker_no_model");
    } else if (!engineInstalled) {
      aiSetupBlocker = t("nai.ai_setup_blocker_not_installed");
    } else {
      aiSetupBlocker = t("nai.ai_setup_blocker_not_running");
    }
    if (laneErrorText && engineReachable) {
      aiSetupBlocker = `${aiSetupBlocker} — ${laneErrorText}`;
    }
  }

  const aiSetupStatusText = lusiStarting
    ? t("nai.npilot_starting")
    : localChatReady
    ? t("nai.ready_ok")
    : gatewayConfigured
    ? t("nai.ai_setup_state_gateway")
    : aiSetupBlocker
    ? t("nai.ai_setup_state_attention")
    : t("nai.ai_setup_state_off");
  const aiSetupStatusClass = lusiStarting
    ? cs.stateWarn
    : localChatReady
    ? cs.stateOk
    : gatewayConfigured
    ? cs.stateWarn
    : aiSetupBlocker
    ? cs.stateErr
    : cs.stateWarn;

  const activeExecutionMode: "local" | "cloud" = npilotPrefs.executionMode === "cloud"
    ? "cloud"
    : "local";
  const catalogRuntimes = asArray<RuntimeCatalogEntry>(runtimeCatalog?.runtimes);
  const runtimesForMode = catalogRuntimes.filter((r) => r.kind === activeExecutionMode);
  const selectedRuntimeId = (() => {
    const raw = (npilotPrefs.runtime ?? runtimeCatalog?.selectedRuntime ?? "").trim();
    if (!raw || raw === "auto") return "";
    if (runtimesForMode.length > 0) {
      return runtimesForMode.some((r) => r.id === raw) ? raw : "";
    }
    return raw;
  })();
  const effectiveRuntimeEntry: RuntimeCatalogEntry | null = (() => {
    if (!runtimesForMode.length) return null;
    if (selectedRuntimeId) {
      return runtimesForMode.find((r) => r.id === selectedRuntimeId) ?? null;
    }
    if (activeExecutionMode === "cloud") {
      const preferred = (npilotPrefs.preferredAlliance || runtimeCatalog?.preferredAlliance || "").trim();
      if (preferred) {
        const match = runtimesForMode.find((r) => r.allianceId === preferred);
        if (match) return match;
      }
      return runtimesForMode.find((r) => r.ready) ?? null;
    }
    return (
      runtimesForMode.find((r) => r.id === "lusi" && r.ready) ??
      runtimesForMode.find((r) => r.ready) ??
      runtimesForMode.find((r) => r.id === "lusi") ??
      null
    );
  })();
  const catalogModelsForActiveRuntime = effectiveRuntimeEntry?.models ?? [];
  const selectedCatalogModelObj = npilotPrefs.model
    ? catalogModelsForActiveRuntime.find((m) => m.id === npilotPrefs.model)
    : catalogModelsForActiveRuntime[0];
  const reasoningLevelsForSelectedModel = selectedCatalogModelObj?.supportedReasoningLevels ?? [];

  function formatRuntimeStatusTag(rt: RuntimeCatalogEntry): string {
    if (!rt.installed) return "Not installed";
    if (rt.authPresent === false && !runtimeCatalog?.apiConfigured) return "Auth needed";
    if (!rt.ready) return "Unavailable";
    return "Ready";
  }

  const selectedRuntimeNote = (() => {
    if (!runtimeCatalog || !runtimesForMode.length) return null;
    if (selectedRuntimeId) {
      const rt = runtimesForMode.find((r) => r.id === selectedRuntimeId);
      if (!rt) return null;
      if (!rt.installed) return `${rt.label}: CLI/runtime not installed on this device.`;
      if (rt.authPresent === false && !runtimeCatalog.apiConfigured) {
        return `${rt.label}: installed, sign-in / authentication required.`;
      }
      if (!rt.ready) return `${rt.label}: currently unavailable.`;
      const modelCount = rt.models?.length ?? 0;
      return `${rt.label}: ready (${modelCount} model${modelCount === 1 ? "" : "s"}).`;
    }
    const readyRuntimes = runtimesForMode.filter((r) => r.ready);
    if (!readyRuntimes.length) {
      return activeExecutionMode === "cloud"
        ? "No cloud runtime is installed and authenticated yet."
        : "No local runtime ready (LUSI / Kelvin offline).";
    }
    return `Auto (${readyRuntimes.map((r) => r.label).join(", ")})`;
  })();

  return (
    <>
      <div className={cs.hero}>
        <h1>NAI OS</h1>
        <p>{t("nai.tagline")}</p>
        <div className={cs.heroActions}>
          <Button type="primary" href="https://www.nai-haus.com" target="_blank">
            {t("connections.kelvin.title")}
          </Button>
          <Button href="https://www.nai-haus.com" target="_blank">
            {t("nai.open_cast_experimental")}
          </Button>
        </div>
      </div>

      <section className={cs.group}>
        <h2>{t("nai.nai_apps")}</h2>
        {!apps && <Skeleton active paragraph={{ rows: 3 }} />}
        <div className={cs.cards}>
          {asArray<NaiApp>(apps).map((app) => {
            const runningPids = app.runningPids ?? [];
            const isInstalled = Boolean(app.path || app.installed);
            return (
              <div key={app.id} className={cs.card}>
                <div className={cs.cardHeader}>
                  <b>{app.name}</b>
                  {runningPids.length > 0 && <span className={cs.badge}>●</span>}
                </div>
                <p className={cs.cardDesc}>{app.description ?? app.category ?? ""}</p>
                <div className={cs.cardFooter}>
                  <span className={cs.state}>
                    {isInstalled ? (runningPids.length ? t("nai.running") : t("nai.installed")) : t("nai.not_installed")}
                  </span>
                  <div>
                    <Button size="small" onClick={() => togglePin(app.id)}>
                      {pinned.includes(app.id) ? "★" : "☆"}
                    </Button>
                    <Button
                      size="small"
                      type="primary"
                      disabled={!isInstalled}
                      onClick={() => launchApp(app.id)}
                    >
                      {t("open")}
                    </Button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      </section>

      <ToolbarWidgetsComposer />

      {pinnedApps.length > 0 && (
        <section className={cs.group}>
          <h2>{t("nai.pinned")}</h2>
          <div className={cs.rows}>
            {pinnedApps.map((app) => (
              <div key={app.id} className={cs.row}>
                <span>{app.name}</span>
                <Button size="small" disabled={!(app.path || app.installed)} onClick={() => launchApp(app.id)}>
                  {t("open")}
                </Button>
              </div>
            ))}
          </div>
        </section>
      )}

      {recent.length > 0 && (
        <section className={cs.group}>
          <h2>{t("nai.recent")}</h2>
          <div className={cs.rows}>
            {recent.map((w) => (
              <div key={w.hwnd} className={cs.row}>
                <span title={w.title}>{w.displayTitle || w.title}</span>
                <Button size="small" onClick={() => focusWindow(w.hwnd)}>
                  {t("open")}
                </Button>
              </div>
            ))}
          </div>
        </section>
      )}

      <section className={cs.group}>
        <h2>{t("nai.files_dialogs")}</h2>
        <p className={cs.meta}>{t("nai.files_dialogs_desc")}</p>
        <div className={cs.rows}>
          <div className={cs.row}>
            <span>{t("nai.files_dialogs_open")}</span>
            <Switch
              checked={filesDialogs.openDialog}
              onChange={(v) => patchFilesDialogs({ openDialog: v })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.files_dialogs_save")}</span>
            <Switch
              checked={filesDialogs.saveDialog}
              onChange={(v) => patchFilesDialogs({ saveDialog: v })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.files_dialogs_folder")}</span>
            <Switch
              checked={filesDialogs.folderPicker}
              onChange={(v) => patchFilesDialogs({ folderPicker: v })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.files_dialogs_legacy")}</span>
            <Switch
              checked={filesDialogs.legacyDialogs}
              onChange={(v) => patchFilesDialogs({ legacyDialogs: v })}
            />
          </div>
        </div>
        <p className={cs.meta}>{t("nai.files_dialogs_open_desc")}</p>
        <p className={cs.meta}>{t("nai.files_dialogs_save_desc")}</p>
        <p className={cs.meta}>{t("nai.files_dialogs_folder_desc")}</p>
        <p className={cs.meta}>{t("nai.files_dialogs_legacy_desc")}</p>
      </section>

      <section className={cs.group}>
        <h2>{t("nai.npilot")}</h2>
        <p className={cs.meta}>{t("nai.npilot_desc")}</p>
        <div className={cs.rows}>
          <div className={cs.row}>
            <span>{t("nai.npilot_enabled")}</span>
            <Switch checked={npilotPrefs.enabled} onChange={(v) => patchNpilot({ enabled: v })} />
          </div>
          <div className={cs.row}>
            <span>{t("nai.npilot_side")}</span>
            <Select
              value={npilotPrefs.side}
              style={{ width: 140 }}
              disabled={!npilotPrefs.enabled}
              options={[
                { value: "left", label: t("nai.npilot_side_left") },
                { value: "center", label: t("nai.npilot_side_center") },
                { value: "right", label: t("nai.npilot_side_right") },
              ]}
              onChange={(v) => patchNpilot({ side: v })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.npilot_width")}</span>
            <InputNumber
              min={140}
              max={520}
              value={npilotPrefs.width}
              disabled={!npilotPrefs.enabled}
              onChange={(v) => v != null && patchNpilot({ width: v })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.npilot_placeholder")}</span>
            <Input
              value={placeholderDraft}
              disabled={!npilotPrefs.enabled}
              style={{ width: 220 }}
              onChange={(e) => setPlaceholderDraft(e.currentTarget.value)}
              onBlur={() => {
                if (placeholderDraft !== (npilotPrefs.placeholder ?? "")) {
                  patchNpilot({ placeholder: placeholderDraft });
                }
              }}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.npilot_voice")}</span>
            <Switch
              checked={npilotPrefs.voiceEnabled}
              disabled={!npilotPrefs.enabled}
              onChange={(v) => patchNpilot({ voiceEnabled: v })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_voice_hint")}</p>
          <div className={cs.row}>
            <span>{t("nai.npilot_vision")}</span>
            <Switch
              checked={npilotPrefs.visionEnabled}
              disabled={!npilotPrefs.enabled}
              onChange={(v) => patchNpilot({ visionEnabled: v })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_vision_hint")}</p>
          <div className={cs.row}>
            <span>{t("nai.npilot_proactive")}</span>
            <Switch
              checked={npilotPrefs.proactiveEnabled ?? true}
              disabled={!npilotPrefs.enabled || !npilotPrefs.visionEnabled}
              onChange={(enabled) => patchNpilot({ proactiveEnabled: enabled })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_proactive_hint")}</p>
          {/* S7 HERO override: force the proactive loop live even when the
              local/loopback model gate would otherwise back it off ("I enabled it
              and nothing ever happens" escape hatch). */}
          <div className={cs.row}>
            <span>{t("nai.npilot_proactive_force")}</span>
            <Switch
              checked={npilotPrefs.proactiveForce ?? false}
              disabled={!npilotPrefs.enabled || !npilotPrefs.proactiveEnabled}
              onChange={(v) => patchNpilot({ proactiveForce: v })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_proactive_force_hint")}</p>
          <div className={cs.row}>
            <span>{t("nai.npilot_verbosity")}</span>
            <Select
              value={npilotPrefs.responseVerbosity ?? "balanced"}
              disabled={!npilotPrefs.enabled}
              style={{ width: 210 }}
              options={(["signal", "brief", "balanced", "detailed", "narrative"] as const).map(
                (value) => ({ value, label: t(`nai.npilot_verbosity_${value}`) }),
              )}
              onChange={(v) => patchNpilot({ responseVerbosity: v as NpilotPrefs["responseVerbosity"] })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_verbosity_hint")}</p>
          <div className={cs.row}>
            <span>{t("nai.npilot_personality")}</span>
            <Select
              value={npilotPrefs.personality ?? "playful"}
              disabled={!npilotPrefs.enabled}
              style={{ width: 210 }}
              options={(["professional", "dry", "playful", "gossip"] as const).map(
                (value) => ({ value, label: t(`nai.npilot_personality_${value}`) }),
              )}
              onChange={(v) => patchNpilot({ personality: v as NpilotPrefs["personality"] })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.npilot_proactive_frequency")}</span>
            <Select
              value={npilotPrefs.proactiveFrequency ?? "adaptive"}
              disabled={!npilotPrefs.enabled || !npilotPrefs.proactiveEnabled}
              style={{ width: 210 }}
              options={(["off", "important", "adaptive", "frequent"] as const).map(
                (value) => ({ value, label: t(`nai.npilot_frequency_${value}`) }),
              )}
              onChange={(v) => patchNpilot({ proactiveFrequency: v as NpilotPrefs["proactiveFrequency"] })}
            />
          </div>
          <div className={cs.row}>
            <span>{t("nai.npilot_context_scope")}</span>
            <Select
              value={npilotPrefs.contextScope ?? "semantic"}
              disabled={!npilotPrefs.enabled}
              style={{ width: 210 }}
              options={(["apps", "windows", "semantic"] as const).map(
                (value) => ({ value, label: t(`nai.npilot_context_${value}`) }),
              )}
              onChange={(v) => patchNpilot({ contextScope: v as NpilotPrefs["contextScope"] })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_context_hint")}</p>
          <div className={cs.row}>
            <span>Execution mode</span>
            <Select
              value={activeExecutionMode}
              disabled={!npilotPrefs.enabled}
              style={{ width: 210 }}
              options={[
                { value: "local", label: "Local (On-Device / LUSI / Kelvin)" },
                { value: "cloud", label: "Cloud (Codex / Claude / Qwen / Antigravity)" },
              ]}
              onChange={(v) => void selectExecutionMode(v === "cloud" ? "cloud" : "local")}
            />
          </div>
          <div className={cs.row}>
            <span>Runtime</span>
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
              <Select
                value={selectedRuntimeId}
                disabled={!npilotPrefs.enabled}
                style={{ width: 220 }}
                options={[
                  { value: "", label: "Auto" },
                  ...runtimesForMode.map((rt) => ({
                    value: rt.id,
                    label: `${rt.label} (${formatRuntimeStatusTag(rt)})`,
                  })),
                ]}
                onChange={(v) => void selectRuntime(String(v ?? ""))}
              />
              <Button
                size="small"
                loading={runtimeCatalogLoading}
                disabled={!npilotPrefs.enabled}
                onClick={() => void refreshRuntimeCatalog()}
              >
                {t("nai.refresh")}
              </Button>
            </div>
          </div>
          {selectedRuntimeNote && <p className={cs.meta}>{selectedRuntimeNote}</p>}
          {runtimesForMode.length > 0 && (
            <p className={cs.meta}>
              {runtimesForMode
                .map((rt) => {
                  const auth = rt.authPresent === false && !runtimeCatalog?.apiConfigured
                    ? "auth needed"
                    : rt.authPresent
                    ? "auth ok"
                    : "no auth";
                  return `${rt.label}: ${rt.installed ? "installed" : "not installed"} · ${auth}`;
                })
                .join(" | ")}
            </p>
          )}
          <div className={cs.row}>
            <span>{t("nai.npilot_model")}</span>
            <ModelPicker
              value={npilotPrefs.model ?? ""}
              disabled={!npilotPrefs.enabled}
              placeholder={t("nai.npilot_model_auto")}
              onCommit={(model) => void selectCatalogModel(model)}
              options={[
                ...(catalogModelsForActiveRuntime.length
                  ? [{
                    label: effectiveRuntimeEntry?.label ?? "Discovered models",
                    options: catalogModelsForActiveRuntime.map((m) => ({
                      value: m.id,
                      label: m.label && m.label !== m.id
                        ? `${m.label} (${m.id})`
                        : /muffinformer/i.test(m.id)
                        ? `Aion Instruct (NPU) — ${m.id}`
                        : m.id,
                    })),
                  }]
                  : activeExecutionMode === "local"
                  ? [{
                    label: t("nai.npilot_local_models"),
                    options: asArray<string>(npilotLocal?.models).map((m) => ({
                      value: m,
                      // The bundled Aion Instruct backend (muffinformer) is the
                      // on-device NPU chat model — surface it by its product name
                      // so the drop-down always reflects "Aion" when on Aion.
                      label: /muffinformer/i.test(m) ? `Aion Instruct (NPU) — ${m}` : m,
                    })),
                  }]
                  : []),
                ...(activeExecutionMode === "local" && !selectedRuntimeId && asArray(kelvinModels).length
                  ? [{
                    label: t("nai.npilot_kelvin_models"),
                    options: asArray<string>(kelvinModels).map((m) => ({ value: m, label: m })),
                  }]
                  : []),
                ...(npilotPrefs.model &&
                !catalogModelsForActiveRuntime.some((m) => m.id === npilotPrefs.model) &&
                !(activeExecutionMode === "local" && asArray<string>(npilotLocal?.models).includes(npilotPrefs.model)) &&
                !(activeExecutionMode === "local" && asArray<string>(kelvinModels).includes(npilotPrefs.model))
                  ? [{
                    label: t("nai.npilot_agent_model_endpoint"),
                    options: [{ value: npilotPrefs.model, label: npilotPrefs.model }],
                  }]
                  : []),
              ]}
            />
          </div>
          {(reasoningLevelsForSelectedModel.length > 0 || Boolean(npilotPrefs.reasoningEffort)) && (
            <div className={cs.row}>
              <span>Reasoning effort</span>
              <Select
                value={npilotPrefs.reasoningEffort ?? ""}
                disabled={!npilotPrefs.enabled}
                style={{ width: 210 }}
                options={[
                  { value: "", label: "Auto" },
                  ...reasoningLevelsForSelectedModel
                    .map((lvl) => {
                      const val = lvl.effort ?? lvl.id ?? "";
                      return val
                        ? {
                          value: val,
                          label: lvl.description
                            ? `${lvl.label || val} — ${lvl.description}`
                            : (lvl.label || val),
                        }
                        : null;
                    })
                    .filter((opt): opt is { value: string; label: string } => opt !== null),
                  ...(npilotPrefs.reasoningEffort &&
                  !reasoningLevelsForSelectedModel.some(
                    (lvl) => (lvl.effort ?? lvl.id ?? "") === npilotPrefs.reasoningEffort,
                  )
                    ? [{ value: npilotPrefs.reasoningEffort, label: npilotPrefs.reasoningEffort }]
                    : []),
                ]}
                onChange={(v) => void patchNpilot({ reasoningEffort: String(v ?? "") })}
              />
            </div>
          )}
          {/* Backend wizard: bundled LUSI (default, NPU-first) vs Kelvin vs auto. */}
          <div className={cs.row}>
            <span>{t("nai.npilot_backend")}</span>
            <Select
              value={npilotPrefs.backend ?? "auto"}
              style={{ width: 180 }}
              disabled={!npilotPrefs.enabled}
              options={[
                { value: "auto", label: t("nai.npilot_backend_auto") },
                { value: "local", label: t("nai.npilot_backend_local") },
                { value: "kelvin", label: t("nai.npilot_backend_kelvin") },
              ]}
              onChange={(v) => setBackend(v as "auto" | "local" | "kelvin")}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_backend_hint")}</p>
          {
            /* Cloud boost: an optional labeled provider boost. Move here from the
              flyout (it is configuration, not assistant content). */
          }
          <div className={cs.row}>
            <span>{t("nai.npilot_cloud_boost")}</span>
            <Switch
              checked={npilotPrefs.cloudEnabled ?? false}
              disabled={!npilotPrefs.enabled}
              onChange={(v) => patchNpilot({ cloudEnabled: v })}
            />
          </div>
          <p className={cs.meta}>{t("nai.npilot_cloud_boost_hint")}</p>
          {/* Search result cap, consumed by the composer/web search. */}
          <div className={cs.row}>
            <span>{t("nai.npilot_max_results")}</span>
            <InputNumber
              min={1}
              max={30}
              value={npilotPrefs.maxResults ?? 6}
              disabled={!npilotPrefs.enabled}
              onChange={(v) => v != null && patchNpilot({ maxResults: v })}
            />
          </div>
          {/* Mastra agent runtime (NP-008/009) — mastered OFF by default. */}
          <details id="nai-agent-runtime" className={cs.advanced} open={false}>
            <summary>{t("nai.npilot_agent")}</summary>
            <p className={cs.meta}>{t("nai.npilot_agent_desc")}</p>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_enabled")}</span>
              <Switch
                checked={npilotPrefs.agent?.enabled ?? false}
                disabled={!npilotPrefs.enabled}
                onChange={(v) => patchNpilotAgent({ enabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_preferred_alliance")}</span>
              <Select
                style={{ width: 240 }}
                value={npilotPrefs.preferredAlliance || allianceStatus?.preferredAlliance || undefined}
                placeholder={t("nai.npilot_preferred_alliance_placeholder")}
                disabled={!npilotPrefs.enabled}
                onChange={(v) => void selectPreferredAlliance(String(v))}
                options={(allianceStatus?.alliances ?? [
                  { id: "chatgpt", label: "ChatGPT / Codex", desktopInstalled: false, cliInstalled: false, apiConfigured: false, ready: false },
                  { id: "claude", label: "Claude / Claude Code", desktopInstalled: false, cliInstalled: false, apiConfigured: false, ready: false },
                  { id: "qwen", label: "Qwen / Qwen Code", desktopInstalled: false, cliInstalled: false, apiConfigured: false, ready: false },
                  { id: "antigravity", label: "Antigravity 2.0 Desktop", desktopInstalled: false, cliInstalled: false, apiConfigured: false, ready: false },
                ]).map((a) => ({
                  value: a.id,
                  label: a.cliInstalled
                    ? `${a.label} (${a.cliName} CLI ready)`
                    : a.desktopInstalled
                    ? `${a.label} (Desktop)`
                    : a.label,
                }))}
              />
            </div>
            <p className={cs.meta}>{t("nai.npilot_preferred_alliance_hint")}</p>
            {/* Single shared endpoint (Settings exposes base URL → /v1/models →
                model dropdown). This drives BOTH the agent brain and the flyout
                chat, so the two paths can never drift to different servers. */}
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_model_base_url")}</span>
              <Input
                style={{ width: 240 }}
                value={npilotPrefs.agent?.baseUrl ?? ""}
                placeholder="Auto (local Aion)"
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onBlur={async (e) => {
                  const url = (e.target as HTMLInputElement).value.trim();
                  await patchNpilotAgent({ baseUrl: url });
                  if (url) {
                    const models = await fetchModelsForBaseUrl(url);
                    setExtraModels(models);
                    // UX guard against the "baseUrl set but model blank → agent
                    // hangs" trap: if no model is chosen and the endpoint
                    // advertises exactly ONE model, auto-select it so the agent
                    // always has a valid NAI_MODEL_ID.
                    if (!npilotPrefs.agent?.model && models.length === 1) {
                      const only = models[0];
                      if (only) await patchNpilotAgent({ model: only.value });
                    }
                  } else {
                    setExtraModels([]);
                  }
                }}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_model")}</span>
              <ModelPicker
                value={npilotPrefs.agent?.model ?? ""}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled || modelProvisioningId !== null}
                placeholder={t("nai.npilot_agent_model_auto")}
                onCommit={(model) => void selectAgentModelWithProvisioning(model)}
                options={[
                  {
                    label: t("nai.npilot_agent_model_auto"),
                    options: [{ value: "", label: t("nai.npilot_agent_model_auto") }],
                  },
                  ...(bootstrapModels.length
                    ? [{
                        label: t("nai.lusi_bootstrap_models"),
                        options: bootstrapModels.map((m) => {
                          const sizeMiB = m.sizeBytes ? Math.round(m.sizeBytes / (1024 * 1024)) : null;
                          const tag = m.active
                            ? t("nai.lusi_model_active")
                            : m.installed
                            ? t("nai.lusi_model_installed")
                            : sizeMiB
                            ? t("nai.lusi_model_download_size", { size: sizeMiB })
                            : t("nai.lusi_model_download");
                          return {
                            value: m.id,
                            label: `${m.displayName} · ${tag}`,
                          };
                        }),
                      }]
                    : []),
                  ...(extraModels.length
                    ? [{
                        label: t("nai.npilot_agent_model_endpoint"),
                        options: extraModels,
                      }]
                    : []),
                  // Keep the configured model selectable even when the endpoint
                  // is unreachable or unauthenticated (otherwise the dropdown
                  // shows the value but offers no matching option). The picker
                  // also accepts a model id typed by hand.
                  ...(npilotPrefs.agent?.model &&
                  !extraModels.some((m) => m.value === npilotPrefs.agent?.model) &&
                  !bootstrapModels.some((m) => m.id === npilotPrefs.agent?.model)
                    ? [{
                        label: t("nai.npilot_agent_model_endpoint"),
                        options: [
                          { value: npilotPrefs.agent.model, label: npilotPrefs.agent.model },
                        ],
                      }]
                    : []),
                  {
                    label: t("nai.npilot_local_models"),
                    options: asArray<string>(npilotLocal?.models)
                      .filter((m) => !asArray<LusiBootstrapModel>(bootstrapModels).some((bm) => bm.id === m))
                      .map((m) => ({
                        value: m,
                        label: /muffinformer/i.test(m) ? `Aion Instruct (NPU) — ${m}` : m,
                      })),
                  },
                ]}
              />
            </div>
            {(modelProvisioningId || modelProvisionNotice) && (
              <p className={cs.meta}>
                {modelProvisioningId ? `${modelProvisionNotice ?? ""}…` : modelProvisionNotice}
              </p>
            )}
            <p className={cs.meta}>{t("nai.npilot_agent_model_hint")}</p>
            {/* API key for the model gateway. Write-only: stored in Windows
                Credential Manager server-side; the UI only learns configured
                yes/no. Used by BOTH the agent brain and the flyout chat. */}
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_model_api_key")}</span>
              <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <Input.Password
                  style={{ width: 220 }}
                  value={modelKeyDraft}
                  placeholder={
                    modelKeyConfigured
                      ? "•••••••• configured"
                      : t("nai.npilot_agent_model_api_key_placeholder")
                  }
                  disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                  onChange={(e) => setModelKeyDraft((e.target as HTMLInputElement).value)}
                  onPressEnter={() => saveModelKey()}
                />
                <Button size="small" disabled={!modelKeyDraft} onClick={() => saveModelKey()}>
                  {t("nai.save")}
                </Button>
                {modelKeyConfigured && (
                  <Button size="small" danger onClick={() => saveModelKey(true)}>
                    {t("nai.clear")}
                  </Button>
                )}
              </div>
            </div>
            <p className={cs.meta}>{t("nai.npilot_agent_model_api_key_hint")}</p>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_youtube")}</span>
              <Switch
                checked={npilotPrefs.agent?.youtubeEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ youtubeEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_web")}</span>
              <Switch
                checked={npilotPrefs.agent?.webEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ webEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_media")}</span>
              <Switch
                checked={npilotPrefs.agent?.mediaEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ mediaEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_cast")}</span>
              <Switch
                checked={npilotPrefs.agent?.castEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ castEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_store")}</span>
              <Switch
                checked={npilotPrefs.agent?.storeEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ storeEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_vision")}</span>
              <Switch
                checked={npilotPrefs.agent?.visionEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ visionEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_mcp")}</span>
              <Switch
                checked={npilotPrefs.agent?.mcpEnabled ?? false}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ mcpEnabled: v })}
              />
            </div>
            <div className={cs.row}>
              <span>{t("nai.npilot_agent_skills")}</span>
              <Switch
                checked={npilotPrefs.agent?.skillsEnabled ?? true}
                disabled={!npilotPrefs.enabled || !npilotPrefs.agent?.enabled}
                onChange={(v) => patchNpilotAgent({ skillsEnabled: v })}
              />
            </div>
            <p className={cs.meta}>{t("nai.npilot_agent_hint")}</p>
          </details>
          {
            /* S7 HERO — Proactive Observer debug panel: gateway ownership +
               Hero scheduling gate + cadence + the bounded observation ring.
               Renders live from `NaiNpilotAgentDiagnostics` (no new binding, so
               it works across builds without a bindings regen). */
          }
          <details className={cs.advanced} open={false}>
            <summary>{t("nai.npilot_proactive_debug_title")}</summary>
            <p className={cs.meta}>{t("nai.npilot_proactive_debug_desc")}</p>
            <div className={cs.row}>
              <span>{t("nai.npilot_proactive_debug_refresh")}</span>
              <Button size="small" onClick={() => void refreshProactiveDiag()}>
                {t("nai.refresh")}
              </Button>
            </div>
            {proactiveDiagError && <p className={cs.meta}>{proactiveDiagError}</p>}
            {proactiveDiag && (
              <div className={cs.rows}>
                <div className={cs.row}>
                  <span>{t("nai.npilot_proactive_debug_owned")}</span>
                  <span className={`${cs.state} ${proactiveDiag.gatewayOwned ? cs.stateOk : cs.stateWarn}`}>
                    {proactiveDiag.gatewayOwned ? t("nai.yes") : t("nai.no")}
                  </span>
                </div>
                <div className={cs.row}>
                  <span>{t("nai.npilot_proactive_debug_hero")}</span>
                  <span className={`${cs.state} ${proactiveDiag.hero?.enabled ? cs.stateOk : cs.stateMuted}`}>
                    {proactiveDiag.hero?.enabled ? t("nai.enabled") : t("nai.disabled")}
                  </span>
                </div>
                {proactiveDiag.hero && (
                  <div className={cs.row}>
                    <span>{t("nai.npilot_proactive_debug_gate")}</span>
                    <span className={cs.meta}>
                      {t("nai.npilot_proactive_debug_force")} {proactiveDiag.hero.forceOverride ? t("nai.yes") : t("nai.no")}
                      {" · "}
                      {t("nai.npilot_proactive_debug_local")} {proactiveDiag.hero.localModelCandidate ? t("nai.yes") : t("nai.no")}
                      {" · "}
                      {proactiveDiag.hero.gated
                        ? t("nai.npilot_proactive_debug_gated")
                        : t("nai.npilot_proactive_debug_ungated")}
                    </span>
                  </div>
                )}
                {proactiveDiag.hero && (
                  <div className={cs.row}>
                    <span>{t("nai.npilot_proactive_debug_cadence")}</span>
                    <span className={cs.meta}>
                      {proactiveDiag.hero.cadenceMs
                        ? `${(proactiveDiag.hero.cadenceMs / 1000).toFixed(1)}s`
                        : t("nai.off")}
                      {proactiveDiag.hero.modelId ? ` · ${proactiveDiag.hero.modelId}` : ""}
                    </span>
                  </div>
                )}
                {(proactiveDiag.observations?.length ?? 0) === 0 && (
                  <p className={cs.meta}>{t("nai.npilot_proactive_debug_empty")}</p>
                )}
                {asArray<{ ts?: number; kind?: string; title?: string; detail?: string }>(proactiveDiag.observations)
                  .slice(-24)
                  .reverse()
                  .map((obs, i) => (
                    <div key={`${obs.ts}-${i}`} className={cs.row}>
                      <span className={cs.meta}>
                        {obs.ts
                          ? new Date(obs.ts).toLocaleTimeString()
                          : "—"}
                        {" "}
                        <b>[{obs.kind ?? "?"}]</b> {obs.title || "—"}
                      </span>
                      {obs.detail && <span className={cs.meta}>{obs.detail}</span>}
                    </div>
                  ))}
              </div>
            )}
          </details>
        </div>
        {
          /* G1 — "What's available on this device": a first-class, honest per-lane
            capability matrix (never collapsed behind Advanced). Answers the
            device-check question at a glance and never over-claims. */
        }
        {capMatrix && (
          <section className={cs.group}>
            <h3>{t("nai.npilot_capable_title")}</h3>
            <p className={cs.meta}>{t("nai.npilot_capable_desc")}</p>
            {capMatrix.active && (
              <p className={cs.meta}>
                {t("nai.npilot_capable_active", {
                  app: capMatrix.active.app ?? "",
                  doc: capMatrix.active.document ?? "",
                })}
              </p>
            )}
            <div className={cs.rows}>
              <div className={cs.row}>
                <span>{t("nai.npilot_capable_chat")}</span>
                <span
                  className={`${cs.state} ${
                    capMatrix.chat ? cs.stateOk : gatewayConfigured ? cs.stateWarn : cs.stateErr
                  }`}
                >
                  {capMatrix.chat
                    ? t("nai.ready_ok")
                    : gatewayConfigured
                    ? t("nai.ready_via_gateway")
                    : t("nai.ready_blocked")}
                </span>
              </div>
              <div className={cs.row}>
                <span>{t("nai.npilot_capable_vision")}</span>
                <span className={`${cs.state} ${capMatrix.vision ? cs.stateOk : cs.stateWarn}`}>
                  {capMatrix.vision ? t("nai.ready_ok_device", { device: "NPU" }) : t("nai.ready_unavailable_device")}
                </span>
              </div>
              <div className={cs.row}>
                <span>{t("nai.npilot_capable_ocr")}</span>
                <span className={`${cs.state} ${capMatrix.ocr ? cs.stateOk : cs.stateWarn}`}>
                  {capMatrix.ocr ? t("nai.ready_ok_device", { device: "OS" }) : t("nai.ready_unavailable_device")}
                </span>
              </div>
              <div className={cs.row}>
                <span>{t("nai.npilot_capable_agentic")}</span>
                <span
                  className={`${cs.state} ${
                    capMatrix?.agentic_action?.available
                      ? cs.stateOk
                      : capMatrix?.agentic_action?.state === "disabled"
                      ? cs.stateMuted
                      : cs.stateWarn
                  }`}
                >
                  {capMatrix?.agentic_action?.available
                    ? t("nai.ready_ok")
                    : capMatrix?.agentic_action?.state === "starting"
                    ? t("nai.npilot_capable_starting")
                    : capMatrix?.agentic_action?.state === "disabled"
                    ? t("nai.npilot_capable_off")
                    : t("nai.ready_unavailable_device")}
                </span>
              </div>
              <div className={cs.row}>
                <span>{t("nai.npilot_capable_fullapp")}</span>
                <span
                  className={`${cs.state} ${
                    capMatrix?.full_app_context?.state === "available" ? cs.stateOk : cs.stateWarn
                  }`}
                >
                  {capMatrix?.full_app_context?.state === "available"
                    ? t("nai.ready_ok")
                    : capMatrix?.full_app_context?.state === "build-in-progress"
                    ? t("nai.npilot_capable_building")
                    : t("nai.ready_unavailable_device")}
                </span>
              </div>
              {capMatrix?.full_app_context?.detail && <p className={cs.meta}>{capMatrix.full_app_context.detail}</p>}
            </div>
          </section>
        )}
        <div className={cs.row}>
          <span>
            <strong>{t("nai.lusi_keep_ready_title")}</strong>
            <br />
            <span className={cs.meta}>{t("nai.lusi_keep_ready_desc")}</span>
          </span>
          <Button
            size="small"
            type={lusiAutostart === "ready" ? "default" : "primary"}
            disabled={lusiAutostart === "unavailable"}
            onClick={() => void keepLusiReady()}
          >
            {lusiAutostart === "ready"
              ? t("nai.lusi_keep_ready_done")
              : lusiAutostart === "unavailable"
              ? t("nai.lusi_keep_ready_unavailable")
              : t("nai.lusi_keep_ready_button")}
          </Button>
        </div>
        {aiSetupDeferred
          ? (
            <div className={cs.row}>
              <span className={cs.meta}>{t("nai.ai_setup_deferred")}</span>
              <Button size="small" onClick={reopenAiSetup}>
                {t("nai.ai_setup_show")}
              </Button>
            </div>
          )
          : (
            <div className={cs.setupPanel} aria-live="polite">
              <div className={cs.setupHeader}>
                <strong>{t("nai.ai_setup_title")}</strong>
                <span className={`${cs.state} ${aiSetupStatusClass}`}>{aiSetupStatusText}</span>
              </div>
              <p className={cs.setupNotice}>{t("nai.ai_setup_desc")}</p>
              {aiSetupBlocker && (
                <div className={cs.errorBox} role="alert">
                  <strong>{t("nai.ai_setup_blocker")}</strong>
                  <p className={cs.errorText}>{aiSetupBlocker}</p>
                </div>
              )}
              {!hasNpu && <p className={cs.setupNotice}>{t("nai.ai_setup_no_npu")}</p>}
              <p className={cs.meta}>
                {gatewayConfigured ? t("nai.ai_setup_gateway_configured") : t("nai.ai_setup_gateway_optional")}
                {uniqueDevices.length > 0
                  ? ` · ${t("nai.ai_setup_compute", { devices: uniqueDevices.join(", ") })}`
                  : ""}
                {aiSetupCheckedAt
                  ? ` · ${
                    t("nai.ai_setup_checked", {
                      time: new Date(aiSetupCheckedAt).toLocaleTimeString(),
                    })
                  }`
                  : ""}
              </p>
              <div className={cs.setupActions}>
                <Button size="small" loading={probing} onClick={() => void probeLusi()}>
                  {t("nai.ai_setup_check_again")}
                </Button>
                <Button size="small" onClick={openAiAdvanced}>
                  {t("nai.ai_setup_configure")}
                </Button>
                <Button size="small" type="text" onClick={deferAiSetup}>
                  {t("nai.ai_setup_later")}
                </Button>
              </div>
            </div>
          )}
        {
          /* Advanced / Diagnostics: local endpoint, model + device, pairing and
            probe live HERE (Premium Composer P0-D) — never in the default flyout.
            Explicit disclosure so normal N-Pilot settings stay clean. */
        }
        <details id="nai-npilot-advanced" className={cs.advanced} open={false}>
          <summary>{t("nai.npilot_advanced")}</summary>
          <p className={cs.meta}>{t("nai.npilot_advanced_desc")}</p>
          {
            /* LUSI Engine status + start/probe — where the bundled on-device
              NPU box is launched and inspected. */
          }
          <div className={cs.row}>
            <span>
              {bundledBox ? t("nai.npilot_bundled_present") : t("nai.npilot_local_unavailable")}
              {npilotLocal?.reachable && <span className={cs.stateOk}>— {t("nai.npilot_on_aion")}</span>}
            </span>
            <Button
              size="small"
              loading={probing}
              disabled={!npilotPrefs.enabled}
              onClick={() => void probeLusi()}
            >
              {t("nai.npilot_probe")}
            </Button>
          </div>
          <p className={cs.meta}>{t("nai.npilot_probe_desc")}</p>
          {
            /* LUSI Engine (NPU-first local) is the PRIMARY N-Pilot backend; Kelvin
              and external cast bridges are optional 3rd-party integrations, never the default. */
          }
          <p className={cs.meta}>
            {npilotLocal?.reachable
              ? t("nai.npilot_local_ready", {
                count: npilotLocal.models?.length ?? 0,
                vision: npilotLocal.vision ? t("nai.npilot_vision_local") : t("nai.npilot_none"),
                stt: (npilotLocal.stt === true || npilotLocal.sttAvailable === true) &&
                    npilotLocal.sttDevice
                  ? t("nai.npilot_voice_local", { device: npilotLocal.sttDevice })
                  : npilotLocal.sttDetail
                  ? `${t("nai.npilot_none")} — ${npilotLocal.sttDetail}`
                  : t("nai.npilot_none"),
              })
              : npilotLocal?.booting
              ? t("nai.npilot_starting")
              : t("nai.npilot_local_unavailable")}
          </p>
          {
            /* LUSI Engine startup readiness checklist — the "everything ready"
              panel for the Settings UI. Prefers the full `/v1/health.readiness`
              envelope (engine + per-lane from one call) when fetched; falls back
              to the `NaiNpilotState` snapshot when the box isn't ready yet.
              Honest per-lane: each item is ready or blocked with a reason. */
          }
          {readiness
            ? (
              <div className={cs.rows}>
                {/* Engine row: canonical home + model store */}
                <div className={cs.row}>
                  <span>{t("nai.ready_engine")}</span>
                  <span className={`${cs.state} ${readiness.engine?.ok ? cs.stateOk : cs.stateErr}`}>
                    {readiness.engine?.ok ? t("nai.ready_ok") : t("nai.ready_blocked")}
                  </span>
                </div>
                {readiness.engine?.version && (
                  <p className={cs.meta}>
                    v{readiness.engine.version} · API {readiness.engine.apiVersion ?? "—"}
                    {readiness.engine.modelStore === true
                      ? ` · ${t("nai.ready_model_store_ok")}`
                      : readiness.engine.modelStore === false
                      ? ` · ${t("nai.ready_model_store_missing")}`
                      : ""}
                  </p>
                )}
                {/* LUSI is an external Host product. NAI OS never starts or
                    stops it; the panel reports the discovery state only. */}
                {/* Per-lane checklist (order: chat, vision, voice, embeddings, rerank, ocr) */}
                {(["chat", "vision", "stt", "embeddings", "rerank", "ocr"] as const)
                  .map((lane) => ({ lane, entry: readiness.lanes?.[lane] }))
                  .filter(({ entry }) => entry != null)
                  .map(({ lane, entry }) => {
                    if (!entry) return null; // narrows after the non-null filter
                    const labelKey = lane === "stt" ? "nai.ready_voice" : `nai.ready_${lane}`;
                    // Chat is the assistant's core lane; the others are optional
                    // and device-dependent (no NPU must not read as an error).
                    const statusClass = entry.ok
                      ? cs.stateOk
                      : entry.state === "unknown"
                      ? cs.stateMuted
                      : lane === "chat"
                      ? cs.stateErr
                      : cs.stateWarn;
                    const statusText = entry.ok
                      ? entry.device ? t("nai.ready_ok_device", { device: entry.device }) : t("nai.ready_ok")
                      : entry.state === "unknown"
                      ? t("nai.ready_unknown")
                      : lane === "chat"
                      ? t("nai.ready_blocked")
                      : t("nai.ready_unavailable_device");
                    return (
                      <div key={lane}>
                        <div className={cs.row}>
                          <span title={entry.model}>{t(labelKey as string)}</span>
                          <span className={`${cs.state} ${statusClass}`}>
                            {statusText}
                          </span>
                        </div>
                        {entry.detail && <p className={cs.meta}>{entry.detail}</p>}
                      </div>
                    );
                  })}
                {readiness.overall && readiness.laneErrors && Object.keys(readiness.laneErrors).length > 0 && (
                  <p className={cs.meta}>
                    {Object.entries(readiness.laneErrors)
                      .map(([k, v]) =>
                        `${k}: ${v}`
                      )
                      .join(" · ")}
                  </p>
                )}
                {(!readiness.engine?.ok ||
                  Object.values(readiness.lanes ?? {}).some((lane) => !lane.ok)) && (
                  <div className={cs.row}>
                    <span>{t("nai.lusi_provision_label")}</span>
                    <Button
                      size="small"
                      type="primary"
                      loading={runtimeProvisioning}
                      onClick={() => void provisionLusiRuntime()}
                    >
                      {t("nai.lusi_provision_button")}
                    </Button>
                  </div>
                )}
                {runtimeProvisionNotice && <p className={cs.meta}>{runtimeProvisionNotice}</p>}
              </div>
            )
            : npilotLocal?.reachable
            ? (
              /* Fallback: full readiness not yet fetched — show the snapshot lanes. */
              <div className={cs.rows}>
                <div className={cs.row}>
                  <span>{t("nai.ready_chat")}</span>
                  <span className={`${cs.state} ${(npilotLocal.models?.length ?? 0) ? cs.stateOk : cs.stateErr}`}>
                    {(npilotLocal.models?.length ?? 0) ? t("nai.ready_ok") : t("nai.ready_blocked")}
                  </span>
                </div>
                <div className={cs.row}>
                  <span>{t("nai.ready_vision")}</span>
                  <span className={`${cs.state} ${npilotLocal.vision ? cs.stateOk : cs.stateWarn}`}>
                    {npilotLocal.vision ? t("nai.ready_ok") : t("nai.ready_unavailable_device")}
                  </span>
                </div>
                <div className={cs.row}>
                  <span>{t("nai.ready_voice")}</span>
                  <span className={`${cs.state} ${npilotLocal.stt ? cs.stateOk : cs.stateWarn}`}>
                    {npilotLocal.stt
                      ? npilotLocal.sttDevice
                        ? t("nai.ready_ok_device", { device: npilotLocal.sttDevice })
                        : t("nai.ready_ok")
                      : t("nai.ready_unavailable_device")}
                  </span>
                </div>
                <div className={cs.row}>
                  <span>{t("nai.ready_embeddings")}</span>
                  <span
                    className={`${cs.state} ${
                      npilotLocal.embeddings === true
                        ? cs.stateOk
                        : npilotLocal.embeddings === false
                        ? cs.stateWarn
                        : cs.stateMuted
                    }`}
                  >
                    {npilotLocal.embeddings === true
                      ? t("nai.ready_ok")
                      : npilotLocal.embeddings === false
                      ? t("nai.ready_unavailable_device")
                      : t("nai.ready_unknown")}
                  </span>
                </div>
                <div className={cs.row}>
                  <span>{t("nai.ready_rerank")}</span>
                  <span
                    className={`${cs.state} ${
                      npilotLocal.rerank === true
                        ? cs.stateOk
                        : npilotLocal.rerank === false
                        ? cs.stateWarn
                        : cs.stateMuted
                    }`}
                  >
                    {npilotLocal.rerank === true
                      ? t("nai.ready_ok")
                      : npilotLocal.rerank === false
                      ? t("nai.ready_unavailable_device")
                      : t("nai.ready_unknown")}
                  </span>
                </div>
                {npilotLocal.retrievalDetail && <p className={cs.meta}>{npilotLocal.retrievalDetail}</p>}
              </div>
            )
            : <p className={cs.meta}>{t("nai.ready_engine_stopped")}</p>}
          <p className={cs.meta}>
            {kelvinPaired
              ? t("nai.npilot_kelvin_optional_on", { count: kelvinModels.length })
              : t("nai.npilot_kelvin_optional_off")}
          </p>
        </details>
      </section>

      <section className={cs.group}>
        <h2>
          {t("nai.queue_history")}
          {queueHistory.length > 0 && (
            <Button size="small" onClick={clearQueueHistory}>
              {t("nai.queue_history_clear")}
            </Button>
          )}
        </h2>
        <p className={cs.meta}>{t("nai.queue_history_desc")}</p>
        {queueHistory.length === 0
          ? <p className={cs.meta}>{t("nai.queue_history_empty")}</p>
          : (
            <div className={cs.rows}>
              {queueHistory.map((job) => (
                <div key={job.id} className={cs.row}>
                  <span>
                    <b>{job.appId}</b>
                    <span className={cs.meta}>
                      {" "}
                      · {t("nai.queue_history_scope")} {job.scope}
                      {job.finishedAtMs != null && (
                        <>
                          {" "}
                          · {t("nai.queue_history_finished")} {new Date(job.finishedAtMs).toLocaleString()}
                        </>
                      )}
                    </span>
                    {job.error && <span className={cs.meta}>— {job.error}</span>}
                  </span>
                  <span
                    className={`${cs.state} ${
                      job.phase === "Done" ? cs.stateOk : job.phase === "Failed" ? cs.stateErr : ""
                    }`}
                  >
                    {job.phase}
                  </span>
                </div>
              ))}
            </div>
          )}
      </section>

      <section className={cs.group}>
        <h2>{t("nai.system")}</h2>
        <div className={cs.rows}>
          <div className={cs.row}>
            <span>{t("weg.label")}</span>
            <Button size="small" onClick={() => navigate(`/widget?${new URLSearchParams({ id: "@seelen/weg" })}`)}>
              {t("open")}
            </Button>
          </div>
          <div className={cs.row}>
            <span>{t("wm.layout")}</span>
            <Button
              size="small"
              onClick={() => navigate(`/widget?${new URLSearchParams({ id: "@seelen/window-manager" })}`)}
            >
              {t("open")}
            </Button>
          </div>
          <div className={cs.row}>
            <span>{t("header.labels.agent")}</span>
            <Button size="small" onClick={() => navigate("/agent")}>
              {t("open")}
            </Button>
          </div>
          <div className={cs.row}>
            <span>{t("header.labels.platform")}</span>
            <Button size="small" onClick={() => navigate("/platform")}>
              {t("open")}
            </Button>
          </div>
          <div className={cs.row}>
            <span>{t("header.labels.developer")}</span>
            <Button size="small" onClick={() => navigate("/developer")}>
              {t("open")}
            </Button>
          </div>
          <div className={cs.row}>
            <span>{t("nai.restart")}</span>
            <Button
              size="small"
              onClick={() =>
                Modal.confirm({
                  title: t("action.confirm"),
                  content: t("action.confirm_body"),
                  okText: t("yes"),
                  cancelText: t("no"),
                  onOk: () => restartNaiOs(),
                })}
            >
              {t("nai.restart")}
            </Button>
          </div>
        </div>
      </section>
      <Icon iconName="TbHome" />
    </>
  );
}

interface CapabilityDescriptor {
  id: string;
  risk: string;
  interactiveConfirmation: string;
  undo: string;
  latencyClass: string;
  providerPriority: string[];
}

interface ActivityItem {
  id: string;
  name: string;
  objects: string[];
}

interface CapsuleItem {
  id: string;
  name: string;
  activity: string;
  objects: string[];
  modelProfile: string;
  qosProfile: string;
}

interface Source<T> {
  ok: boolean;
  value: T | null;
  error: string | null;
}

async function busSource<T>(
  command: TerminalCommand,
  arg?: Record<string, unknown>,
): Promise<Source<T>> {
  try {
    const value = await terminalBus.invoke<T>(command, arg);
    return { ok: true, value: value ?? null, error: null };
  } catch (error) {
    return { ok: false, value: null, error: String(error) };
  }
}

async function ringSource<T>(
  command: (typeof SeelenCommand)[keyof typeof SeelenCommand],
  arg?: unknown,
): Promise<Source<T>> {
  try {
    const value = (await invoke(command as never, arg as never)) as T;
    return { ok: true, value: value ?? null, error: null };
  } catch (error) {
    return { ok: false, value: null, error: String(error) };
  }
}

/** Agent runtime, security policy and QoS/model-residency surface (ADR/09). */
export function NaiAgent() {
  const { t } = useTranslation();
  const [caps, setCaps] = useState<Source<CapabilityDescriptor[]> | null>(null);
  const [activities, setActivities] = useState<Source<ActivityItem[]> | null>(null);
  const [capsules, setCapsules] = useState<Source<CapsuleItem[]> | null>(null);
  const [gateway, setGateway] = useState<Source<Record<string, unknown>> | null>(null);
  const [trace, setTrace] = useState<unknown[]>([]);

  async function refresh() {
    const [c, a, k, g] = await Promise.all([
      busSource<CapabilityDescriptor[]>(TerminalCommand.NaiCapabilities),
      busSource<ActivityItem[]>(TerminalCommand.NaiActivities),
      busSource<CapsuleItem[]>(TerminalCommand.NaiCapsules),
      busSource<Record<string, unknown>>(TerminalCommand.NaiGatewayModels),
    ]);
    setCaps(c);
    setActivities(a);
    setCapsules(k);
    setGateway(g);
    setTrace(asArray<unknown>((await ringSource<unknown[]>(SeelenCommand.DebugGetWidgetsStatuses).catch(() => null))?.value));
  }

  useEffect(() => {
    refresh();
  }, []);

  async function activate(id: string) {
    await terminalBus.invoke(TerminalCommand.NaiActivitySwitch, { id }).catch(() => {});
    refresh();
  }

  async function undo() {
    await terminalBus.invoke(TerminalCommand.NaiUndoLast).catch(() => {});
    refresh();
  }

  const capList = asArray<CapabilityDescriptor>(caps?.value);
  const activityList = asArray<ActivityItem>(activities?.value);
  const capsuleList = asArray<CapsuleItem>(capsules?.value);

  return (
    <>
      {!caps && <Skeleton active paragraph={{ rows: 4 }} />}
      <section className={cs.group}>
        <h2>
          {t("nai.capabilities")}
          <Button size="small" onClick={undo} disabled={!capList.length}>
            {t("nai.undo")}
          </Button>
        </h2>
        {caps && !caps.ok && <p className={cs.meta}>{caps.error}</p>}
        <div className={cs.rows}>
          {capList.map((cap) => (
            <div key={cap.id} className={cs.row}>
              <span>{cap.id}</span>
              <span className={cs.meta}>
                {cap.risk} · {cap.latencyClass} · {cap.undo} · {asArray<string>(cap.providerPriority).join("/")}
              </span>
            </div>
          ))}
        </div>
      </section>

      <section className={cs.group}>
        <h2>{t("nai.activities")}</h2>
        {activities && !activities.ok && <p className={cs.meta}>{activities.error}</p>}
        <div className={cs.rows}>
          {activityList.map((activity) => (
            <div key={activity.id} className={cs.row}>
              <span>{activity.name}</span>
              <div>
                <span className={cs.meta}>{asArray(activity.objects).length}</span>
                <Button size="small" onClick={() => activate(activity.id)}>
                  {t("open")}
                </Button>
              </div>
            </div>
          ))}
        </div>
      </section>

      <section className={cs.group}>
        <h2>{t("nai.capsules")}</h2>
        {capsules && !capsules.ok && <p className={cs.meta}>{capsules.error}</p>}
        <div className={cs.rows}>
          {capsuleList.map((capsule) => (
            <div key={capsule.id} className={cs.row}>
              <span>{capsule.name}</span>
              <span className={cs.meta}>
                {capsule.activity} · {capsule.modelProfile} · {capsule.qosProfile}
              </span>
            </div>
          ))}
        </div>
      </section>

      <LusiVoicePePanel />

      <section className={cs.group}>
        <h2>{t("nai.gateway")}</h2>
        {gateway && !gateway.ok && <p className={cs.meta}>{gateway.error}</p>}
        {gateway?.value && <pre className={cs.meta}>{JSON.stringify(gateway.value, null, 2)}</pre>}
      </section>

      {trace.length > 0 && (
        <section className={cs.group}>
          <h2>{t("devtools.widgets_debug.tab")}</h2>
          <div className={cs.rows}>
            {asArray<{ widgetId?: string; status?: string }>(trace).map((row, i) => (
              <div key={`${row.widgetId}-${i}`} className={cs.row}>
                <span>{row.widgetId}</span>
                <span className={cs.meta}>{row.status}</span>
              </div>
            ))}
          </div>
        </section>
      )}
    </>
  );
}

/** Developer platform surface: control planes + live semantic graph (ADR/10). */
export function NaiPlatform() {
  const { t } = useTranslation();
  const [gateway, setGateway] = useState<Source<Record<string, unknown>> | null>(null);
  const [graph, setGraph] = useState<Source<{ nodes: { id: string; kind: string; title: string }[] }> | null>(null);

  async function refresh() {
    const [g, n] = await Promise.all([
      busSource<Record<string, unknown>>(TerminalCommand.NaiGatewayModels),
      busSource<{ nodes: { id: string; kind: string; title: string }[] }>(TerminalCommand.NaiGraph),
    ]);
    setGateway(g);
    setGraph(n);
  }

  useEffect(() => {
    refresh();
  }, []);

  const nodes = asArray<{ id: string; kind: string; title: string }>(graph?.value?.nodes);

  return (
    <>
      {!gateway && !graph && <Skeleton active paragraph={{ rows: 4 }} />}
      <section className={cs.group}>
        <h2>{t("nai.gateway")}</h2>
        {gateway && !gateway.ok && <p className={cs.meta}>{gateway.error}</p>}
        {gateway?.value && <pre className={cs.meta}>{JSON.stringify(gateway.value, null, 2)}</pre>}
      </section>

      <section className={cs.group}>
        <h2>{t("nai.control_planes")}</h2>
        <div className={cs.rows}>
          <div className={cs.row}>
            <span>MCP</span>
            <span className={cs.meta}>/mcp (JSON-RPC 2.0, tools/list + tools/call)</span>
          </div>
          <div className={cs.row}>
            <span>REST</span>
            <span className={cs.meta}>/v1/nai/*, /v1/store/*</span>
          </div>
          <div className={cs.row}>
            <span>CLI</span>
            <span className={cs.meta}>slu nai &lt;subcommand&gt;</span>
          </div>
        </div>
      </section>

      <section className={cs.group}>
        <h2>{t("nai.semantic_graph")}</h2>
        {graph && !graph.ok && <p className={cs.meta}>{graph.error}</p>}
        {nodes.length === 0 && <p className={cs.meta}>{t("nai.no_results")}</p>}
        <div className={cs.rows}>
          {nodes.map((node) => (
            <div key={node.id} className={cs.row}>
              <span title={node.title}>{node.title}</span>
              <span className={cs.meta}>{node.kind}</span>
            </div>
          ))}
        </div>
      </section>
    </>
  );
}

export function NaiStore() {
  const { t } = useTranslation();
  const [entries, setEntries] = useState<StoreEntry[] | null>(null);
  const [statuses, setStatuses] = useState<Record<string, StoreStatus>>({});
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      const catalog = (await terminalBus.invoke(TerminalCommand.NaiCatalog)) as unknown as {
        entries: StoreEntry[];
      };
      if (cancelled) return;
      const catalogEntries = asArray<StoreEntry>(catalog?.entries);
      setEntries(catalogEntries);
      // Resolve every entry's install state in PARALLEL (the backend's bounded
      // worker pool + per-source detect cache turn the batch into one round).
      // Crucially this must NEVER blank the whole grid: if one probe is slow
      // (a winget detect subprocess) or throws, every other entry still gets
      // its real state and the grid is never stuck showing "Unknown" for all.
      // The old sequential `for...await` loop meant a single hanging/throwing
      // probe delayed the ONLY `setStatuses` call, so the whole store stayed
      // on "Unknown" after `setEntries` rendered — the reported regression.
      const settled = await Promise.allSettled(
        catalogEntries.map(async (entry) => {
          const res = await terminalBus.invoke<StoreStatus>(TerminalCommand.NaiAppStatus, {
            id: entry.id,
          });
          return [entry.id, { state: res.state, lane: res.lane }] as const;
        }),
      );
      if (cancelled) return;
      const map: Record<string, StoreStatus> = {};
      for (const result of settled) {
        if (result.status === "fulfilled") {
          map[result.value[0]] = result.value[1];
        } else {
          // A failed probe keeps the previous/unknown baseline; it must never
          // crash the batch. `statuses[entry.id]` stays undefined → "Unknown"
          // is rendered, which the UI already presents as re-fetchable.
        }
      }
      setStatuses(map);
    })().catch((e) => {
      // Catalog fetch itself failed: keep the grid unrendered rather than
      // showing all "Unknown", but never leave an unhandled rejection.
      console.error("NaiStore: failed to load catalog/status", e);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  async function run(
    action: "install" | "update" | "uninstall" | "launch" | "open",
    id: string,
  ) {
    setBusy(id);
    const command = {
      install: TerminalCommand.NaiInstall,
      update: TerminalCommand.NaiUpdate,
      uninstall: TerminalCommand.NaiUninstall,
      launch: TerminalCommand.NaiStoreLaunch,
      open: TerminalCommand.NaiStoreLaunch,
    }[action];
    try {
      await terminalBus.invoke(command, { id }).catch(() => {});
      const res = await terminalBus
        .invoke<StoreStatus>(TerminalCommand.NaiAppStatus, { id })
        .catch(() => null);
      if (res) {
        setStatuses((prev) => ({ ...prev, [id]: { state: res.state, lane: res.lane } }));
      }
    } finally {
      setBusy(null);
    }
  }

  return (
    <>
      {!entries && <Skeleton active paragraph={{ rows: 4 }} />}
      <div className={cs.cards}>
        {asArray<StoreEntry>(entries).map((entry) => {
          const status = statuses[entry.id];
          const lane = resolveLane(status?.lane, entry.distributionType, entry.storeLane);
          const state = status?.state ?? t("nai.unknown");
          return (
            <div key={entry.id} className={cs.card}>
              <div className={cs.cardHeader}>
                <b>{entry.name}</b>
                <span className={cs.state}>{state}</span>
              </div>
              <p className={cs.cardDesc}>{entry.description}</p>
              <p className={cs.meta}>
                {entry.publisher} · {entry.distributionType}
                {entry.sourcePackageId ? ` · ${entry.sourcePackageId}` : ""}
                {entry.license ? ` · ${entry.license}` : ""}
              </p>
              <div className={cs.cardFooter}>
                <div>
                  {hasPackageLifecycle(lane)
                    ? (
                      <>
                        <Button
                          size="small"
                          type="primary"
                          loading={busy === entry.id}
                          onClick={() => run(primaryAction(lane, state), entry.id)}
                        >
                          {primaryAction(lane, state) === "install" ? t("install") : t("open")}
                        </Button>
                        {state === "Installed" || state === "UpdateAvailable" ? (
                          <>
                            <Button
                              size="small"
                              disabled={state !== "UpdateAvailable"}
                              onClick={() => run("update", entry.id)}
                            >
                              {t("nai.update")}
                            </Button>
                            <Button size="small" onClick={() => run("uninstall", entry.id)}>
                              {t("delete")}
                            </Button>
                          </>
                        ) : null}
                      </>
                    )
                    : (
                      // A web link or a NAI OS capability has no install lane:
                      // open the target.
                      <Button
                        size="small"
                        type="primary"
                        loading={busy === entry.id}
                        onClick={() => run("launch", entry.id)}
                      >
                        {t("open")}
                      </Button>
                    )}
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </>
  );
}


