/// <reference lib="deno.ns" />
import { assertEquals, assertExists, assertRejects, assertThrows } from "@std/assert";
import {
  MemoryLoopbackTransport,
  NafWebSocketTransport,
  RuntimeBridgeTransport,
  SeelenCommand,
  SeelenEvent,
  terminalBus,
  TerminalBus,
  TerminalCommand,
  TerminalEvent,
  type BusEventPayload,
  type DeskContext,
  type MonitorRef,
  type NodeDescriptor,
  type WebSocketLike,
} from "../src/index.ts";
import {
  aiGateway,
  createI18nCatalog,
  getRootContainer,
  NAI_BUILD,
  relativeTimeFromNow,
} from "../src/kit.ts";

Deno.test("MemoryLoopbackTransport dispatches commands, NAF frames, StreamSeat, and Compute", async () => {
  const loopback = new MemoryLoopbackTransport({
    localNodeId: "win11-desk",
  });
  const bus = new TerminalBus(loopback);

  const seenEvents: BusEventPayload<{ ok: boolean }>[] = [];
  const unsub = await bus.subscribe<{ ok: boolean }>("test::ping", (ev) => {
    seenEvents.push(ev);
  });

  await loopback.sendNaf({
    kind: "event",
    event: "test::ping",
    payload: { ok: true },
    sourceNode: "win11-desk",
  });

  assertEquals(seenEvents.length, 1);
  assertEquals(seenEvents[0]?.payload.ok, true);
  assertExists(seenEvents[0]?.stamp);
  unsub();

  // StreamSeat open -> lease -> preempt -> close
  const stream = await bus.streamSeat.openStream({
    surfaceId: "surf-1",
    nodeId: "win11-desk",
    pixelFormat: "BGRA32",
    encoding: "WEBRTC",
    leaseMode: "exclusive-agent",
  });
  assertEquals(stream.active, true);
  assertEquals(stream.encoding, "WEBRTC");

  const lease = await bus.streamSeat.acquireInputLease(
    stream.streamId,
    "npilot-agent",
    5000,
  );
  assertEquals(lease.holder, "npilot-agent");

  const preempted = await bus.streamSeat.preemptOperator(stream.streamId);
  assertEquals(preempted.holder, "operator");
  assertEquals(preempted.mode, "operator-preempt");

  const closed = await bus.streamSeat.closeStream(stream.streamId);
  assertEquals(closed, true);

  // Compute inventory & dispatch
  const inv = await bus.compute.getInventory();
  assertEquals(inv.length, 1);
  assertEquals(inv[0]?.accelerators[0]?.kind, "npu");

  const route = await bus.compute.dispatch({
    model: "aion-local",
    task: "chat",
    preferredKind: "npu",
    payload: { prompt: "ping" },
  });
  assertEquals(route.selectedNode, "win11-desk");
  assertEquals(route.acceleratorKind, "npu");

  await bus.close();
});

Deno.test("FDC3 3.0 broadcast preserves ContextMetadata, traceId, channel isolation, and clearContext", async () => {
  const loopback = new MemoryLoopbackTransport();
  const bus = new TerminalBus({
    transport: loopback,
    fdc: {
      source: { appId: "nai.command-deck", instanceId: "deck-1" },
      now: () => new Date("2026-12-10T16:00:00.000Z"),
    },
  });

  const received: Array<{ ctx: DeskContext; traceId?: string; sourceApp?: string }> = [];
  const sub = await bus.fdc.addContextListener("fdc3.instrument", (ctx, meta) => {
    received.push({
      ctx,
      traceId: meta?.traceId,
      sourceApp: meta?.source.appId,
    });
  });

  const meta = await bus.fdc.broadcast(
    {
      type: "fdc3.instrument",
      name: "NVIDIA Corp",
      id: { ticker: "NVDA" },
    },
    {
      traceId: "trace-explicit-42",
      signature: { protected: "eyJhbGciOiJFUzI1NiJ9", signature: "sig_abc123" },
      antiReplay: { iat: 1796918400, exp: 1796918460, jti: "nonce-1" },
      custom: { desk: "solaris" },
    },
  );

  assertEquals(meta.source.appId, "nai.command-deck");
  assertEquals(meta.source.instanceId, "deck-1");
  assertEquals(meta.timestamp, "2026-12-10T16:00:00.000Z");
  assertEquals(meta.traceId, "trace-explicit-42");
  assertEquals(meta.custom, { desk: "solaris" });

  assertEquals(received.length, 1);
  assertEquals(received[0]?.traceId, "trace-explicit-42");
  assertEquals(received[0]?.sourceApp, "nai.command-deck");

  const current = await bus.fdc.getCurrentContextWithMetadata("fdc3.instrument");
  assertExists(current);
  assertEquals(current.context.id?.ticker, "NVDA");
  assertEquals(current.metadata.traceId, "trace-explicit-42");
  assertEquals(current.metadata.signature?.signature, "sig_abc123");

  // Unpaired signature without antiReplay must fail closed
  await assertRejects(
    () =>
      bus.fdc.broadcast(
        { type: "fdc3.instrument", id: { ticker: "AAPL" } },
        { signature: { protected: "eyJ0", signature: "abc" } },
      ),
    Error,
    "signature and metadata.antiReplay must be provided together",
  );

  // Channel isolation + clearContext
  await bus.fdc.joinUserChannel("fdc3.channel.red");
  assertEquals(
    await bus.fdc.getCurrentContextWithMetadata("fdc3.instrument"),
    null,
  );
  await bus.fdc.joinUserChannel("nai.lattice");
  let clearedCount = 0;
  const clearedHandle = bus.fdc.onContextCleared(() => {
    clearedCount += 1;
  });
  await bus.fdc.clearContext("fdc3.instrument");
  assertEquals(clearedCount, 1);
  assertEquals(
    await bus.fdc.getCurrentContextWithMetadata("fdc3.instrument"),
    null,
  );

  await clearedHandle.unsubscribe();
  await sub.unsubscribe();
  await bus.close();
});

Deno.test("FDC3 3.0 raiseIntent routes to handler and preserves traceId in result metadata", async () => {
  const bus = new TerminalBus(new MemoryLoopbackTransport());

  const handle = await bus.fdc.addIntentListener(
    "ViewInstrument",
    (context, metadata) => {
      return {
        type: "nai.signal.dossier",
        name: `Dossier:${context.id?.ticker ?? "unknown"}`,
        id: { ticker: context.id?.ticker ?? "unknown", requestTrace: metadata?.traceId ?? "" },
      };
    },
  );

  const resolution = await bus.fdc.raiseIntent(
    "ViewInstrument",
    { type: "fdc3.instrument", id: { ticker: "MSFT" } },
    {
      target: { appId: "nai.signal.dossier", instanceId: "inst-9" },
      metadata: { traceId: "workflow-trace-99" },
    },
  );

  assertEquals(resolution.source.appId, "nai.signal.dossier");
  assertEquals(resolution.intent, "ViewInstrument");

  const result = await resolution.getResult();
  const resultMeta = await resolution.getResultMetadata();
  assertExists(result);
  assertExists(resultMeta);
  assertEquals(result.type, "nai.signal.dossier");
  assertEquals(result.id?.requestTrace, "workflow-trace-99");
  assertEquals(resultMeta.traceId, "workflow-trace-99");
  assertEquals(resultMeta.source.appId, "nai.signal.dossier");

  await handle.unsubscribe();
  await bus.close();
});

Deno.test("workstation.listNodes multi-node routing and monitorAt coordinate resolution", async () => {
  const nodes: NodeDescriptor[] = [
    {
      nodeId: "win11-host",
      hostname: "COREI9",
      osFamily: "windows",
      capabilities: ["desk", "fdc3", "compute"],
      health: "healthy",
      isLocal: true,
    },
    {
      nodeId: "xfce-lab",
      hostname: "linux-xfce",
      osFamily: "linux",
      capabilities: ["desk", "streamseat"],
      health: "healthy",
    },
    {
      nodeId: "retro-xp",
      hostname: "pentium4-xp",
      osFamily: "windows",
      capabilities: ["streamseat", "exec"],
      health: "degraded",
    },
  ];

  const monitors: MonitorRef[] = [
    {
      id: "mon-left",
      nodeId: "win11-host",
      name: "Left 1440p",
      rect: { left: -2560, top: 0, right: 0, bottom: 1440 },
      scaleFactor: 1,
      isPrimary: false,
    },
    {
      id: "mon-main",
      nodeId: "win11-host",
      name: "Primary 4K OLED",
      rect: { left: 0, top: 0, right: 3840, bottom: 2160 },
      scaleFactor: 1.5,
      isPrimary: true,
    },
    {
      id: "mon-xfce",
      nodeId: "xfce-lab",
      name: "XFCE HDMI-1",
      rect: { left: 0, top: 0, right: 1920, bottom: 1080 },
      scaleFactor: 1,
      isPrimary: true,
    },
  ];

  const loopback = new MemoryLoopbackTransport({
    localNodeId: "win11-host",
    nodes,
    monitors,
    surfaces: [
      {
        surfaceId: "surf-win",
        nodeId: "win11-host",
        appId: "terminal",
        title: "PowerShell",
        rect: { left: 100, top: 100, right: 900, bottom: 700 },
        focused: true,
        visible: true,
        kind: "native",
      },
      {
        surfaceId: "surf-xfce",
        nodeId: "xfce-lab",
        appId: "xfce4-terminal",
        title: "XFCE Shell",
        rect: { left: 0, top: 0, right: 800, bottom: 600 },
        focused: false,
        visible: true,
        kind: "stream",
      },
    ],
  });

  const bus = new TerminalBus(loopback);

  const discoveredNodes = await bus.workstation.listNodes();
  assertEquals(discoveredNodes.map((n) => n.nodeId), [
    "win11-host",
    "xfce-lab",
    "retro-xp",
  ]);

  const xfceSurfaces = await bus.workstation.listSurfaces("xfce-lab");
  assertEquals(xfceSurfaces.length, 1);
  assertEquals(xfceSurfaces[0]?.surfaceId, "surf-xfce");

  const launched = await bus.workstation.launchApp({
    appId: "gimp",
    targetNode: "xfce-lab",
  });
  assertEquals(launched.launched, true);
  assertEquals(launched.nodeId, "xfce-lab");

  const focusOk = await bus.workstation.focusSurface("surf-xfce", "xfce-lab");
  assertEquals(focusOk, true);

  // Populate monitor cache for win11-host and verify monitorAt
  await bus.workstation.listMonitors("win11-host");
  assertEquals(bus.monitorAt(-1000, 500)?.id, "mon-left");
  assertEquals(bus.monitorAt(1920, 1080)?.id, "mon-main");
  // Point outside all monitors falls back to primary
  assertEquals(bus.monitorAt(99999, 99999)?.id, "mon-main");

  await bus.close();
});

Deno.test("RuntimeBridgeTransport dynamically dispatches to __TAURI_INTERNALS__ and __NAI_BUS__ without static imports", async () => {
  const scope = globalThis as unknown as Record<string, unknown>;
  const prevTauri = scope["__TAURI_INTERNALS__"];
  const prevTauriEvt = scope["__TAURI_EVENT_PLUGIN_INTERNALS__"];
  const prevNaiBus = scope["__NAI_BUS__"];

  const tauriCalls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
  const callbacks = new Map<number, (payload: unknown) => void>();
  let nextCbId = 1;

  try {
    delete scope["__NAI_BUS__"];
    scope["__TAURI_INTERNALS__"] = {
      metadata: { currentWindow: { label: "apps-menu" } },
      transformCallback: (cb: (payload: unknown) => void) => {
        const id = nextCbId++;
        callbacks.set(id, cb);
        return id;
      },
      invoke: (cmd: string, args?: Record<string, unknown>) => {
        tauriCalls.push({ cmd, args });
        if (cmd === "plugin:event|listen") {
          return Promise.resolve(77);
        }
        if (cmd === "plugin:window|is_visible") {
          return Promise.resolve(true);
        }
        if (cmd === "get_self_window_handle") {
          return Promise.resolve(4242);
        }
        return Promise.resolve({ ok: true, cmd });
      },
    };
    scope["__TAURI_EVENT_PLUGIN_INTERNALS__"] = {
      unregisterListener: () => {},
    };

    const transport = new RuntimeBridgeTransport();
    assertEquals(transport.detectActiveBridge(), "tauri");

    const bus = new TerminalBus(transport);
    const widget = bus.widget.getCurrent();
    assertEquals(widget.id, "apps-menu");

    let eventCount = 0;
    const unsub = await bus.subscribe<{ value: number }>("custom::tick", (ev) => {
      if (ev.payload.value === 123) eventCount += 1;
    });

    // Simulate Tauri backend firing callback id 1
    callbacks.get(1)?.({ event: "custom::tick", payload: { value: 123 } });
    assertEquals(eventCount, 1);

    await widget.window.setFocusable(true);
    await widget.window.setPosition({ x: 50, y: 80 });
    assertEquals(await widget.window.isVisible(), true);

    assertEquals(
      tauriCalls.some((c) => c.cmd === "plugin:window|set_focusable"),
      true,
    );
    assertEquals(
      tauriCalls.some(
        (c) =>
          c.cmd === "plugin:window|set_position" &&
          (c.args?.value as { Physical?: { x: number; y: number } })?.Physical?.x === 50,
      ),
      true,
    );

    unsub();
    assertEquals(
      tauriCalls.some((c) => c.cmd === "plugin:event|unlisten"),
      true,
    );

    // Verify __NAI_BUS__ takes precedence when injected
    scope["__NAI_BUS__"] = {
      windowLabel: "nai-command-deck",
      invoke: (cmd: string) => Promise.resolve({ bridged: true, cmd }),
    };
    assertEquals(transport.detectActiveBridge(), "nai-bus");
    const res = await bus.invoke<{ bridged: boolean; cmd: string }>("desk.nodes");
    assertEquals(res.bridged, true);

    await bus.close();
  } finally {
    if (prevTauri === undefined) delete scope["__TAURI_INTERNALS__"];
    else scope["__TAURI_INTERNALS__"] = prevTauri;
    if (prevTauriEvt === undefined) delete scope["__TAURI_EVENT_PLUGIN_INTERNALS__"];
    else scope["__TAURI_EVENT_PLUGIN_INTERNALS__"] = prevTauriEvt;
    if (prevNaiBus === undefined) delete scope["__NAI_BUS__"];
    else scope["__NAI_BUS__"] = prevNaiBus;
  }
});

Deno.test("NafWebSocketTransport frames JSON NAF/1 requests, responses, and events", async () => {
  const sentFrames: string[] = [];
  let activeSocket: MockWebSocket | null = null;

  class MockWebSocket implements WebSocketLike {
    readyState = 0;
    onopen: ((ev: unknown) => void) | null = null;
    onmessage: ((ev: { data: unknown }) => void) | null = null;
    onerror: ((ev: unknown) => void) | null = null;
    onclose: ((ev: unknown) => void) | null = null;

    constructor(public readonly url: string) {
      activeSocket = this;
    }

    send(data: string): void {
      sentFrames.push(data);
    }

    close(): void {
      this.readyState = 3;
      this.onclose?.({});
    }
  }

  const wsTransport = new NafWebSocketTransport({
    url: "ws://127.0.0.1:9471/naf",
    nodeId: "xfce-cef-ui",
    WebSocketImpl: MockWebSocket,
  });

  // Open socket and flush queued messages
  assertExists(activeSocket);
  const sock = activeSocket as MockWebSocket;
  sock.readyState = 1;
  sock.onopen?.({});

  const bus = new TerminalBus(wsTransport);
  const pendingNodes = bus.workstation.listNodes();

  assertEquals(sentFrames.length, 1);
  const outbound = JSON.parse(sentFrames[0]!) as {
    kind: string;
    requestId: string;
    method: string;
    sourceNode: string;
  };
  assertEquals(outbound.kind, "request");
  assertEquals(outbound.method, "desk.nodes");
  assertEquals(outbound.sourceNode, "xfce-cef-ui");

  sock.onmessage?.({
    data: JSON.stringify({
      kind: "response",
      requestId: outbound.requestId,
      status: 0,
      payload: [
        {
          nodeId: "xfce-cef-ui",
          hostname: "xfce-box",
          osFamily: "linux",
          capabilities: ["desk"],
          health: "healthy",
        },
      ],
    }),
  });

  const nodes = await pendingNodes;
  assertEquals(nodes.length, 1);
  assertEquals(nodes[0]?.osFamily, "linux");

  await bus.close();
});

Deno.test("TerminalBus Settings.get_app_language() and Widget lifecycle work cleanly", async () => {
  const loopback = new MemoryLoopbackTransport();
  loopback.registerCommand("state_get_settings", () => ({
    language: "cs",
    byWidget: {},
  }));

  const bus = new TerminalBus(loopback);
  assertEquals(await bus.settings.get_app_language(), "cs");

  const widget = bus.widget.getCurrent();
  await widget.init();
  await widget.ready({ show: false });
  assertEquals(widget.isReady, true);

  let triggeredWith: number | undefined;
  const unsub = widget.onTrigger((args) => {
    triggeredWith = args.desiredPosition?.x;
  });
  loopback.emit("widget::triggered", { desiredPosition: { x: 320, y: 240 } });
  assertEquals(triggeredWith, 320);

  unsub();
  await bus.close();
});

Deno.test("WidgetHostBridge exposes webview, size, onResized, setResizable, innerPosition, and TerminalCommand aliases", async () => {
  assertEquals(TerminalCommand.DeskListNodes, "desk.nodes");
  assertEquals(SeelenCommand.GetFocusedApp, "get_focused_app");
  assertEquals(TerminalEvent.GlobalFocusChanged, SeelenEvent.GlobalFocusChanged);

  const loopback = new MemoryLoopbackTransport();
  const bus = new TerminalBus(loopback);
  const widget = bus.widget.getCurrent();

  await widget.init();
  await widget.window.setResizable(true);
  const innerPos = await widget.window.innerPosition();
  const webviewPos = await widget.webview.position();
  assertEquals(innerPos, { x: 100, y: 100 });
  assertEquals(webviewPos, { x: 100, y: 100 });

  let resizedTo: { width: number; height: number } | null = null;
  const unsubResize = widget.onResized((size) => {
    resizedTo = size;
  });
  await widget.window.setSize({ width: 640, height: 480 });
  assertEquals(resizedTo, { width: 640, height: 480 });
  assertEquals(widget.size, { width: 640, height: 480 });

  let ctxCallbackKey = "";
  const unsubWebview = await widget.webview.listen<{ key: string }>(
    "ctx::action",
    (ev) => {
      ctxCallbackKey = ev.payload.key;
    },
  );
  loopback.emit("ctx::action", { key: "pin" });
  assertEquals(ctxCallbackKey, "pin");

  unsubWebview();
  unsubResize();
  await bus.close();
});

Deno.test("createI18nCatalog supports Svelte readable store contract, dotted keys, fallbacks, and interpolation", async () => {
  const { locale, t } = createI18nCatalog(
    {
      en: {
        title: "Command Deck",
        nav: {
          greeting: "Hello {name}",
          legacy: "Updated {{count}} nodes",
        },
        only_en: "English fallback",
      },
      cs: {
        title: "Velitelský pult",
        nav: {
          greeting: "Ahoj {name}",
        },
      },
    },
    "en",
  );

  let latestT!: (key: string, params?: Record<string, string | number>) => string;
  const emissions: string[] = [];
  const unsubT = t.subscribe((fn) => {
    latestT = fn;
    emissions.push(fn("title"));
  });

  assertEquals(locale.value, "en");
  assertEquals(latestT("title"), "Command Deck");
  assertEquals(latestT("nav.greeting", { name: "Luke" }), "Hello Luke");
  assertEquals(latestT("nav.legacy", { count: 3 }), "Updated 3 nodes");
  assertEquals(latestT("missing.key"), "missing.key");

  await locale.set("cs");
  assertEquals(locale.value, "cs");
  assertEquals(latestT("title"), "Velitelský pult");
  assertEquals(latestT("nav.greeting", { name: "Luke" }), "Ahoj Luke");
  assertEquals(latestT("only_en"), "English fallback");
  assertEquals(emissions, ["Command Deck", "Velitelský pult"]);

  unsubT();
});

Deno.test("NAI_BUILD defaults all experimental flags to false and relativeTimeFromNow formats dates", () => {
  assertEquals(NAI_BUILD, { castExperimental: false, v271: false, infra: false });
  assertEquals(Object.isFrozen(NAI_BUILD), true);
  const twoHoursAgo = new Date(Date.now() - 2 * 3600 * 1000);
  const formatted = relativeTimeFromNow(twoHoursAgo, "en");
  assertEquals(formatted.includes("2"), true);
});

Deno.test("getRootContainer returns #root element when present and throws when missing", () => {
  const scope = globalThis as unknown as { document?: unknown };
  const prevDoc = scope.document;
  try {
    const fakeRoot = { id: "root", tagName: "DIV" };
    scope.document = {
      getElementById: (id: string) => (id === "root" ? fakeRoot : null),
    };
    assertEquals(getRootContainer() as unknown, fakeRoot);
    assertThrows(() => getRootContainer("missing"), Error, 'Root element "#missing" not found');

    scope.document = {
      getElementById: () => null,
    };
    assertThrows(() => getRootContainer(), Error, "Root element not found");
  } finally {
    if (prevDoc === undefined) delete scope.document;
    else scope.document = prevDoc;
  }
});

Deno.test("aiGateway dispatches nai_ai_request through TerminalBus transport", async () => {
  const prevTransport = terminalBus.getTransport();
  const loopback = new MemoryLoopbackTransport();
  loopback.registerCommand("nai_ai_request", (args) => ({
    echoOperation: args?.operation,
    echoPayload: args?.payload,
  }));
  terminalBus.setTransport(loopback);
  try {
    const res = await aiGateway.request<{ echoOperation: string; echoPayload: { model: string } }>(
      "models",
      { model: "aion-local" },
    );
    assertEquals(res.echoOperation, "models");
    assertEquals(res.echoPayload.model, "aion-local");
  } finally {
    terminalBus.setTransport(prevTransport);
    await loopback.close();
  }
});
