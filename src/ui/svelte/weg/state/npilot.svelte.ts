import { Widget } from "@seelen-ui/lib";
import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";

export type KeyboardOwner = "dock" | "flyout" | "none";
export type FlyoutMode = "hidden" | "companion" | "interactive";
export type FocusReason =
  | "dock-click"
  | "flyout-background"
  | "enter-submit"
  | "voice"
  | "vision"
  | "outside-click"
  | null;

export interface NpilotFocusSnapshot {
  owner: KeyboardOwner;
  mode: FlyoutMode;
  generation: number;
  leaseId?: string;
  confirmed: boolean;
  reason: FocusReason;
}

export interface DockFocusAcquisitionResult {
  leaseId?: string;
  styleChanged?: boolean;
  foregroundConfirmed?: boolean;
  webviewFocusRequested?: boolean;
  errorCode?: string | null;
  installed?: boolean;
  editorFocusOk: boolean;
}

/// Self-contained focus-generation tracker for the Dock N-Pilot composer.
/// The backend `NaiNpilotAcquireFocusLease` / `NaiNpilotReleaseFocusLease`
/// commands own the authoritative native focus lease; this tracks the monotonic
/// client generation and mirrors the latest confirmed lease snapshot.
let snapshotGeneration = 0;
let focusSnapshot = $state<NpilotFocusSnapshot>({
  owner: "none",
  mode: "hidden",
  generation: 0,
  confirmed: false,
  reason: null,
});

export function nextFocusGeneration(): number {
  return ++snapshotGeneration;
}

export function publishFocus(next: NpilotFocusSnapshot): void {
  const passed = Number.isFinite(next.generation) ? next.generation : snapshotGeneration;
  focusSnapshot = {
    ...next,
    generation: Math.max(passed, nextFocusGeneration(), focusSnapshot.generation),
  };
}

export function getFocusSnapshot(): NpilotFocusSnapshot {
  return focusSnapshot;
}

export interface NpilotPrefs {
  enabled: boolean;
  side: "left" | "center" | "right";
  width: number;
  placeholder: string;
  voiceEnabled: boolean;
  visionEnabled: boolean;
  model: string;
  maxResults: number;
  /** "auto" | "local" | "kelvin" — wizard backend choice (empty = auto). */
  backend: string;
  /** Allow the labeled cloud boost rung (cloud-classified models on the local server). */
  cloudEnabled: boolean;
}

export interface NpilotKelvinStatus {
  paired: boolean;
  verified?: boolean;
  error?: string;
}

export interface NpilotLocalStatus {
  reachable: boolean;
  /** True when nothing answers yet but a bundled LUSI box ships on this
   *  install (the external LUSI Host is starting / it is coming up).
   *  The composer turns on the equalizer + a "starting" card instead of a
   *  dead "offline" card, and flips live via NaiLusiChanged when it's up. */
  booting?: boolean;
  baseUrl: string | null;
  models: string[];
  cloudModels: string[];
  /** LUSI Engine reports a vision-capable lane (Florence-2 / Qwen3-VL ONNX). */
  vision?: boolean;
  /** LUSI Engine reports an STT lane (Whisper on OpenVINO, usually NPU). */
  stt?: boolean;
  /** The gateway's honest STT lane availability (None when a gateway omits the
   *  capability field — e.g. OpenAI-shaped servers with no capability map). */
  sttAvailable?: boolean | null;
  /** Why the local STT lane is unavailable, when the box reports a reason
   *  (e.g. `OV_RUNTIME_NOT_FOUND: no validated installation ...`). */
  sttDetail?: string | null;
  /** Device hint the local STT lane advertises (e.g. "NPU"). */
  sttDevice?: string | null;
}

export interface NpilotStatePayload {
  prefs: NpilotPrefs;
  kelvin: NpilotKelvinStatus;
  models: string[];
  backend: string;
  cloudEnabled: boolean;
  local: NpilotLocalStatus;
  /** A bundled LUSI Engine box ships on this install (the local tier can come
   *  up with zero external services). The composer keeps mic/vision/chat on
   *  the bundled box and never dead-ends into Kelvin pairing when it's up or
   *  still booting. */
  bundledBox?: boolean;
}

export interface NpilotTurn {
  role: "user" | "assistant";
  content: string;
  /** A failed assistant turn: content is the error message, rendered as an
   *  actionable failure bubble with Retry instead of a normal answer (G12). */
  error?: boolean;
}

export interface NpilotAskResult {
  answer: string;
  model: string;
  provider: string;
  device?: string | null;
  degraded?: boolean;
  reason?: string | null;
}

export interface NaiAppEntry {
  id: string;
  name: string;
  description: string;
  kind: string;
  path?: string;
  runningPids: number[];
}

/// One LUSI model lane (shared NPU slot) occupancy, as pushed by
/// `NaiLaneStatus`. Each lane maps to one equalizer bar in the composer.
export interface NpilotLaneStatus {
  id: string;
  loading: boolean;
  running: number;
  waiting: number;
  state: "idle" | "running" | "waiting";
  device?: string | null;
}

let payload = $state<NpilotStatePayload | null>(null);
let apps = $state<NaiAppEntry[] | null>(null);
let lanes = $state<NpilotLaneStatus[]>([]);
let lanesGeneration = 0;

async function refresh(): Promise<void> {
  try {
    payload = (await terminalBus.invoke(
      TerminalCommand.NaiNpilotState,
    )) as unknown as NpilotStatePayload;
  } catch {
    // Keep the last known state; the composer shows a setup hint instead.
  }
}

// Prefs broadcasts (including the npilot section) re-render the composer
// without a full state refetch; Kelvin pairing changes refetch the models.
void terminalBus
  .subscribe(TerminalEvent.NaiPrefsChanged, (event) => {
    const npilotSection = (event.payload as { npilot?: NpilotPrefs } | undefined)?.npilot;
    if (payload && npilotSection) {
      payload = {
        ...payload,
        prefs: { ...payload.prefs, ...npilotSection },
        backend: npilotSection.backend ?? payload.backend,
        cloudEnabled: npilotSection.cloudEnabled ?? payload.cloudEnabled,
      };
    } else {
      void refresh();
    }
  })
  .catch(() => {});

void terminalBus
  .subscribe(TerminalEvent.NaiKelvinChanged, () => {
    void refresh();
  })
  .catch(() => {});

// The bundled LUSI gateway transitioned offline -> running: refresh the
// full state payload so the composer turns on suggestions/vision/voice and the
// equalizer boot the moment the local engine is live (instead of staying on
// the initial "local offline" snapshot until a manual probe or restart).
void terminalBus
  .subscribe(TerminalEvent.NaiLusiChanged, () => {
    void refresh();
  })
  .catch(() => {});

class NpilotStore {
  get state(): NpilotStatePayload | null {
    return payload;
  }

  get focus(): NpilotFocusSnapshot {
    return focusSnapshot;
  }

  async acquireDockFocusLease(generation: number): Promise<DockFocusAcquisitionResult> {
    let leaseOutcome: Omit<DockFocusAcquisitionResult, "editorFocusOk"> = {};
    try {
      leaseOutcome = (await terminalBus.invoke(TerminalCommand.NaiNpilotAcquireFocusLease, {
        purpose: "dock-compose",
        generation,
      })) as Omit<DockFocusAcquisitionResult, "editorFocusOk">;
    } catch {
      leaseOutcome = { errorCode: "LEASE_INVOKE_FAILED" };
    }

    let editorFocusOk = false;
    try {
      await Widget.self.focusEditor();
      editorFocusOk = true;
    } catch {
      editorFocusOk = false;
    }

    return {
      ...leaseOutcome,
      editorFocusOk,
    };
  }

  async releaseDockFocusLease(leaseId?: string | null): Promise<void> {
    try {
      await terminalBus.invoke(
        TerminalCommand.NaiNpilotReleaseFocusLease,
        leaseId ? { leaseId } : { purpose: "dock-compose" },
      );
    } catch {
      // best-effort: TTL / host blur cleanup restores WS_EX_NOACTIVATE
    }
  }

  /// Live LUSI model-lane occupancy (one equalizer bar per loading model).
  get laneStatus(): NpilotLaneStatus[] {
    return lanes;
  }

  /// Whether any LUSI model lane is currently loading (running or queued),
  /// i.e. there is a bar to light in the equalizer.
  get lanesLoading(): boolean {
    return lanes.some((l) => l.state !== "idle");
  }

  /// Poll `NaiLaneStatus` while the user is interacting, so the equalizer
  /// reflects real NPU model loads. Stops when nothing is loading.
  async pollLaneStatus(): Promise<void> {
    const generation = ++lanesGeneration;
    while (true) {
      try {
        const res = (await terminalBus.invoke(TerminalCommand.NaiLaneStatus)) as {
          lanes?: NpilotLaneStatus[];
        };
        if (generation !== lanesGeneration) return;
        lanes = res.lanes ?? [];
        if (!lanes.some((l) => l.state !== "idle")) return;
      } catch {
        if (generation !== lanesGeneration) return;
        lanes = [];
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 320));
    }
  }

  stopLanePoll(): void {
    lanesGeneration++;
    lanes = [];
  }

  get prefs(): NpilotPrefs | null {
    return payload?.prefs ?? null;
  }

  get enabled(): boolean {
    return payload?.prefs.enabled ?? false;
  }

  get side(): "left" | "center" | "right" {
    return payload?.prefs.side ?? "center";
  }

  get width(): number {
    return payload?.prefs.width ?? 260;
  }

  get placeholder(): string {
    return payload?.prefs.placeholder ?? "Ask N-Pilot anything";
  }

  get voiceEnabled(): boolean {
    return payload?.prefs.voiceEnabled ?? true;
  }

  get visionEnabled(): boolean {
    return payload?.prefs.visionEnabled ?? true;
  }

  get maxResults(): number {
    return payload?.prefs.maxResults ?? 6;
  }

  get paired(): boolean {
    return payload?.kelvin?.paired ?? false;
  }

  get kelvin(): NpilotKelvinStatus | null {
    return payload?.kelvin ?? null;
  }

  get models(): string[] {
    return payload?.models ?? [];
  }

  /** Wizard backend choice: "auto" | "local" | "kelvin" (unknown -> "auto"). */
  get backend(): string {
    return payload?.backend ?? payload?.prefs.backend ?? "auto";
  }

  /** A bundled LUSI Engine box ships on this install. Drives the composer's
   *  choice between "let the bundled box come up / explain it" versus routing
   *  to the Kelvin pairing wizard for mic/vision. */
  get lusiPresent(): boolean {
    return payload?.bundledBox === true;
  }

  get cloudEnabled(): boolean {
    return payload?.cloudEnabled ?? payload?.prefs.cloudEnabled ?? false;
  }

  get local(): NpilotLocalStatus | null {
    return payload?.local ?? null;
  }

  /** The bundled local tier (OpenVINO/ONNX services on loopback) is reachable with chat models. */
  get localReady(): boolean {
    return payload?.local?.reachable === true && (payload?.local?.models?.length ?? 0) > 0;
  }

  /** The local tier is expected to come up (a bundled LUSI box ships and the
   *  engine is booting) but is not yet answerable. The composer shows the
   *  equalizer + a "starting" card for this state instead of a dead offline. */
  get localBooting(): boolean {
    if (this.localReady) return false;
    return payload?.local?.booting === true;
  }

  /** Any chat rung available: bundled-local or Kelvin. */
  get aiReady(): boolean {
    return this.localReady || this.paired;
  }

  /** STT rung available: local LUSI Whisper (NPU-first) or the paired Kelvin gateway.
   *  `local.stt` is honest — the box probes the OpenVINO runtime and never
   *  advertises a voice lane that would 503 on first use — so trust it rather
   *  than inferring readiness from "reachable with chat models". */
  get sttReady(): boolean {
    return payload?.local?.stt === true || this.paired;
  }

  /** Why the local STT lane is unavailable, when the box reports a reason
   *  (e.g. `OV_RUNTIME_NOT_FOUND: no validated installation ...`). Surfaced in
   *  the composer footer so a missing voice lane is observable, not silent. */
  get sttDetail(): string | null {
    return payload?.local?.sttDetail ?? null;
  }

  /** Vision rung available: LUSI Engine local vision (Florence-2 / Qwen3-VL
   *  ONNX), the labeled cloud boost, or the paired Kelvin gateway. The local
   *  LUSI tier is the PRIMARY N-Pilot experience — Kelvin/cloud are optional. */
  get visionReady(): boolean {
    const localVision = payload?.local?.vision === true;
    return (
      localVision ||
      this.paired ||
      (this.cloudEnabled && (payload?.local?.cloudModels?.length ?? 0) > 0)
    );
  }

  /** Can attach a screenshot/frame at all. Distinct from `visionChatAvailable`:
   *  capture is always allowed; *chatting* about it requires a model that can
   *  consume images. A local-only config often has describe (Florence-2) but
   *  not multi-turn image chat (G03). */
  get visionCaptureAvailable(): boolean {
    return this.visionReady || this.paired;
  }

  /** A model that can actually reason about an attached image IN conversation.
   *  Local LUSI vision (Florence-2) is one-shot describe, not image chat, so
   *  only Kelvin or an enabled cloud image model gives a real image-chat route.
   *  The composer uses this to label "attach + describe" vs "ask in chat". */
  get visionChatAvailable(): boolean {
    if (this.paired) return true; // Kelvin image models can answer in chat
    const cloudImage = (payload?.local?.cloudModels ?? []).some((m) =>
      /vl|vision|gpt-4o|gemini/i.test(m),
    );
    if (this.cloudEnabled && cloudImage) return true;
    // Local-only: describe route exists but is NOT conversational image-chat.
    return false;
  }

  async init(): Promise<void> {
    await refresh();
  }

  async ask(prompt: string, history: NpilotTurn[], images: string[] = []): Promise<NpilotAskResult> {
    return (await terminalBus.invoke(TerminalCommand.NaiNpilotAsk, {
      prompt,
      history: history as unknown[],
      images,
    })) as unknown as NpilotAskResult;
  }

  /// Streaming chat (G06/B2). Kicks a backend stream and forwards each token
  /// via `onDelta(requestId, delta, done, model, provider)`; resolves with the
  /// final answer envelope when the stream completes. Returns `{cancel}` to
  /// stop the backend request. Ignores deltas from other/stale request IDs.
  async askStream(
    prompt: string,
    history: NpilotTurn[],
    images: string[],
    requestId: string,
    onDelta: (delta: string, done: boolean, model: string, provider: string) => void,
  ): Promise<NpilotAskResult> {
    let unsub: (() => void) | null = null;
    const listener = terminalBus.subscribe(TerminalEvent.NaiNpilotDelta, (event) => {
      const p = (event.payload ?? {}) as {
        requestId: string;
        delta: string;
        done: boolean;
        model: string;
        provider: string;
      };
      if (p.requestId !== requestId) return; // stale/other stream
      onDelta(p.delta, p.done, p.model, p.provider);
    });
    try {
      unsub = await listener;
    } catch {
      throw new Error("NPILOT_SUBSCRIBE_FAILED");
    }
    try {
      return (await terminalBus.invoke(TerminalCommand.NaiNpilotAskStream, {
        prompt,
        history: history as unknown[],
        images,
        requestId,
        conversationId: null,
        maxTokens: null,
      })) as unknown as NpilotAskResult;
    } finally {
      unsub?.();
    }
  }

  async suggest(query: string): Promise<{ suggestion: string | null }> {
    return (await terminalBus.invoke(TerminalCommand.NaiNpilotSuggest, { query })) as unknown as {
      suggestion: string | null;
    };
  }

  /// Copilot Vision-style frame of the foreground window (JPEG data URL).
  async capture(): Promise<{ image: string; title: string }> {
    return (await terminalBus.invoke(TerminalCommand.NaiNpilotCapture)) as unknown as {
      image: string;
      title: string;
    };
  }

  /// G09 / Phase C1 vision picker targets: the windows and screens the user
  /// may explicitly choose to share (consent + source identity). Never the
  /// implicit foreground window after Weg focus (G05).
  async visionTargets(): Promise<{
    windows: { hwnd: number; title: string; foreground: boolean; process: string }[];
    screens: { monitorId: string; name: string; primary: boolean }[];
  }> {
    return (await terminalBus.invoke(TerminalCommand.NaiNpilotVisionTargets)) as unknown as {
      windows: { hwnd: number; title: string; foreground: boolean; process: string }[];
      screens: { monitorId: string; name: string; primary: boolean }[];
    };
  }

  /// G09 / Phase C1 - capture an EXPLICITLY chosen share target by id. The
  /// returned source title names the shared window/screen for the HUD.
  async captureTarget(target: {
    kind: "window" | "screen";
    hwnd?: number;
    monitorId?: string;
  }): Promise<{ image: string; title: string; isScreen: boolean }> {
    return (await terminalBus.invoke(TerminalCommand.NaiNpilotCaptureTarget, {
      target,
    })) as unknown as { image: string; title: string; isScreen: boolean };
  }

  /// Whisper STT through the local tier or the paired Kelvin gateway.
  async transcribe(audioBase64: string, mimeType: string): Promise<{ text: string }> {
    return (await terminalBus.invoke(TerminalCommand.NaiNpilotTranscribe, {
      audioBase64,
      mimeType,
    })) as unknown as { text: string };
  }

  /// Wizard: persist the backend choice (+ cloud boost policy). The returned
  /// broadcast re-renders the composer; the prefs are updated optimistically
  /// so the chooser responds instantly.
  async setBackend(backend: string, cloudEnabled: boolean): Promise<void> {
    if (payload) {
      payload = { ...payload, backend, cloudEnabled };
    }
    await terminalBus.invoke(TerminalCommand.NaiNpilotSetBackend, { backend, cloudEnabled });
  }

  /// Fresh probe of every ladder rung (bypasses the session cache).
  async probeBackend(): Promise<void> {
    try {
      const result = (await terminalBus.invoke(
        TerminalCommand.NaiNpilotBackendProbe,
      )) as unknown as NpilotStatePayload;
      if (payload) {
        payload = {
          ...payload,
          backend: result.backend,
          cloudEnabled: result.cloudEnabled,
          local: result.local,
          kelvin: result.kelvin,
        };
      }
    } catch {
      // keep the last known state
    }
  }

  /// Kernel fuzzy-search lane (the same nai-search-core the launcher uses):
  /// index the app inventory once, then query lexically per keystroke with
  /// optional Kelvin semantic hits fused by the kernel.
  async indexApps(entries: NaiAppEntry[]): Promise<void> {
    try {
      await terminalBus.invoke(TerminalCommand.NaiLocalIndex, {
        items: entries.map((app) => ({
          id: app.id,
          group: 0,
          primary: app.name,
          aliases: [],
          filename: null,
          initials: null,
          description: app.description ?? null,
        })),
      });
    } catch {
      // kernel unavailable — the composer falls back to plain filtering
    }
  }

  async searchApps(
    query: string,
    limit: number,
  ): Promise<{ id: string; score: number; kind: string }[]> {
    const results = (await terminalBus.invoke(TerminalCommand.NaiLocalSearch, {
      query,
      limit,
      semantic: null,
    })) as { id: string; score: number; kind: string }[];
    return results ?? [];
  }

  async ensureApps(): Promise<NaiAppEntry[]> {
    if (!apps) {
      try {
        apps = (await terminalBus.invoke(TerminalCommand.NaiApps)) as unknown as NaiAppEntry[];
      } catch {
        apps = [];
      }
    }
    return apps;
  }

  async launchApp(id: string): Promise<void> {
    await terminalBus.invoke(TerminalCommand.NaiLaunch, { id });
  }

  async launchVoice(): Promise<void> {
    try {
      await terminalBus.invoke(TerminalCommand.NaiCastStartExperimental);
    } catch {
      // Voice ingress unavailable; the composer stays usable with typing.
    }
  }
}

export const npilot = new NpilotStore();
