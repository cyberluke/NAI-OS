import type {
  BusCommandName,
  BusEventPayload,
  BusUnsubscribe,
  ComputeDispatchRequest,
  ComputeInventory,
  ComputeRouteDecision,
  HostWebviewHandle,
  HostWindowHandle,
  HlcStamp,
  MonitorRef,
  NafEnvelope,
  NodeDescriptor,
  NodeId,
  Point2D,
  Rect2D,
  SeatLeaseGrant,
  Size2D,
  StreamSeatConfig,
  StreamSeatHandle,
  SurfaceDescriptor,
} from "./types.ts";
import { STREAM_FRAME_HEADER_SIZE, STREAM_FRAME_MAGIC } from "./stream-codec.ts";

// ---------------------------------------------------------------------------
// GoF Strategy Interface
// ---------------------------------------------------------------------------

export type TransportKind =
  | "runtime-bridge"
  | "naf-websocket"
  | "memory-loopback";

export interface TerminalTransport {
  readonly kind: TransportKind;
  invoke<T = unknown>(
    command: BusCommandName,
    args?: Record<string, unknown>,
  ): Promise<T>;
  subscribe<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe>;
  sendNaf<T = unknown>(envelope: NafEnvelope): Promise<T>;
  getWindowHandle(label?: string): HostWindowHandle;
  getWebviewHandle?(label?: string): HostWebviewHandle;
  close(): Promise<void>;
}

// ---------------------------------------------------------------------------
// Dynamic Runtime Bridge Globals (zero static @tauri-apps/* / @seelen-ui/* imports)
// ---------------------------------------------------------------------------

interface NaiBusGlobal {
  windowLabel?: string;
  invoke?: <T = unknown>(
    command: string,
    args?: Record<string, unknown>,
  ) => Promise<T>;
  subscribe?: <T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ) => Promise<BusUnsubscribe> | BusUnsubscribe;
  sendNaf?: <T = unknown>(envelope: NafEnvelope) => Promise<T>;
  getWindowHandle?: (label?: string) => HostWindowHandle;
}

interface TauriInternalsGlobal {
  invoke?: <T = unknown>(
    cmd: string,
    args?: Record<string, unknown>,
    options?: Record<string, unknown>,
  ) => Promise<T>;
  transformCallback?: (
    callback: (payload: unknown) => void,
    once?: boolean,
  ) => number;
  metadata?: {
    currentWindow?: { label?: string };
    currentWebview?: { label?: string };
  };
}

interface TauriEventPluginInternalsGlobal {
  unregisterListener?: (event: string, eventId: number) => void;
}

interface TaiIpcGlobal {
  windowLabel?: string;
  invoke?: <T = unknown>(
    cmd: string,
    args?: Record<string, unknown>,
  ) => Promise<T>;
  listen?: <T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ) => Promise<BusUnsubscribe> | BusUnsubscribe;
  send?: (channel: string, payload: unknown) => Promise<void> | void;
}

interface RuntimeScope {
  __NAI_BUS__?: NaiBusGlobal;
  __TAURI_INTERNALS__?: TauriInternalsGlobal;
  __TAURI_EVENT_PLUGIN_INTERNALS__?: TauriEventPluginInternalsGlobal;
  __TAI_IPC__?: TaiIpcGlobal;
  devicePixelRatio?: number;
  innerWidth?: number;
  innerHeight?: number;
  document?: {
    hidden?: boolean;
  };
}

function getRuntimeScope(): RuntimeScope {
  return globalThis as unknown as RuntimeScope;
}

function isRect2D(pos: Point2D | Rect2D): pos is Rect2D {
  return "left" in pos && "top" in pos && "right" in pos && "bottom" in pos;
}

function nextId(prefix: string): string {
  const cryptoObj = globalThis.crypto;
  if (cryptoObj && typeof cryptoObj.randomUUID === "function") {
    return `${prefix}-${cryptoObj.randomUUID()}`;
  }
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

// ---------------------------------------------------------------------------
// 1. RuntimeBridgeTransport (Dynamic Global Bridge + Browser/Test Fallback)
// ---------------------------------------------------------------------------

export interface RuntimeBridgeOptions {
  defaultWindowLabel?: string;
  fallbackCommands?: Record<
    string,
    (args?: Record<string, unknown>) => unknown | Promise<unknown>
  >;
}

const BENIGN_TELEMETRY_COMMANDS = new Set<string>([
  "record_boot_stage",
  "set_current_widget_status",
]);

function isExtensionOptionalCommand(command: string): boolean {
  return (
    command === "get_ffmpeg" ||
    command === "get_demucs" ||
    command.startsWith("nai_") ||
    command.startsWith("provisioning_") ||
    command.startsWith("audio_") ||
    command.startsWith("get_audio_") ||
    command.startsWith("get_focus_prediction") ||
    command.startsWith("get_predictive_dock_") ||
    command.includes("predictive_dock") ||
    command === "promote_predictive_dock_model" ||
    command === "rollback_predictive_dock_model" ||
    command === "set_predictive_dock_local_variant" ||
    command === "train_predictive_dock_model"
  );
}

function mapDeskCommandForTauri(
  command: string,
  args?: Record<string, unknown>,
): { cmd: string; payload: Record<string, unknown> } {
  const raw = args ?? {};
  switch (command) {
    case "desk.nodes":
      return { cmd: "desk_nodes", payload: {} };
    case "desk.outputs":
      return { cmd: "desk_monitors", payload: raw.nodeId ? { nodeId: raw.nodeId } : {} };
    case "desk.windows":
      return { cmd: "desk_surfaces", payload: raw.nodeId ? { nodeId: raw.nodeId } : {} };
    case "desk.surface.focus":
      return {
        cmd: "desk_focus_surface",
        payload: { surfaceId: raw.surfaceId, ...(raw.nodeId ? { nodeId: raw.nodeId } : {}) },
      };
    case "desk.app.launch":
      return { cmd: "desk_launch_app", payload: { request: raw } };
    case "fdc.broadcast":
      return {
        cmd: "fdc_broadcast",
        payload: {
          context: raw.context,
          ...(raw.metadata !== undefined ? { metadata: raw.metadata } : {}),
          ...(raw.channelId !== undefined ? { channelId: raw.channelId } : {}),
        },
      };
    case "fdc.raiseIntent":
      return { cmd: "fdc_raise_intent", payload: { request: raw } };
    case "fdc.getCurrentContext":
      return {
        cmd: "fdc_get_context",
        payload: {
          contextType: typeof raw.contextType === "string" ? raw.contextType : "*",
          ...(raw.channelId !== undefined ? { channelId: raw.channelId } : {}),
        },
      };
    case "fdc.joinUserChannel":
      return { cmd: "fdc_join_channel", payload: { channelId: raw.channelId } };
    case "fdc.clearContext":
      return { cmd: "fdc_clear_context", payload: raw };
    case "surface.stream.open":
      return { cmd: "surface_stream_open", payload: { config: raw } };
    case "surface.stream.close":
      return { cmd: "surface_stream_close", payload: { streamId: raw.streamId } };
    case "surface.input.lease":
      return { cmd: "surface_input_lease", payload: raw };
    case "surface.input.preempt":
      return { cmd: "surface_input_preempt", payload: raw };
    case "compute.inventory":
      return { cmd: "compute_inventory", payload: raw.nodeId ? { nodeId: raw.nodeId } : {} };
    case "compute.dispatch":
      return { cmd: "compute_dispatch", payload: { request: raw } };
    default:
      return { cmd: command, payload: raw };
  }
}

function normalizeDeskResponseForBus<T>(command: string, result: unknown): T {
  if (command === "desk.nodes" && Array.isArray(result)) {
    return result.map((item) => {
      const r = item as Record<string, unknown>;
      if ("nodeId" in r) return r;
      const id = String(r.id ?? "local");
      const osRaw = typeof r.os_family === "string" ? r.os_family : "unknown";
      const osFamily = osRaw.startsWith("windows")
        ? "windows"
        : osRaw.startsWith("linux")
          ? "linux"
          : osRaw === "wsl2"
            ? "wsl2"
            : osRaw === "os2_warp"
              ? "os2"
              : osRaw === "free_dos"
                ? "dos"
                : osRaw === "hp_ux"
                  ? "hp_ux"
                  : osRaw === "ibm_aix"
                    ? "ibm_aix"
                    : osRaw === "sun_solaris"
                      ? "sun_solaris"
                      : "unknown";
      return {
        nodeId: id,
        hostname: String(r.hostname ?? id),
        osFamily,
        arch: typeof r.arch === "string" ? r.arch : undefined,
        capabilities: Array.isArray(r.capabilities) ? r.capabilities : [],
        health: r.online === false ? "offline" : "healthy",
        isLocal: id === "local" || id === "localhost",
      };
    }) as T;
  }

  if (command === "desk.outputs" && Array.isArray(result)) {
    return result.map((item) => {
      const r = item as Record<string, unknown>;
      if ("rect" in r) return r;
      const b = (r.bounds ?? {}) as Record<string, number>;
      const x = Number(b.x ?? 0);
      const y = Number(b.y ?? 0);
      const w = Number(b.width ?? 0);
      const h = Number(b.height ?? 0);
      return {
        id: String(r.id ?? ""),
        name: String(r.name ?? ""),
        rect: { left: x, top: y, right: x + w, bottom: y + h },
        scaleFactor: Number(r.scale_factor ?? 1),
        isPrimary: Boolean(r.is_primary),
      };
    }) as T;
  }

  if (command === "compute.inventory" && Array.isArray(result)) {
    return result.map((item) => {
      const r = item as Record<string, unknown>;
      if ("nodeId" in r) return r;
      const accels = Array.isArray(r.accelerators)
        ? r.accelerators.map((a) => {
            const acc = a as Record<string, unknown>;
            const rawKind = String(acc.kind ?? "cpu");
            const kind = rawKind.includes("npu")
              ? "npu"
              : rawKind === "cuda" || rawKind === "vulkan" || rawKind === "direct_ml" || rawKind.includes("gpu")
                ? "gpu"
                : "cpu";
            return {
              id: String(acc.id ?? ""),
              kind,
              name: String(acc.name ?? ""),
              vramMb: typeof acc.vram_total_mb === "number" ? acc.vram_total_mb : undefined,
              tops: typeof acc.int8_tops === "number" ? acc.int8_tops : undefined,
            };
          })
        : [];
      return {
        nodeId: String(r.node_id ?? "local"),
        accelerators: accels,
        loadedModels: Array.isArray(r.loaded_models) ? r.loaded_models : [],
        activeTasks: Number(r.queue_depth ?? 0),
      };
    }) as T;
  }

  if (command === "fdc.getCurrentContext" && result && typeof result === "object") {
    const r = result as Record<string, unknown>;
    if ("context" in r && r.context && typeof r.context === "object") {
      const c = r.context as Record<string, unknown>;
      if ("context_type" in c && !("type" in c)) {
        const meta = (r.metadata ?? {}) as Record<string, unknown>;
        const src = (meta.source ?? {}) as Record<string, unknown>;
        return {
          context: {
            type: String(c.context_type ?? ""),
            ...(c.id !== undefined ? { id: c.id } : {}),
            ...(c.name !== undefined ? { name: c.name } : {}),
            ...((c.payload && typeof c.payload === "object") ? (c.payload as Record<string, unknown>) : {}),
          },
          metadata: {
            ...(meta.source ? { source: { appId: String(src.app_id ?? src.appId ?? "") } } : {}),
            ...(meta.timestamp !== undefined ? { timestamp: meta.timestamp } : {}),
            ...(meta.trace_id !== undefined ? { traceId: meta.trace_id } : {}),
          },
        } as T;
      }
    }
  }

  return result as T;
}

export class RuntimeBridgeTransport implements TerminalTransport {
  readonly kind = "runtime-bridge" as const;

  private readonly defaultWindowLabel: string;
  private readonly fallbackCommands: Map<
    string,
    (args?: Record<string, unknown>) => unknown | Promise<unknown>
  >;
  private readonly localSubscribers = new Map<
    string,
    Set<(event: BusEventPayload<unknown>) => void>
  >();
  private readonly tauriUnlisteners = new Set<() => Promise<void>>();
  private readonly windowHandles = new Map<string, HostWindowHandle>();
  private readonly webviewHandles = new Map<string, HostWebviewHandle>();

  constructor(options: RuntimeBridgeOptions = {}) {
    this.defaultWindowLabel = options.defaultWindowLabel ?? "main";
    this.fallbackCommands = new Map(
      Object.entries(options.fallbackCommands ?? {}),
    );
  }

  /** Detect which dynamic host bridge is currently injected on `globalThis`. */
  detectActiveBridge(): "nai-bus" | "tauri" | "tai" | "browser-fallback" {
    const scope = getRuntimeScope();
    if (scope.__NAI_BUS__?.invoke) return "nai-bus";
    if (scope.__TAURI_INTERNALS__?.invoke) return "tauri";
    if (scope.__TAI_IPC__?.invoke) return "tai";
    return "browser-fallback";
  }

  async invoke<T = unknown>(
    command: BusCommandName,
    args?: Record<string, unknown>,
  ): Promise<T> {
    const scope = getRuntimeScope();

    if (scope.__NAI_BUS__?.invoke) {
      return await scope.__NAI_BUS__.invoke<T>(command, args);
    }

    if (scope.__TAURI_INTERNALS__?.invoke) {
      if (isExtensionOptionalCommand(command)) {
        return await scope.__TAURI_INTERNALS__.invoke<T>("extension_invoke", {
          method: command,
          payload: args ?? {},
        });
      }
      const { cmd, payload } = mapDeskCommandForTauri(command, args);
      const raw = await scope.__TAURI_INTERNALS__.invoke<unknown>(cmd, payload);
      return normalizeDeskResponseForBus<T>(command, raw);
    }

    if (scope.__TAI_IPC__?.invoke) {
      return await scope.__TAI_IPC__.invoke<T>(command, args);
    }

    const fallback = this.fallbackCommands.get(command);
    if (fallback) {
      return (await fallback(args)) as T;
    }

    if (BENIGN_TELEMETRY_COMMANDS.has(command)) {
      return undefined as T;
    }

    if (command === "get_self_window_handle") {
      return 0 as T;
    }

    throw new Error(
      `RuntimeBridgeTransport: no native IPC bridge (__NAI_BUS__, __TAURI_INTERNALS__, __TAI_IPC__) available for command "${command}"`,
    );
  }

  async subscribe<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe> {
    return await this.subscribeTarget<T>(event, { kind: "Any" }, handler);
  }

  private async subscribeTarget<T = unknown>(
    event: string,
    target: { kind: "Any" } | { kind: "Window"; label: string } | { kind: "Webview"; label: string },
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe> {
    const scope = getRuntimeScope();
    const wrapped = handler as (event: BusEventPayload<unknown>) => void;

    if (scope.__NAI_BUS__?.subscribe) {
      const unsub = await scope.__NAI_BUS__.subscribe<T>(event, handler);
      return () => {
        unsub();
      };
    }

    if (
      scope.__TAURI_INTERNALS__?.invoke &&
      scope.__TAURI_INTERNALS__?.transformCallback
    ) {
      const invokeFn = scope.__TAURI_INTERNALS__.invoke;
      const callbackId = scope.__TAURI_INTERNALS__.transformCallback(
        (rawEvent: unknown) => {
          const normalized = normalizeTauriEvent<T>(event, rawEvent);
          handler(normalized);
        },
        false,
      );
      const eventId = await invokeFn<number>("plugin:event|listen", {
        event,
        target,
        handler: callbackId,
      });

      const unlisten = async () => {
        scope.__TAURI_EVENT_PLUGIN_INTERNALS__?.unregisterListener?.(
          event,
          eventId,
        );
        await invokeFn("plugin:event|unlisten", { event, eventId }).catch(
          () => {},
        );
      };
      this.tauriUnlisteners.add(unlisten);
      return () => {
        this.tauriUnlisteners.delete(unlisten);
        void unlisten();
      };
    }

    if (scope.__TAI_IPC__?.listen) {
      const unsub = await scope.__TAI_IPC__.listen<T>(event, handler);
      return () => {
        unsub();
      };
    }

    // Browser / headless fallback subscriber registry
    let set = this.localSubscribers.get(event);
    if (!set) {
      set = new Set();
      this.localSubscribers.set(event, set);
    }
    set.add(wrapped);
    return () => {
      set?.delete(wrapped);
      if (set && set.size === 0) {
        this.localSubscribers.delete(event);
      }
    };
  }

  /** Dispatch a local fallback event (useful in browser/preview environments). */
  emitLocal<T = unknown>(event: string, payload: T): void {
    const listeners = this.localSubscribers.get(event);
    if (!listeners) return;
    const envelope: BusEventPayload<T> = { event, payload };
    for (const listener of [...listeners]) {
      listener(envelope);
    }
  }

  async sendNaf<T = unknown>(envelope: NafEnvelope): Promise<T> {
    const scope = getRuntimeScope();
    if (scope.__NAI_BUS__?.sendNaf) {
      return await scope.__NAI_BUS__.sendNaf<T>(envelope);
    }
    if (envelope.kind === "event" && envelope.event) {
      this.emitLocal(envelope.event, envelope.payload);
      if (scope.__TAI_IPC__?.send) {
        await scope.__TAI_IPC__.send(envelope.event, envelope.payload);
      }
      return undefined as T;
    }
    if (envelope.method) {
      return await this.invoke<T>(envelope.method, envelope.args);
    }
    throw new Error("RuntimeBridgeTransport.sendNaf requires envelope.method");
  }

  getWindowHandle(label?: string): HostWindowHandle {
    const scope = getRuntimeScope();
    const resolvedLabel =
      label ??
      scope.__NAI_BUS__?.windowLabel ??
      scope.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ??
      scope.__TAURI_INTERNALS__?.metadata?.currentWebview?.label ??
      scope.__TAI_IPC__?.windowLabel ??
      this.defaultWindowLabel;

    if (scope.__NAI_BUS__?.getWindowHandle) {
      return scope.__NAI_BUS__.getWindowHandle(resolvedLabel);
    }

    const existing = this.windowHandles.get(resolvedLabel);
    if (existing) return existing;

    const handle = this.createWindowHandle(resolvedLabel);
    this.windowHandles.set(resolvedLabel, handle);
    return handle;
  }

  getWebviewHandle(label?: string): HostWebviewHandle {
    const scope = getRuntimeScope();
    const resolvedLabel =
      label ??
      scope.__NAI_BUS__?.windowLabel ??
      scope.__TAURI_INTERNALS__?.metadata?.currentWebview?.label ??
      scope.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ??
      scope.__TAI_IPC__?.windowLabel ??
      this.defaultWindowLabel;

    const existing = this.webviewHandles.get(resolvedLabel);
    if (existing) return existing;

    const handle = this.createWebviewHandle(resolvedLabel);
    this.webviewHandles.set(resolvedLabel, handle);
    return handle;
  }

  async close(): Promise<void> {
    const unlisteners = [...this.tauriUnlisteners];
    this.tauriUnlisteners.clear();
    await Promise.allSettled(unlisteners.map((fn) => fn()));
    this.localSubscribers.clear();
    this.windowHandles.clear();
    this.webviewHandles.clear();
  }

  private createWebviewHandle(label: string): HostWebviewHandle {
    const hasTauri = () => Boolean(getRuntimeScope().__TAURI_INTERNALS__?.invoke);
    const invokeWebview = async <T = unknown>(
      cmd: string,
      args: Record<string, unknown> = {},
    ): Promise<T> => {
      return await this.invoke<T>(cmd, { label, ...args });
    };

    return {
      label,
      position: async () => {
        if (hasTauri()) {
          return await invokeWebview<Point2D>("plugin:webview|webview_position");
        }
        return { x: 0, y: 0 };
      },
      size: async () => {
        if (hasTauri()) {
          return await invokeWebview<Size2D>("plugin:webview|webview_size");
        }
        return {
          width: getRuntimeScope().innerWidth ?? 0,
          height: getRuntimeScope().innerHeight ?? 0,
        };
      },
      setFocus: async () => {
        if (hasTauri()) {
          await invokeWebview("plugin:webview|set_webview_focus");
        }
      },
      setZoom: async (zoom: number) => {
        if (hasTauri()) {
          await invokeWebview("plugin:webview|set_webview_zoom", { value: zoom });
        }
      },
      listen: async <T = unknown>(
        event: string,
        handler: (event: BusEventPayload<T>) => void,
      ): Promise<BusUnsubscribe> => {
        return await this.subscribeTarget<T>(
          event,
          { kind: "Webview", label },
          handler,
        );
      },
      emit: async (event: string, payload?: unknown) => {
        if (hasTauri()) {
          await this.invoke("plugin:event|emit", { event, payload });
        } else {
          this.emitLocal(event, payload);
        }
      },
    };
  }

  private createWindowHandle(label: string): HostWindowHandle {
    const state = {
      visible: true,
      focusable: true,
      alwaysOnTop: false,
      ignoreCursorEvents: false,
      position: { x: 0, y: 0 },
      size: {
        width: getRuntimeScope().innerWidth ?? 0,
        height: getRuntimeScope().innerHeight ?? 0,
      },
    };

    const hasTauri = () => Boolean(getRuntimeScope().__TAURI_INTERNALS__?.invoke);
    const invokeWindow = async <T = unknown>(
      cmd: string,
      args: Record<string, unknown> = {},
    ): Promise<T> => {
      return await this.invoke<T>(cmd, { label, ...args });
    };

    return {
      label,
      show: async () => {
        state.visible = true;
        if (hasTauri()) {
          await invokeWindow("plugin:window|show");
        }
      },
      hide: async () => {
        state.visible = false;
        if (hasTauri()) {
          await invokeWindow("plugin:window|hide");
        }
      },
      focus: async () => {
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_focus");
        }
      },
      setFocus: async () => {
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_focus");
        }
      },
      close: async () => {
        state.visible = false;
        if (hasTauri()) {
          await invokeWindow("plugin:window|close");
        }
      },
      isVisible: async () => {
        if (hasTauri()) {
          return await invokeWindow<boolean>("plugin:window|is_visible");
        }
        const doc = getRuntimeScope().document;
        return doc && typeof doc.hidden === "boolean"
          ? !doc.hidden && state.visible
          : state.visible;
      },
      setFocusable: async (focusable: boolean) => {
        state.focusable = focusable;
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_focusable", {
            value: focusable,
          });
        }
      },
      setResizable: async (resizable: boolean) => {
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_resizable", {
            value: resizable,
          });
        }
      },
      setPosition: async (position: Point2D | Rect2D) => {
        if (isRect2D(position)) {
          const x = Math.round(position.left);
          const y = Math.round(position.top);
          const width = Math.max(0, Math.round(position.right - position.left));
          const height = Math.max(0, Math.round(position.bottom - position.top));
          state.position = { x, y };
          if (width > 0 && height > 0) {
            state.size = { width, height };
          }
          if (hasTauri()) {
            await invokeWindow("plugin:window|set_position", {
              value: { Physical: { x, y } },
            });
            if (width > 0 && height > 0) {
              await invokeWindow("plugin:window|set_size", {
                value: { Physical: { width, height } },
              });
            }
          }
          return;
        }
        const x = Math.round(position.x);
        const y = Math.round(position.y);
        state.position = { x, y };
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_position", {
            value: { Physical: { x, y } },
          });
        }
      },
      setSize: async (size: Size2D) => {
        const width = Math.max(0, Math.round(size.width));
        const height = Math.max(0, Math.round(size.height));
        state.size = { width, height };
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_size", {
            value: { Physical: { width, height } },
          });
        }
      },
      innerPosition: async () => {
        if (hasTauri()) {
          return await invokeWindow<Point2D>("plugin:window|inner_position");
        }
        return { ...state.position };
      },
      innerSize: async () => {
        if (hasTauri()) {
          return await invokeWindow<Size2D>("plugin:window|inner_size");
        }
        return { ...state.size };
      },
      outerPosition: async () => {
        if (hasTauri()) {
          return await invokeWindow<Point2D>("plugin:window|outer_position");
        }
        return { ...state.position };
      },
      outerSize: async () => {
        if (hasTauri()) {
          return await invokeWindow<Size2D>("plugin:window|outer_size");
        }
        return { ...state.size };
      },
      scaleFactor: async () => {
        if (hasTauri()) {
          return await invokeWindow<number>("plugin:window|scale_factor");
        }
        return getRuntimeScope().devicePixelRatio || 1;
      },
      setAlwaysOnTop: async (alwaysOnTop: boolean) => {
        state.alwaysOnTop = alwaysOnTop;
        if (hasTauri()) {
          await invokeWindow("plugin:window|set_always_on_top", {
            value: alwaysOnTop,
          });
        }
      },
      setIgnoreCursorEvents: async (ignore: boolean) => {
        state.ignoreCursorEvents = ignore;
        if (hasTauri()) {
          try {
            await this.invoke("set_self_ignore_cursor_events", { ignore });
          } catch {
            await invokeWindow("plugin:window|set_ignore_cursor_events", {
              value: ignore,
            });
          }
        }
      },
      startDragging: async () => {
        if (hasTauri()) {
          await invokeWindow("plugin:window|start_dragging");
        }
      },
      onResized: async (handler) => {
        return await this.subscribeTarget<Size2D>(
          "tauri://resize",
          { kind: "Window", label },
          handler,
        );
      },
      onMoved: async (handler) => {
        return await this.subscribeTarget<Point2D>(
          "tauri://move",
          { kind: "Window", label },
          handler,
        );
      },
      onScaleChanged: async (handler) => {
        return await this.subscribeTarget<{ scaleFactor: number; size: Size2D }>(
          "tauri://scale-change",
          { kind: "Window", label },
          handler,
        );
      },
      onFocusChanged: async (handler) => {
        return await this.subscribeTarget<boolean>(
          "tauri://focus",
          { kind: "Window", label },
          handler,
        );
      },
    };
  }
}

function normalizeTauriEvent<T>(
  eventName: string,
  raw: unknown,
): BusEventPayload<T> {
  if (raw !== null && typeof raw === "object" && "payload" in raw) {
    const obj = raw as {
      event?: string;
      payload: T;
      windowLabel?: string;
    };
    return {
      event: obj.event ?? eventName,
      payload: obj.payload,
      ...(obj.windowLabel !== undefined ? { windowLabel: obj.windowLabel } : {}),
    };
  }
  return {
    event: eventName,
    payload: raw as T,
  };
}

// ---------------------------------------------------------------------------
// 2. NafWebSocketTransport (JSON-framed NAF/1 over WebSocket)
// ---------------------------------------------------------------------------

export interface WebSocketLike {
  readonly readyState: number;
  binaryType?: "blob" | "arraybuffer" | string;
  onopen: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
  onclose: ((ev: unknown) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export interface NafWebSocketOptions {
  url?: string;
  nodeId?: NodeId;
  token?: string;
  autoConnect?: boolean;
  requestTimeoutMs?: number;
  WebSocketImpl?: new (url: string) => WebSocketLike;
}

const WS_CONNECTING = 0;
const WS_OPEN = 1;

export class NafWebSocketTransport implements TerminalTransport {
  readonly kind = "naf-websocket" as const;

  private readonly url: string;
  private readonly nodeId: NodeId;
  private readonly token?: string;
  private readonly requestTimeoutMs: number;
  private readonly WebSocketCtor?: new (url: string) => WebSocketLike;

  private socket: WebSocketLike | null = null;
  private closed = false;
  private readonly outboundQueue: string[] = [];
  private readonly pending = new Map<
    string,
    {
      resolve: (value: unknown) => void;
      reject: (reason: Error) => void;
      timer: ReturnType<typeof setTimeout>;
    }
  >();
  private readonly subscribers = new Map<
    string,
    Set<(event: BusEventPayload<unknown>) => void>
  >();
  private readonly windowHandles = new Map<string, HostWindowHandle>();

  constructor(options: NafWebSocketOptions = {}) {
    this.url = options.url ?? "ws://127.0.0.1:9471/naf";
    this.nodeId = options.nodeId ?? "local-ui";
    this.token = options.token;
    this.requestTimeoutMs = options.requestTimeoutMs ?? 30_000;
    this.WebSocketCtor =
      options.WebSocketImpl ??
      (globalThis.WebSocket as unknown as
        | (new (url: string) => WebSocketLike)
        | undefined);

    if (options.autoConnect !== false && this.WebSocketCtor) {
      this.connect();
    }
  }

  connect(): void {
    if (this.closed) {
      throw new Error("NafWebSocketTransport is already closed");
    }
    if (
      this.socket &&
      (this.socket.readyState === WS_CONNECTING ||
        this.socket.readyState === WS_OPEN)
    ) {
      return;
    }
    if (!this.WebSocketCtor) {
      throw new Error("WebSocket implementation is unavailable in this runtime");
    }

    const wsUrl = this.token
      ? `${this.url}${this.url.includes("?") ? "&" : "?"}token=${encodeURIComponent(this.token)}`
      : this.url;

    const ws = new this.WebSocketCtor(wsUrl);
    ws.binaryType = "arraybuffer";
    this.socket = ws;

    ws.onopen = () => {
      while (this.outboundQueue.length > 0 && ws.readyState === WS_OPEN) {
        const msg = this.outboundQueue.shift();
        if (msg !== undefined) ws.send(msg);
      }
    };

    ws.onmessage = (ev) => {
      this.handleMessage(ev.data);
    };

    ws.onerror = () => {
      // Reject pending only on close to avoid duplicate settlement
    };

    ws.onclose = () => {
      for (const [reqId, entry] of this.pending.entries()) {
        clearTimeout(entry.timer);
        entry.reject(new Error(`NAF WebSocket closed before response (${reqId})`));
      }
      this.pending.clear();
    };
  }

  async invoke<T = unknown>(
    command: BusCommandName,
    args?: Record<string, unknown>,
  ): Promise<T> {
    return await this.sendNaf<T>({
      kind: "request",
      method: command,
      ...(args !== undefined ? { args } : {}),
      sourceNode: this.nodeId,
    });
  }

  subscribe<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe> {
    let set = this.subscribers.get(event);
    const isFirst = !set || set.size === 0;
    if (!set) {
      set = new Set();
      this.subscribers.set(event, set);
    }
    const wrapped = handler as (event: BusEventPayload<unknown>) => void;
    set.add(wrapped);

    if (isFirst && this.socket) {
      this.sendRaw({
        kind: "event",
        event: "bus.subscribe",
        payload: { topic: event },
        sourceNode: this.nodeId,
      });
    }

    return Promise.resolve(() => {
      set?.delete(wrapped);
      if (set && set.size === 0) {
        this.subscribers.delete(event);
        if (this.socket && !this.closed) {
          this.sendRaw({
            kind: "event",
            event: "bus.unsubscribe",
            payload: { topic: event },
            sourceNode: this.nodeId,
          });
        }
      }
    });
  }

  sendNaf<T = unknown>(envelope: NafEnvelope): Promise<T> {
    if (this.closed) {
      return Promise.reject(new Error("NafWebSocketTransport is closed"));
    }

    if (envelope.kind === "event") {
      this.sendRaw({
        ...envelope,
        sourceNode: envelope.sourceNode ?? this.nodeId,
      });
      return Promise.resolve(undefined as T);
    }

    if (!this.socket && this.WebSocketCtor) {
      this.connect();
    }

    const requestId = envelope.requestId ?? nextId("naf");
    const framed: NafEnvelope = {
      ...envelope,
      kind: "request",
      requestId,
      sourceNode: envelope.sourceNode ?? this.nodeId,
    };

    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(requestId);
        reject(
          new Error(
            `NAF request timeout after ${this.requestTimeoutMs}ms: ${envelope.method ?? requestId}`,
          ),
        );
      }, this.requestTimeoutMs);

      this.pending.set(requestId, {
        resolve: resolve as (value: unknown) => void,
        reject,
        timer,
      });

      this.sendRaw(framed);
    });
  }

  getWindowHandle(label = "main"): HostWindowHandle {
    const existing = this.windowHandles.get(label);
    if (existing) return existing;

    const state = {
      visible: true,
      position: { x: 0, y: 0 },
      size: { width: 1280, height: 720 },
    };

    const callSurface = async <T = unknown>(
      action: string,
      extra: Record<string, unknown> = {},
    ): Promise<T> => {
      return await this.invoke<T>(`surface.window.${action}`, {
        label,
        ...extra,
      });
    };

    const handle: HostWindowHandle = {
      label,
      show: async () => {
        state.visible = true;
        await callSurface("show");
      },
      hide: async () => {
        state.visible = false;
        await callSurface("hide");
      },
      focus: async () => {
        await callSurface("focus");
      },
      setFocus: async () => {
        await callSurface("focus");
      },
      close: async () => {
        state.visible = false;
        await callSurface("close");
      },
      isVisible: async () => {
        try {
          return await callSurface<boolean>("isVisible");
        } catch {
          return state.visible;
        }
      },
      setFocusable: async (focusable: boolean) => {
        await callSurface("setFocusable", { focusable });
      },
      setResizable: async (resizable: boolean) => {
        await callSurface("setResizable", { resizable });
      },
      setPosition: async (position: Point2D | Rect2D) => {
        const rectOrPoint = isRect2D(position)
          ? {
            x: position.left,
            y: position.top,
            width: position.right - position.left,
            height: position.bottom - position.top,
          }
          : position;
        state.position = { x: rectOrPoint.x, y: rectOrPoint.y };
        await callSurface("setPosition", { ...rectOrPoint });
      },
      setSize: async (size: Size2D) => {
        state.size = { ...size };
        await callSurface("setSize", { ...size });
      },
      innerPosition: () => Promise.resolve({ ...state.position }),
      innerSize: () => Promise.resolve({ ...state.size }),
      outerPosition: () => Promise.resolve({ ...state.position }),
      outerSize: () => Promise.resolve({ ...state.size }),
      scaleFactor: () => Promise.resolve(1),
      setAlwaysOnTop: async (alwaysOnTop: boolean) => {
        await callSurface("setAlwaysOnTop", { alwaysOnTop });
      },
      setIgnoreCursorEvents: async (ignore: boolean) => {
        await callSurface("setIgnoreCursorEvents", { ignore });
      },
      startDragging: async () => {
        await callSurface("startDragging");
      },
      onResized: async (handler) => {
        return await this.subscribe<Size2D>("surface.window.resized", handler);
      },
      onMoved: async (handler) => {
        return await this.subscribe<Point2D>("surface.window.moved", handler);
      },
      onScaleChanged: async (handler) => {
        return await this.subscribe<{ scaleFactor: number; size: Size2D }>(
          "surface.window.scaleChanged",
          handler,
        );
      },
      onFocusChanged: async (handler) => {
        return await this.subscribe<boolean>(
          "surface.window.focusChanged",
          handler,
        );
      },
    };

    this.windowHandles.set(label, handle);
    return handle;
  }

  close(): Promise<void> {
    this.closed = true;
    for (const [, entry] of this.pending.entries()) {
      clearTimeout(entry.timer);
      entry.reject(new Error("NafWebSocketTransport closed"));
    }
    this.pending.clear();
    this.subscribers.clear();
    this.outboundQueue.length = 0;
    if (this.socket) {
      try {
        this.socket.close(1000, "closed");
      } catch {
        // ignore close errors
      }
      this.socket = null;
    }
    this.windowHandles.clear();
    return Promise.resolve();
  }

  private sendRaw(envelope: NafEnvelope): void {
    const encoded = JSON.stringify(envelope);
    if (this.socket && this.socket.readyState === WS_OPEN) {
      this.socket.send(encoded);
    } else {
      this.outboundQueue.push(encoded);
    }
  }

  private handleMessage(rawData: unknown): void {
    if (rawData instanceof ArrayBuffer) {
      if (rawData.byteLength >= STREAM_FRAME_HEADER_SIZE) {
        const magic = new DataView(rawData).getUint32(0, true);
        if (magic === STREAM_FRAME_MAGIC) {
          const listeners = this.subscribers.get("surface.stream.frame");
          if (!listeners) return;
          const evt: BusEventPayload<ArrayBuffer> = {
            event: "surface.stream.frame",
            payload: rawData,
          };
          for (const listener of [...listeners]) {
            listener(evt as BusEventPayload<unknown>);
          }
        }
      }
      return;
    }

    if (typeof rawData !== "string") return;
    let frame: NafEnvelope;
    try {
      frame = JSON.parse(rawData) as NafEnvelope;
    } catch {
      return;
    }

    if (frame.kind === "response" && frame.requestId) {
      const pending = this.pending.get(frame.requestId);
      if (!pending) return;
      this.pending.delete(frame.requestId);
      clearTimeout(pending.timer);
      if (frame.error || (frame.status !== undefined && frame.status !== 0)) {
        pending.reject(
          new Error(frame.error ?? `NAF error status ${frame.status}`),
        );
      } else {
        pending.resolve(frame.payload);
      }
      return;
    }

    if (frame.kind === "event" && frame.event) {
      const listeners = this.subscribers.get(frame.event);
      if (!listeners) return;
      const evt: BusEventPayload<unknown> = {
        event: frame.event,
        payload: frame.payload,
        ...(frame.stamp !== undefined ? { stamp: frame.stamp } : {}),
        ...(frame.sourceNode !== undefined ? { sourceNode: frame.sourceNode } : {}),
      };
      for (const listener of [...listeners]) {
        listener(evt);
      }
    }
  }
}

// ---------------------------------------------------------------------------
// 3. MemoryLoopbackTransport (Deterministic In-Memory Test & Preview Strategy)
// ---------------------------------------------------------------------------

export type LoopbackCommandHandler = (
  args?: Record<string, unknown>,
) => unknown | Promise<unknown>;

export interface MemoryLoopbackOptions {
  localNodeId?: NodeId;
  nodes?: NodeDescriptor[];
  monitors?: MonitorRef[];
  surfaces?: SurfaceDescriptor[];
  computeInventories?: ComputeInventory[];
}

export class MemoryLoopbackTransport implements TerminalTransport {
  readonly kind = "memory-loopback" as const;

  readonly invocations: Array<{
    command: string;
    args?: Record<string, unknown>;
  }> = [];
  readonly nafLog: NafEnvelope[] = [];

  private readonly localNodeId: NodeId;
  private logicalClock = 0;
  private readonly commandHandlers = new Map<string, LoopbackCommandHandler>();
  private readonly nafHandlers = new Map<
    string,
    (envelope: NafEnvelope) => unknown | Promise<unknown>
  >();
  private readonly subscribers = new Map<
    string,
    Set<(event: BusEventPayload<unknown>) => void>
  >();
  private readonly windowHandles = new Map<string, HostWindowHandle>();

  private nodes: NodeDescriptor[];
  private monitors: MonitorRef[];
  private surfaces: SurfaceDescriptor[];
  private computeInventories: ComputeInventory[];
  private activeStreams = new Map<string, StreamSeatHandle>();
  private activeLeases = new Map<string, SeatLeaseGrant>();

  constructor(options: MemoryLoopbackOptions = {}) {
    this.localNodeId = options.localNodeId ?? "win11-primary";
    this.nodes = options.nodes ?? [
      {
        nodeId: this.localNodeId,
        hostname: "workstation-01",
        osFamily: "windows",
        arch: "x86_64",
        abiVersion: "1.0.0",
        capabilities: ["desk", "fdc3", "streamseat", "compute"],
        health: "healthy",
        isLocal: true,
      },
    ];
    this.monitors = options.monitors ?? [
      {
        id: "monitor-primary",
        nodeId: this.localNodeId,
        name: "Primary Display",
        rect: { left: 0, top: 0, right: 3840, bottom: 2160 },
        workArea: { left: 0, top: 0, right: 3840, bottom: 2100 },
        scaleFactor: 1.5,
        isPrimary: true,
        hdrEnabled: true,
        refreshRateHz: 60,
      },
    ];
    this.surfaces = options.surfaces ?? [];
    this.computeInventories = options.computeInventories ?? [
      {
        nodeId: this.localNodeId,
        osFamily: "windows",
        accelerators: [
          {
            id: "npu-0",
            kind: "npu",
            vendor: "Intel",
            name: "AI Boost NPU",
            tops: 45,
            busyRatio: 0.1,
            backends: ["openvino"],
          },
        ],
        availableModels: ["aion-local"],
        updatedAt: this.nextStamp(),
      },
    ];
  }

  private nextStamp(): HlcStamp {
    this.logicalClock += 1;
    return {
      wallTimeMs: Date.now(),
      logical: this.logicalClock,
      nodeId: this.localNodeId,
      runtimeSequence: this.logicalClock,
    };
  }

  registerCommand(command: BusCommandName, handler: LoopbackCommandHandler): void {
    this.commandHandlers.set(command, handler);
  }

  registerNaf(
    method: string,
    handler: (envelope: NafEnvelope) => unknown | Promise<unknown>,
  ): void {
    this.nafHandlers.set(method, handler);
  }

  setNodes(nodes: NodeDescriptor[]): void {
    this.nodes = [...nodes];
  }

  setMonitors(monitors: MonitorRef[]): void {
    this.monitors = [...monitors];
    this.emit("system::monitors-changed", this.monitors);
  }

  setSurfaces(surfaces: SurfaceDescriptor[]): void {
    this.surfaces = [...surfaces];
  }

  setComputeInventories(inventories: ComputeInventory[]): void {
    this.computeInventories = [...inventories];
  }

  emit<T = unknown>(
    event: string,
    payload: T,
    meta?: { windowLabel?: string; sourceNode?: NodeId },
  ): void {
    const listeners = this.subscribers.get(event);
    if (!listeners) return;
    const envelope: BusEventPayload<T> = {
      event,
      payload,
      stamp: this.nextStamp(),
      ...(meta?.windowLabel !== undefined
        ? { windowLabel: meta.windowLabel }
        : {}),
      ...(meta?.sourceNode !== undefined ? { sourceNode: meta.sourceNode } : {}),
    };
    for (const listener of [...listeners]) {
      listener(envelope);
    }
  }

  async invoke<T = unknown>(
    command: BusCommandName,
    args?: Record<string, unknown>,
  ): Promise<T> {
    this.invocations.push({
      command,
      ...(args !== undefined ? { args } : {}),
    });

    const explicit = this.commandHandlers.get(command);
    if (explicit) {
      return (await explicit(args)) as T;
    }

    return Promise.resolve(this.handleBuiltinCommand(command, args) as T);
  }

  subscribe<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe> {
    let set = this.subscribers.get(event);
    if (!set) {
      set = new Set();
      this.subscribers.set(event, set);
    }
    const wrapped = handler as (event: BusEventPayload<unknown>) => void;
    set.add(wrapped);
    return Promise.resolve(() => {
      set?.delete(wrapped);
      if (set && set.size === 0) {
        this.subscribers.delete(event);
      }
    });
  }

  async sendNaf<T = unknown>(envelope: NafEnvelope): Promise<T> {
    this.nafLog.push(envelope);

    if (envelope.kind === "event" && envelope.event) {
      this.emit(envelope.event, envelope.payload, {
        ...(envelope.sourceNode !== undefined
          ? { sourceNode: envelope.sourceNode }
          : {}),
      });
      return undefined as T;
    }

    if (envelope.method) {
      const explicitNaf = this.nafHandlers.get(envelope.method);
      if (explicitNaf) {
        return (await explicitNaf(envelope)) as T;
      }
      return await this.invoke<T>(envelope.method, envelope.args);
    }

    throw new Error("MemoryLoopbackTransport.sendNaf requires envelope.method");
  }

  getWindowHandle(label = "main"): HostWindowHandle {
    const existing = this.windowHandles.get(label);
    if (existing) return existing;

    const state = {
      visible: true,
      focusable: true,
      alwaysOnTop: false,
      ignoreCursorEvents: false,
      position: { x: 100, y: 100 },
      size: { width: 800, height: 600 },
      scaleFactor: 1,
    };

    const handle: HostWindowHandle = {
      label,
      show: () => {
        state.visible = true;
        return Promise.resolve();
      },
      hide: () => {
        state.visible = false;
        return Promise.resolve();
      },
      focus: () => {
        this.emit("tauri://focus", true, { windowLabel: label });
        return Promise.resolve();
      },
      setFocus: () => {
        this.emit("tauri://focus", true, { windowLabel: label });
        return Promise.resolve();
      },
      close: () => {
        state.visible = false;
        return Promise.resolve();
      },
      isVisible: () => Promise.resolve(state.visible),
      setFocusable: (focusable: boolean) => {
        state.focusable = focusable;
        return Promise.resolve();
      },
      setResizable: (_resizable: boolean) => Promise.resolve(),
      setPosition: (position: Point2D | Rect2D) => {
        if (isRect2D(position)) {
          state.position = { x: Math.round(position.left), y: Math.round(position.top) };
          state.size = {
            width: Math.max(0, Math.round(position.right - position.left)),
            height: Math.max(0, Math.round(position.bottom - position.top)),
          };
          this.emit("tauri://move", state.position, { windowLabel: label });
          this.emit("tauri://resize", state.size, { windowLabel: label });
        } else {
          state.position = { x: Math.round(position.x), y: Math.round(position.y) };
          this.emit("tauri://move", state.position, { windowLabel: label });
        }
        return Promise.resolve();
      },
      setSize: (size: Size2D) => {
        state.size = {
          width: Math.max(0, Math.round(size.width)),
          height: Math.max(0, Math.round(size.height)),
        };
        this.emit("tauri://resize", state.size, { windowLabel: label });
        return Promise.resolve();
      },
      innerPosition: () => Promise.resolve({ ...state.position }),
      innerSize: () => Promise.resolve({ ...state.size }),
      outerPosition: () => Promise.resolve({ ...state.position }),
      outerSize: () => Promise.resolve({ ...state.size }),
      scaleFactor: () => Promise.resolve(state.scaleFactor),
      setAlwaysOnTop: (alwaysOnTop: boolean) => {
        state.alwaysOnTop = alwaysOnTop;
        return Promise.resolve();
      },
      setIgnoreCursorEvents: (ignore: boolean) => {
        state.ignoreCursorEvents = ignore;
        return Promise.resolve();
      },
      startDragging: () => Promise.resolve(),
      onResized: async (handler) => {
        return await this.subscribe<Size2D>("tauri://resize", handler);
      },
      onMoved: async (handler) => {
        return await this.subscribe<Point2D>("tauri://move", handler);
      },
      onScaleChanged: async (handler) => {
        return await this.subscribe<{ scaleFactor: number; size: Size2D }>(
          "tauri://scale-change",
          handler,
        );
      },
      onFocusChanged: async (handler) => {
        return await this.subscribe<boolean>("tauri://focus", handler);
      },
    };

    this.windowHandles.set(label, handle);
    return handle;
  }

  close(): Promise<void> {
    this.subscribers.clear();
    this.windowHandles.clear();
    this.activeStreams.clear();
    this.activeLeases.clear();
    return Promise.resolve();
  }

  private handleBuiltinCommand(
    command: string,
    args?: Record<string, unknown>,
  ): unknown {
    switch (command) {
      case "desk.nodes":
        return [...this.nodes];
      case "desk.outputs":
      case "get_connected_monitors": {
        const nodeId = typeof args?.nodeId === "string" ? args.nodeId : undefined;
        return nodeId
          ? this.monitors.filter((m) => !m.nodeId || m.nodeId === nodeId)
          : [...this.monitors];
      }
      case "desk.windows": {
        const nodeId = typeof args?.nodeId === "string" ? args.nodeId : undefined;
        return nodeId
          ? this.surfaces.filter((s) => s.nodeId === nodeId)
          : [...this.surfaces];
      }
      case "desk.surface.focus": {
        const surfaceId = String(args?.surfaceId ?? "");
        const target = this.surfaces.find((s) => s.surfaceId === surfaceId);
        if (!target) return false;
        for (const s of this.surfaces) {
          s.focused = s.surfaceId === surfaceId;
        }
        return true;
      }
      case "desk.app.launch": {
        const targetNode =
          typeof args?.targetNode === "string"
            ? args.targetNode
            : this.localNodeId;
        const appId = typeof args?.appId === "string"
          ? args.appId
          : String(args?.executable ?? "app");
        const surfaceId = nextId("surf");
        const created: SurfaceDescriptor = {
          surfaceId,
          nodeId: targetNode,
          appId,
          title: appId,
          rect: { left: 120, top: 120, right: 1080, bottom: 720 },
          focused: true,
          visible: true,
          kind: "native",
        };
        this.surfaces.push(created);
        return {
          launched: true,
          nodeId: targetNode,
          surfaceId,
          stamp: this.nextStamp(),
        };
      }
      case "surface.stream.open": {
        const cfg = args as unknown as StreamSeatConfig;
        const streamId = nextId("stream");
        const handle: StreamSeatHandle = {
          streamId,
          surfaceId: cfg.surfaceId,
          nodeId: cfg.nodeId,
          pixelFormat: cfg.pixelFormat,
          encoding: cfg.encoding,
          leaseMode: cfg.leaseMode,
          active: true,
        };
        this.activeStreams.set(streamId, handle);
        return handle;
      }
      case "surface.stream.close": {
        const streamId = String(args?.streamId ?? "");
        const existing = this.activeStreams.get(streamId);
        if (existing) {
          existing.active = false;
          this.activeStreams.delete(streamId);
        }
        this.activeLeases.delete(streamId);
        return true;
      }
      case "surface.input.lease": {
        const streamId = String(args?.streamId ?? "");
        const holder = String(args?.holder ?? "agent");
        const stream = this.activeStreams.get(streamId);
        const grant: SeatLeaseGrant = {
          streamId,
          surfaceId: stream?.surfaceId ?? String(args?.surfaceId ?? ""),
          holder,
          mode: stream?.leaseMode ?? "exclusive-agent",
          grantedAt: this.nextStamp(),
        };
        this.activeLeases.set(streamId, grant);
        return grant;
      }
      case "surface.input.preempt": {
        const streamId = String(args?.streamId ?? "");
        const stream = this.activeStreams.get(streamId);
        const grant: SeatLeaseGrant = {
          streamId,
          surfaceId: stream?.surfaceId ?? "",
          holder: "operator",
          mode: "operator-preempt",
          grantedAt: this.nextStamp(),
        };
        this.activeLeases.set(streamId, grant);
        return grant;
      }
      case "compute.inventory":
        return [...this.computeInventories];
      case "compute.dispatch": {
        const req = args as unknown as ComputeDispatchRequest;
        const candidateNode =
          this.computeInventories.find((inv) =>
            req.preferredNode ? inv.nodeId === req.preferredNode : true
          ) ?? this.computeInventories[0];
        if (!candidateNode || candidateNode.accelerators.length === 0) {
          throw new Error("No compute inventory available in loopback");
        }
        const accel =
          candidateNode.accelerators.find((a) =>
            req.preferredKind ? a.kind === req.preferredKind : true
          ) ?? candidateNode.accelerators[0]!;
        const decision: ComputeRouteDecision = {
          requestId: nextId("cmp"),
          selectedNode: candidateNode.nodeId,
          acceleratorId: accel.id,
          acceleratorKind: accel.kind,
          reason: "loopback-dispatch",
          estimatedLatencyMs: accel.kind === "npu" ? 12 : 28,
        };
        return decision;
      }
      case "state_get_settings":
      case "state_get_default_settings":
        return { language: "en", byWidget: {}, monitorsV3: {} };
      case "get_system_languages":
        return [{ id: "en", name: "English" }];
      case "get_self_window_handle":
        return 0;
      case "get_media_player_bounds":
        return {
          visible: false,
          source: null,
          bounds: null,
          workArea: this.monitors[0]?.workArea ?? null,
        };
      case "record_boot_stage":
      case "set_current_widget_status":
        return undefined;
      default:
        return null;
    }
  }
}
