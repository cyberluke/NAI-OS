import { FdcClient, type FdcClientOptions } from "./fdc.ts";
import { startTerminalTheming } from "./theming.ts";
import {
  RuntimeBridgeTransport,
  type TerminalTransport,
} from "./transport.ts";
import type {
  AppLaunchReceipt,
  AppLaunchRequest,
  BusCommandName,
  BusCommandResultMap,
  BusEventPayload,
  BusEventPayloadMap,
  BusUnsubscribe,
  ComputeDispatchRequest,
  ComputeInventory,
  ComputeRouteDecision,
  HostWebviewHandle,
  HostWindowHandle,
  MonitorRef,
  NodeDescriptor,
  NodeId,
  Point2D,
  Rect2D,
  SeatLeaseGrant,
  SettingsRecord,
  Size2D,
  StreamSeatConfig,
  StreamSeatHandle,
  SurfaceDescriptor,
  WidgetDecodedInfo,
  WidgetHostBridge,
  WidgetInitOptions,
  WidgetReadyOptions,
  WidgetTriggerArgs,
} from "./types.ts";

export interface TerminalBusOptions {
  transport?: TerminalTransport;
  fdc?: FdcClientOptions;
}

export interface WorkstationFacade {
  listNodes(): Promise<NodeDescriptor[]>;
  listMonitors(nodeId?: NodeId): Promise<MonitorRef[]>;
  listSurfaces(nodeId?: NodeId): Promise<SurfaceDescriptor[]>;
  focusSurface(surfaceId: string, nodeId?: NodeId): Promise<boolean>;
  launchApp(request: AppLaunchRequest): Promise<AppLaunchReceipt>;
}

export interface StreamSeatFacade {
  openStream(config: StreamSeatConfig): Promise<StreamSeatHandle>;
  closeStream(streamId: string): Promise<boolean>;
  acquireInputLease(
    streamId: string,
    holder: string,
    ttlMs?: number,
  ): Promise<SeatLeaseGrant>;
  preemptOperator(streamId: string): Promise<SeatLeaseGrant>;
}

export interface ComputeFacade {
  getInventory(nodeId?: NodeId): Promise<ComputeInventory[]>;
  dispatch(request: ComputeDispatchRequest): Promise<ComputeRouteDecision>;
}

export interface SettingsFacade {
  getCurrent(): Promise<SettingsRecord>;
  getAsync(): Promise<SettingsRecord>;
  default(): Promise<SettingsRecord>;
  save(settings: SettingsRecord): Promise<void>;
  onChange(cb: (settings: SettingsRecord) => void): Promise<BusUnsubscribe>;
  get_app_language(): Promise<string>;
  getAppLanguage(): Promise<string>;
}

export interface WidgetFacade {
  getCurrent(): WidgetHostBridge;
  readonly self: WidgetHostBridge;
}

function tryDecodeWidgetLabel(rawLabel: string): WidgetDecodedInfo {
  let decoded = rawLabel;
  if (/^[A-Za-z0-9_-]+$/.test(rawLabel) && rawLabel.length >= 4) {
    try {
      const normalized = rawLabel.replace(/-/g, "+").replace(/_/g, "/");
      const pad = normalized.length % 4 === 0
        ? ""
        : "=".repeat(4 - (normalized.length % 4));
      const binary = atob(normalized + pad);
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) {
        bytes[i] = binary.charCodeAt(i);
      }
      const text = new TextDecoder().decode(bytes);
      if (text.includes("@") || text.includes("/") || text.includes("?")) {
        decoded = text;
      }
    } catch {
      // Keep plain label if not base64url-encoded
    }
  }

  const qIdx = decoded.indexOf("?");
  const query = qIdx >= 0 ? decoded.slice(qIdx + 1) : "";
  const paramsObj: Record<string, string> = {};
  if (query.length > 0) {
    const search = new URLSearchParams(query);
    search.forEach((value, key) => {
      paramsObj[key] = value;
    });
  }

  return {
    label: decoded,
    monitorId: paramsObj["monitorId"] ?? null,
    instanceId: paramsObj["instanceId"] ?? null,
    params: Object.freeze(paramsObj),
  };
}

interface WidgetRuntimeScope {
  __SLU_WIDGET?: {
    id?: string;
    settings?: Array<Record<string, unknown>>;
  };
  document?: {
    documentElement?: {
      dataset?: Record<string, string>;
      toggleAttribute?: (name: string, force?: boolean) => boolean;
    };
  };
  navigator?: {
    language?: string;
  };
}

/**
 * GoF Facade over `TerminalTransport` exposing NAF/1 workstation orchestration,
 * FDC3 3.0 context/intent interop, StreamSeat, Compute mesh, Settings, and
 * Widget lifecycle bridges.
 */
export class TerminalBus {
  private transport: TerminalTransport;
  public readonly fdc: FdcClient;
  private cachedMonitors: MonitorRef[] = [];
  private monitorsSubscribed = false;
  private cachedSettings: SettingsRecord | null = null;
  private currentWidgetBridge: WidgetHostBridge | null = null;

  public readonly workstation: WorkstationFacade;
  public readonly streamSeat: StreamSeatFacade;
  public readonly compute: ComputeFacade;
  public readonly settings: SettingsFacade;
  public readonly widget: WidgetFacade;

  constructor(
    transportOrOptions?: TerminalTransport | TerminalBusOptions,
  ) {
    let transport: TerminalTransport | undefined;
    let fdcOptions: FdcClientOptions | undefined;

    if (
      transportOrOptions &&
      "invoke" in transportOrOptions &&
      "subscribe" in transportOrOptions
    ) {
      transport = transportOrOptions;
    } else if (transportOrOptions) {
      transport = transportOrOptions.transport;
      fdcOptions = transportOrOptions.fdc;
    }

    this.transport = transport ?? new RuntimeBridgeTransport();
    this.fdc = new FdcClient(this.transport, fdcOptions);

    this.workstation = {
      listNodes: async (): Promise<NodeDescriptor[]> => {
        const res = await this.transport.invoke<NodeDescriptor[]>("desk.nodes");
        return Array.isArray(res) ? res : [];
      },

      listMonitors: async (nodeId?: NodeId): Promise<MonitorRef[]> => {
        let monitors: MonitorRef[] = [];
        try {
          const res = await this.transport.invoke<MonitorRef[]>(
            "desk.outputs",
            nodeId !== undefined ? { nodeId } : undefined,
          );
          if (Array.isArray(res)) {
            monitors = res;
          }
        } catch {
          const legacy = await this.transport.invoke<MonitorRef[]>(
            "get_connected_monitors",
          );
          if (Array.isArray(legacy)) {
            monitors = nodeId
              ? legacy.filter((m) => !m.nodeId || m.nodeId === nodeId)
              : legacy;
          }
        }
        if (nodeId === undefined) {
          this.cachedMonitors = monitors;
        } else if (this.cachedMonitors.length === 0) {
          this.cachedMonitors = monitors;
        }
        return monitors;
      },

      listSurfaces: async (nodeId?: NodeId): Promise<SurfaceDescriptor[]> => {
        try {
          const res = await this.transport.invoke<SurfaceDescriptor[]>(
            "desk.windows",
            nodeId !== undefined ? { nodeId } : undefined,
          );
          if (Array.isArray(res)) return res;
        } catch {
          const legacy = await this.transport
            .invoke<SurfaceDescriptor[]>("get_user_app_windows")
            .catch(() => []);
          if (Array.isArray(legacy)) return legacy;
        }
        return [];
      },

      focusSurface: async (
        surfaceId: string,
        nodeId?: NodeId,
      ): Promise<boolean> => {
        try {
          const ok = await this.transport.invoke<boolean>("desk.surface.focus", {
            surfaceId,
            ...(nodeId !== undefined ? { nodeId } : {}),
          });
          if (typeof ok === "boolean") return ok;
        } catch {
          const numericHwnd = Number(surfaceId);
          if (Number.isFinite(numericHwnd) && numericHwnd > 0) {
            await this.transport.invoke("request_focus", { hwnd: numericHwnd });
            return true;
          }
        }
        return false;
      },

      launchApp: async (
        request: AppLaunchRequest,
      ): Promise<AppLaunchReceipt> => {
        return await this.transport.invoke<AppLaunchReceipt>(
          "desk.app.launch",
          request as unknown as Record<string, unknown>,
        );
      },
    };

    this.streamSeat = {
      openStream: async (
        config: StreamSeatConfig,
      ): Promise<StreamSeatHandle> => {
        return await this.transport.invoke<StreamSeatHandle>(
          "surface.stream.open",
          config as unknown as Record<string, unknown>,
        );
      },

      closeStream: async (streamId: string): Promise<boolean> => {
        return await this.transport.invoke<boolean>("surface.stream.close", {
          streamId,
        });
      },

      acquireInputLease: async (
        streamId: string,
        holder: string,
        ttlMs?: number,
      ): Promise<SeatLeaseGrant> => {
        return await this.transport.invoke<SeatLeaseGrant>(
          "surface.input.lease",
          {
            streamId,
            holder,
            ...(ttlMs !== undefined ? { ttlMs } : {}),
          },
        );
      },

      preemptOperator: async (streamId: string): Promise<SeatLeaseGrant> => {
        return await this.transport.invoke<SeatLeaseGrant>(
          "surface.input.preempt",
          { streamId },
        );
      },
    };

    this.compute = {
      getInventory: async (nodeId?: NodeId): Promise<ComputeInventory[]> => {
        const res = await this.transport.invoke<ComputeInventory[]>(
          "compute.inventory",
          nodeId !== undefined ? { nodeId } : undefined,
        );
        return Array.isArray(res) ? res : [];
      },

      dispatch: async (
        request: ComputeDispatchRequest,
      ): Promise<ComputeRouteDecision> => {
        return await this.transport.invoke<ComputeRouteDecision>(
          "compute.dispatch",
          request as unknown as Record<string, unknown>,
        );
      },
    };

    this.settings = {
      getCurrent: async (): Promise<SettingsRecord> => {
        if (this.cachedSettings) return this.cachedSettings;
        return await this.settings.getAsync();
      },

      getAsync: async (): Promise<SettingsRecord> => {
        const res = await this.transport.invoke<SettingsRecord>(
          "state_get_settings",
        );
        this.cachedSettings = res ?? {};
        return this.cachedSettings;
      },

      default: async (): Promise<SettingsRecord> => {
        return (
          (await this.transport.invoke<SettingsRecord>(
            "state_get_default_settings",
          )) ?? {}
        );
      },

      save: async (settings: SettingsRecord): Promise<void> => {
        await this.transport.invoke("state_write_settings", { settings });
        this.cachedSettings = settings;
      },

      onChange: async (
        cb: (settings: SettingsRecord) => void,
      ): Promise<BusUnsubscribe> => {
        return await this.transport.subscribe<SettingsRecord>(
          "settings-changed",
          ({ payload }) => {
            this.cachedSettings = payload;
            cb(payload);
          },
        );
      },

      get_app_language: async (): Promise<string> => {
        return await this.settings.getAppLanguage();
      },

      getAppLanguage: async (): Promise<string> => {
        try {
          const current = await this.settings.getCurrent();
          if (
            typeof current.language === "string" &&
            current.language.trim().length > 0
          ) {
            return current.language;
          }
        } catch {
          // Fall through to system/browser locale
        }

        try {
          const langs = await this.transport.invoke<
            Array<{ id?: string; value?: string }>
          >("get_system_languages");
          const first = Array.isArray(langs) ? langs[0] : undefined;
          const code = first?.id ?? first?.value;
          if (typeof code === "string" && code.length > 0) {
            return code;
          }
        } catch {
          // Fall through to navigator.language
        }

        const navLang = (globalThis as unknown as WidgetRuntimeScope).navigator
          ?.language;
        return typeof navLang === "string" && navLang.length > 0
          ? navLang
          : "en";
      },
    };

    this.widget = {
      getCurrent: (): WidgetHostBridge => {
        if (!this.currentWidgetBridge) {
          this.currentWidgetBridge = this.createWidgetBridge();
        }
        return this.currentWidgetBridge;
      },
      get self(): WidgetHostBridge {
        return this.getCurrent();
      },
    };
  }

  getTransport(): TerminalTransport {
    return this.transport;
  }

  setTransport(transport: TerminalTransport): void {
    this.transport = transport;
    this.currentWidgetBridge = null;
  }

  invoke<K extends keyof BusCommandResultMap>(
    command: K,
    args?: Record<string, unknown>,
  ): Promise<BusCommandResultMap[K]>;
  invoke<T = unknown>(
    command: BusCommandName,
    args?: Record<string, unknown>,
  ): Promise<T>;
  invoke<T = unknown>(
    command: BusCommandName,
    args?: Record<string, unknown>,
  ): Promise<T> {
    return this.transport.invoke<T>(command, args);
  }

  subscribe<K extends keyof BusEventPayloadMap>(
    event: K,
    handler: (event: BusEventPayload<BusEventPayloadMap[K]>) => void,
  ): Promise<BusUnsubscribe>;
  subscribe<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe>;
  subscribe<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe> {
    return this.transport.subscribe<T>(event, handler);
  }

  getWindowHandle(label?: string): HostWindowHandle {
    return this.transport.getWindowHandle(label);
  }

  /**
   * Populate and keep the local monitor cache synced for synchronous
   * `monitorAt(x, y)` queries.
   */
  async initMonitors(): Promise<MonitorRef[]> {
    if (!this.monitorsSubscribed) {
      this.monitorsSubscribed = true;
      await this.transport
        .subscribe<MonitorRef[]>("system::monitors-changed", ({ payload }) => {
          if (Array.isArray(payload)) {
            this.cachedMonitors = payload;
          }
        })
        .catch(() => {
          this.monitorsSubscribed = false;
        });
    }
    return await this.workstation.listMonitors();
  }

  /**
   * Synchronously resolve the `MonitorRef` containing physical point `(x, y)`
   * from the cached monitor topology (falling back to the primary monitor).
   */
  monitorAt(x: number, y: number): MonitorRef | undefined {
    const rx = Math.round(x);
    const ry = Math.round(y);
    const hit = this.cachedMonitors.find(
      (m) =>
        m.rect.left <= rx &&
        rx < m.rect.right &&
        m.rect.top <= ry &&
        ry < m.rect.bottom,
    );
    return hit ?? this.cachedMonitors.find((m) => m.isPrimary) ??
      this.cachedMonitors[0];
  }

  /** Refresh monitor topology if empty and return the containing `MonitorRef`. */
  async monitorAtAsync(x: number, y: number): Promise<MonitorRef | undefined> {
    if (this.cachedMonitors.length === 0) {
      await this.initMonitors().catch(() => []);
    }
    return this.monitorAt(x, y);
  }

  async close(): Promise<void> {
    await this.transport.close();
  }

  private createWidgetBridge(): WidgetHostBridge {
    const windowHandle = this.transport.getWindowHandle();
    const webviewHandle: HostWebviewHandle = this.transport.getWebviewHandle
      ? this.transport.getWebviewHandle(windowHandle.label)
      : {
        label: windowHandle.label,
        position: () => windowHandle.innerPosition(),
        size: () => windowHandle.innerSize(),
        setFocus: () => windowHandle.setFocus(),
        setZoom: () => Promise.resolve(),
        listen: <T = unknown>(
          event: string,
          handler: (event: BusEventPayload<T>) => void,
        ) => this.transport.subscribe<T>(event, handler),
        emit: (event: string, payload?: unknown) =>
          this.transport.sendNaf({ kind: "event", event, payload }),
      };

    const scope = globalThis as unknown as WidgetRuntimeScope;
    const decoded = tryDecodeWidgetLabel(windowHandle.label);
    const widgetId = scope.__SLU_WIDGET?.id ?? decoded.label.split("?")[0] ??
      windowHandle.label;

    let windowId = 0;
    let initialized = false;
    let ready = false;
    let currentSize: Size2D = { width: 0, height: 0 };
    let currentPos: Point2D = { x: 0, y: 0 };
    const triggerSubs = new Set<
      (args: WidgetTriggerArgs) => void | Promise<void>
    >();
    const dismissSubs = new Set<(reason: string) => void>();
    const hideSubs = new Set<() => void>();
    const resizeSubs = new Set<(size: Size2D) => void>();
    const moveSubs = new Set<(pos: Point2D) => void>();
    let triggerListenerAttached = false;
    let dismissListenerAttached = false;
    let resizeListenerAttached = false;
    let moveListenerAttached = false;

    const ensureTriggerSubscription = () => {
      if (triggerListenerAttached) return;
      triggerListenerAttached = true;
      void webviewHandle
        .listen<WidgetTriggerArgs>("widget::triggered", ({ payload }) => {
          for (const cb of [...triggerSubs]) {
            void cb(payload);
          }
        })
        .catch(() => {
          triggerListenerAttached = false;
        });
    };

    const ensureDismissSubscription = () => {
      if (dismissListenerAttached) return;
      dismissListenerAttached = true;
      void webviewHandle
        .listen<string>("widget::dismissed", ({ payload }) => {
          for (const cb of [...dismissSubs]) {
            try {
              cb(payload);
            } catch {
              // keep other dismiss handlers running
            }
          }
        })
        .catch(() => {
          dismissListenerAttached = false;
        });
    };

    const ensureResizeSubscription = () => {
      if (resizeListenerAttached) return;
      resizeListenerAttached = true;
      void windowHandle
        .onResized(({ payload }) => {
          currentSize = { width: payload.width, height: payload.height };
          for (const cb of [...resizeSubs]) {
            try {
              cb(currentSize);
            } catch {
              // keep other resize handlers running
            }
          }
        })
        .catch(() => {
          resizeListenerAttached = false;
        });
    };

    const ensureMoveSubscription = () => {
      if (moveListenerAttached) return;
      moveListenerAttached = true;
      void windowHandle
        .onMoved(({ payload }) => {
          currentPos = { x: payload.x, y: payload.y };
          for (const cb of [...moveSubs]) {
            try {
              cb(currentPos);
            } catch {
              // keep other move handlers running
            }
          }
        })
        .catch(() => {
          moveListenerAttached = false;
        });
    };

    const bridge: WidgetHostBridge = {
      id: widgetId,
      get windowId(): number {
        return windowId;
      },
      get size(): Size2D {
        return { ...currentSize };
      },
      get position(): Point2D {
        return { ...currentPos };
      },
      window: windowHandle,
      webview: webviewHandle,
      decoded,
      get isReady(): boolean {
        return ready;
      },

      init: async (options: WidgetInitOptions = {}): Promise<void> => {
        if (initialized) return;
        initialized = true;
        await this.transport
          .invoke("record_boot_stage", { stage: "widget.module.loaded" })
          .catch(() => {});
        await this.transport
          .invoke("record_boot_stage", { stage: "widget.init.start" })
          .catch(() => {});

        void this.transport
          .invoke<number>("get_self_window_handle")
          .then((hwnd) => {
            if (typeof hwnd === "number" && Number.isFinite(hwnd)) {
              windowId = hwnd;
            }
          })
          .catch(() => {});

        ensureResizeSubscription();
        ensureMoveSubscription();
        void windowHandle.outerSize().then((s) => {
          if (s && s.width > 0 && s.height > 0) currentSize = { ...s };
        }).catch(() => {});
        void windowHandle.outerPosition().then((p) => {
          if (p) currentPos = { ...p };
        }).catch(() => {});

        void webviewHandle
          .listen("slu-hide-widget", () => {
            void bridge.hide();
          })
          .catch(() => {});

        const autoEl = options.autoSizeByContent;
        if (
          autoEl &&
          typeof autoEl === "object" &&
          "getBoundingClientRect" in autoEl &&
          typeof (globalThis as { ResizeObserver?: unknown }).ResizeObserver === "function"
        ) {
          const targetEl = autoEl as {
            getBoundingClientRect: () => { width: number; height: number };
          };
          const ResizeObs = (
            globalThis as unknown as {
              ResizeObserver: new (cb: () => void) => { observe: (el: object) => void };
            }
          ).ResizeObserver;
          const syncAutoSize = () => {
            const rect = targetEl.getBoundingClientRect();
            const dpr = (globalThis as { devicePixelRatio?: number }).devicePixelRatio || 1;
            const width = Math.ceil(rect.width * dpr);
            const height = Math.ceil(rect.height * dpr);
            if (width > 0 && height > 0 && (width !== currentSize.width || height !== currentSize.height)) {
              void bridge.setPosition({
                left: currentPos.x,
                top: currentPos.y,
                right: currentPos.x + width,
                bottom: currentPos.y + height,
              }).catch(() => {});
            }
          };
          const observer = new ResizeObs(syncAutoSize);
          observer.observe(targetEl);
        }

        await this.initMonitors().catch(() => []);
        await startTerminalTheming(this.transport, widgetId, {
          useThemes: options.useThemes ?? true,
          disableCssAnimations: options.disableCssAnimations ?? true,
        }).catch(() => {});
        await this.transport
          .invoke("record_boot_stage", { stage: "widget.init.done" })
          .catch(() => {});
      },

      ready: async (options: WidgetReadyOptions = {}): Promise<void> => {
        if (!initialized) {
          throw new Error("Widget was not initialized before ready()");
        }
        if (ready) return;
        ready = true;
        const alreadyVisible = await windowHandle.isVisible().catch(() => false);
        const docEl = scope.document?.documentElement;
        docEl?.toggleAttribute?.("data-widget-hidden", !alreadyVisible);
        if (docEl?.dataset) {
          docEl.dataset.widgetReady = "";
        }
        await this.transport
          .invoke("set_current_widget_status", { status: "Ready" })
          .catch(() => {});
        await this.transport
          .invoke("record_boot_stage", { stage: "widget.ready.done" })
          .catch(() => {});
        if (options.show && !alreadyVisible) {
          await bridge.show();
        }
      },

      show: async (): Promise<void> => {
        await windowHandle.show();
        const docEl = scope.document?.documentElement;
        if (docEl?.dataset) {
          delete docEl.dataset.widgetHidden;
        }
      },

      hide: async (): Promise<void> => {
        const docEl = scope.document?.documentElement;
        if (docEl?.dataset) {
          docEl.dataset.widgetHidden = "";
        }
        await windowHandle.hide();
        for (const cb of [...hideSubs]) {
          try {
            cb();
          } catch {
            // cleanup errors must not break hide
          }
        }
      },

      close: async (): Promise<void> => {
        await windowHandle.close();
      },

      focus: async (): Promise<void> => {
        await windowHandle.setFocus();
        if (windowId > 0) {
          await this.transport
            .invoke("request_focus", { hwnd: windowId })
            .catch(() => {});
        }
      },

      focusEditor: async (): Promise<void> => {
        if (windowId <= 0) {
          const hwnd = await this.transport
            .invoke<number>("get_self_window_handle")
            .catch(() => 0);
          if (typeof hwnd === "number" && Number.isFinite(hwnd) && hwnd > 0) {
            windowId = hwnd;
          }
        }
        if (windowId > 0) {
          await this.transport
            .invoke("request_keyboard_focus", { hwnd: windowId })
            .catch(() => {});
        }
        await windowHandle.setFocus().catch(() => {});
        await webviewHandle.setFocus().catch(() => {});
      },

      setPosition: async (rect: Rect2D): Promise<void> => {
        const rounded = {
          left: Math.round(rect.left),
          top: Math.round(rect.top),
          right: Math.round(rect.right),
          bottom: Math.round(rect.bottom),
        };
        currentPos = { x: rounded.left, y: rounded.top };
        currentSize = {
          width: Math.max(0, rounded.right - rounded.left),
          height: Math.max(0, rounded.bottom - rounded.top),
        };
        try {
          await this.transport.invoke("set_self_position", {
            rect: rounded,
            source: "terminal-bus",
          });
        } catch {
          await windowHandle.setPosition(rounded);
        }
      },

      onTrigger: (
        handler: (args: WidgetTriggerArgs) => void | Promise<void>,
      ): BusUnsubscribe => {
        ensureTriggerSubscription();
        triggerSubs.add(handler);
        return () => {
          triggerSubs.delete(handler);
        };
      },

      onDismiss: (handler: (reason: string) => void): BusUnsubscribe => {
        ensureDismissSubscription();
        dismissSubs.add(handler);
        return () => {
          dismissSubs.delete(handler);
        };
      },

      onHide: (handler: () => void): BusUnsubscribe => {
        hideSubs.add(handler);
        return () => {
          hideSubs.delete(handler);
        };
      },

      onResized: (handler: (size: Size2D) => void): BusUnsubscribe => {
        ensureResizeSubscription();
        resizeSubs.add(handler);
        return () => {
          resizeSubs.delete(handler);
        };
      },

      onMoved: (handler: (position: Point2D) => void): BusUnsubscribe => {
        ensureMoveSubscription();
        moveSubs.add(handler);
        return () => {
          moveSubs.delete(handler);
        };
      },

      getDefaultConfig: (): Record<string, unknown> => {
        const config: Record<string, unknown> = { enabled: true };
        const defs = scope.__SLU_WIDGET?.settings;
        if (Array.isArray(defs)) {
          for (const item of defs) {
            if (
              typeof item["key"] === "string" &&
              "defaultValue" in item
            ) {
              config[item["key"]] = item["defaultValue"];
            }
          }
        }
        return config;
      },
    };

    return bridge;
  }
}

// ---------------------------------------------------------------------------
// Singleton & Top-Level Convenience Exports (Surgical Migration Surface)
// ---------------------------------------------------------------------------

export const terminalBus: TerminalBus = new TerminalBus();

export function invoke<K extends keyof BusCommandResultMap>(
  command: K,
  args?: Record<string, unknown>,
): Promise<BusCommandResultMap[K]>;
export function invoke<T = unknown>(
  command: BusCommandName,
  args?: Record<string, unknown>,
): Promise<T>;
export function invoke<T = unknown>(
  command: BusCommandName,
  args?: Record<string, unknown>,
): Promise<T> {
  return terminalBus.invoke<T>(command, args);
}

export function subscribe<K extends keyof BusEventPayloadMap>(
  event: K,
  handler: (event: BusEventPayload<BusEventPayloadMap[K]>) => void,
): Promise<BusUnsubscribe>;
export function subscribe<T = unknown>(
  event: string,
  handler: (event: BusEventPayload<T>) => void,
): Promise<BusUnsubscribe>;
export function subscribe<T = unknown>(
  event: string,
  handler: (event: BusEventPayload<T>) => void,
): Promise<BusUnsubscribe> {
  return terminalBus.subscribe<T>(event, handler);
}

export const fdc: FdcClient = terminalBus.fdc;
export const workstation: WorkstationFacade = terminalBus.workstation;
export const compute: ComputeFacade = terminalBus.compute;
export const streamSeat: StreamSeatFacade = terminalBus.streamSeat;

export function monitorAt(x: number, y: number): MonitorRef | undefined {
  return terminalBus.monitorAt(x, y);
}

export const Widget: WidgetFacade = {
  getCurrent(): WidgetHostBridge {
    return terminalBus.widget.getCurrent();
  },
  get self(): WidgetHostBridge {
    return terminalBus.widget.getCurrent();
  },
};

export const Settings: SettingsFacade = {
  getCurrent: () => terminalBus.settings.getCurrent(),
  getAsync: () => terminalBus.settings.getAsync(),
  default: () => terminalBus.settings.default(),
  save: (settings) => terminalBus.settings.save(settings),
  onChange: (cb) => terminalBus.settings.onChange(cb),
  get_app_language: () => terminalBus.settings.get_app_language(),
  getAppLanguage: () => terminalBus.settings.getAppLanguage(),
};
