import type { TerminalTransport } from "./transport.ts";
import {
  LOCAL_APP_CHANNEL,
  type AntiReplayClaims,
  type AppIdentifier,
  type AppProvidableContextMetadata,
  type ChannelId,
  type ContextListener,
  type ContextMetadata,
  type ContextWithMetadata,
  type DeskContext,
  type DetachedSignature,
  type IntentListener,
  type IntentResolution,
  type ListenerHandle,
} from "./types.ts";

const CONTEXT_TYPE_RE = /^[A-Za-z][A-Za-z0-9.-]*$/;
const INTENT_NAME_RE = /^[A-Z][A-Za-z0-9]*$/;
const SAFE_APP_ID_RE = /^[A-Za-z0-9][A-Za-z0-9._:@/-]*$/;
const SAFE_TOKEN_RE = /^[A-Za-z0-9._~+/=-]+$/;

const MAX_CONTEXT_BYTES = 64 * 1024;
const MAX_TRACE_ID_LENGTH = 200;
const MAX_CUSTOM_BYTES = 8 * 1024;
const MAX_SIGNATURE_BYTES = 8 * 1024;
const MAX_METADATA_BYTES = 16 * 1024;
const MAX_PENDING_INTENTS_PER_NAME = 16;

export interface FdcClientOptions {
  source?: AppIdentifier;
  defaultChannel?: ChannelId;
  now?: () => Date;
  traceIdFactory?: () => string;
}

export interface RaiseIntentOptions {
  target?: AppIdentifier;
  source?: AppIdentifier;
  metadata?: AppProvidableContextMetadata;
}

interface PendingIntentEntry {
  intent: string;
  context: DeskContext;
  metadata: ContextMetadata;
  resolve: (resolution: IntentResolution) => void;
  reject: (err: unknown) => void;
}

interface ContextListenerEntry {
  channelId: ChannelId;
  contextType: string | null;
  handler: ContextListener;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function byteLength(value: unknown): number {
  try {
    return JSON.stringify(value)?.length ?? Number.POSITIVE_INFINITY;
  } catch {
    return Number.POSITIVE_INFINITY;
  }
}

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}

function isSafeText(value: unknown, maxLength: number): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= maxLength &&
    !hasControlChars(value)
  );
}

function newTraceId(): string {
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.randomUUID === "function") {
    return cryptoApi.randomUUID();
  }
  return `fdc3-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 14)}`;
}

function validateDeskContext(raw: unknown): DeskContext {
  if (!isRecord(raw)) {
    throw new Error("ResolveError.MalformedContext: context must be an object");
  }
  const type = raw["type"];
  if (
    typeof type !== "string" ||
    type.length > 120 ||
    !CONTEXT_TYPE_RE.test(type)
  ) {
    throw new Error(
      "ResolveError.MalformedContext: context.type must be a valid FDC3 context type",
    );
  }
  if (byteLength(raw) > MAX_CONTEXT_BYTES) {
    throw new Error(
      `ResolveError.MalformedContext: context exceeds ${MAX_CONTEXT_BYTES} bytes`,
    );
  }
  return JSON.parse(JSON.stringify(raw)) as DeskContext;
}

function normalizeAppIdentifier(raw: AppIdentifier): AppIdentifier {
  if (
    !raw ||
    typeof raw.appId !== "string" ||
    raw.appId.length === 0 ||
    raw.appId.length > 200 ||
    !SAFE_APP_ID_RE.test(raw.appId)
  ) {
    throw new Error("invalid AppIdentifier.appId");
  }
  const out: AppIdentifier = { appId: raw.appId };
  if (raw.instanceId !== undefined) {
    if (!isSafeText(raw.instanceId, 200) || !SAFE_APP_ID_RE.test(raw.instanceId)) {
      throw new Error("invalid AppIdentifier.instanceId");
    }
    out.instanceId = raw.instanceId;
  }
  if (raw.desktopAgent !== undefined) {
    if (!isSafeText(raw.desktopAgent, 200)) {
      throw new Error("invalid AppIdentifier.desktopAgent");
    }
    out.desktopAgent = raw.desktopAgent;
  }
  return out;
}

function sanitizeMetadata(
  raw?: AppProvidableContextMetadata,
): AppProvidableContextMetadata {
  if (raw === undefined || raw === null) return {};
  if (!isRecord(raw)) {
    throw new Error("metadata must be an object");
  }
  const allowed = new Set(["traceId", "signature", "antiReplay", "custom"]);
  for (const key of Object.keys(raw)) {
    if (!allowed.has(key)) {
      throw new Error(`metadata.${key} is not supported`);
    }
  }

  const out: AppProvidableContextMetadata = {};
  if (raw.traceId !== undefined) {
    if (typeof raw.traceId !== "string") {
      throw new Error("metadata.traceId must be a string");
    }
    const trimmed = raw.traceId.trim();
    if (trimmed.length > 0) {
      if (!isSafeText(trimmed, MAX_TRACE_ID_LENGTH)) {
        throw new Error("metadata.traceId is invalid");
      }
      out.traceId = trimmed;
    }
  }

  const sig = raw.signature as DetachedSignature | undefined;
  const anti = raw.antiReplay as AntiReplayClaims | undefined;
  if ((sig === undefined) !== (anti === undefined)) {
    throw new Error(
      "metadata.signature and metadata.antiReplay must be provided together",
    );
  }
  if (sig !== undefined && anti !== undefined) {
    if (
      !isRecord(sig) ||
      !isSafeText(sig.protected, MAX_SIGNATURE_BYTES) ||
      !SAFE_TOKEN_RE.test(sig.protected) ||
      !isSafeText(sig.signature, MAX_SIGNATURE_BYTES) ||
      !SAFE_TOKEN_RE.test(sig.signature)
    ) {
      throw new Error("metadata.signature is invalid");
    }
    if (
      !isRecord(anti) ||
      !Number.isSafeInteger(anti.iat) ||
      anti.iat < 0 ||
      !Number.isSafeInteger(anti.exp) ||
      anti.exp <= anti.iat ||
      !isSafeText(anti.jti, 200)
    ) {
      throw new Error("metadata.antiReplay is invalid");
    }
    out.signature = { protected: sig.protected, signature: sig.signature };
    out.antiReplay = { iat: anti.iat, exp: anti.exp, jti: anti.jti };
  }

  if (raw.custom !== undefined) {
    if (!isRecord(raw.custom)) {
      throw new Error("metadata.custom must be an object");
    }
    if (byteLength(raw.custom) > MAX_CUSTOM_BYTES) {
      throw new Error(`metadata.custom exceeds ${MAX_CUSTOM_BYTES} bytes`);
    }
    out.custom = JSON.parse(JSON.stringify(raw.custom)) as Record<
      string,
      unknown
    >;
  }

  if (byteLength(out) > MAX_METADATA_BYTES) {
    throw new Error(`metadata exceeds ${MAX_METADATA_BYTES} bytes`);
  }

  return out;
}

function buildContextMetadata(
  source: AppIdentifier,
  provided: AppProvidableContextMetadata | undefined,
  now: () => Date,
  traceIdFactory: () => string,
): ContextMetadata {
  const normalizedSource = normalizeAppIdentifier(source);
  const extra = sanitizeMetadata(provided);
  return {
    source: normalizedSource,
    timestamp: now().toISOString(),
    traceId: extra.traceId ?? traceIdFactory(),
    ...(extra.signature !== undefined ? { signature: extra.signature } : {}),
    ...(extra.antiReplay !== undefined ? { antiReplay: extra.antiReplay } : {}),
    ...(extra.custom !== undefined ? { custom: extra.custom } : {}),
  };
}

function isAppIdentifier(value: unknown): value is AppIdentifier {
  return (
    isRecord(value) &&
    typeof value["appId"] === "string" &&
    !("target" in value) &&
    !("metadata" in value) &&
    !("source" in value)
  );
}

/**
 * FINOS FDC3 3.0-aligned client matching `NAI-Lattice`'s `LatticeInteropHub`
 * semantics (traceId & metadata preservation, typed/wildcard listeners,
 * intent resolution with result metadata, user channels, and clearContext).
 */
export class FdcClient {
  private readonly transport: TerminalTransport;
  private readonly defaultSource: AppIdentifier;
  private readonly now: () => Date;
  private readonly traceIdFactory: () => string;

  private activeChannelId: ChannelId;
  private readonly channelContexts = new Map<
    ChannelId,
    Map<string, ContextWithMetadata>
  >();
  private readonly contextListeners = new Set<ContextListenerEntry>();
  private readonly intentListeners = new Map<string, Set<IntentListener>>();
  private readonly pendingIntents = new Map<string, PendingIntentEntry[]>();
  private readonly clearedListeners = new Set<
    (event: { channelId: ChannelId; contextType: string | null }) => void
  >();

  constructor(transport: TerminalTransport, options: FdcClientOptions = {}) {
    this.transport = transport;
    this.defaultSource = normalizeAppIdentifier(
      options.source ?? { appId: "nai.terminal-bus.client" },
    );
    this.activeChannelId = options.defaultChannel ?? LOCAL_APP_CHANNEL;
    this.now = options.now ?? (() => new Date());
    this.traceIdFactory = options.traceIdFactory ?? newTraceId;
  }

  getCurrentChannelId(): ChannelId {
    return this.activeChannelId;
  }

  setSource(source: AppIdentifier): void {
    const normalized = normalizeAppIdentifier(source);
    this.defaultSource.appId = normalized.appId;
    if (normalized.instanceId !== undefined) {
      this.defaultSource.instanceId = normalized.instanceId;
    } else {
      delete this.defaultSource.instanceId;
    }
    if (normalized.desktopAgent !== undefined) {
      this.defaultSource.desktopAgent = normalized.desktopAgent;
    } else {
      delete this.defaultSource.desktopAgent;
    }
  }

  async joinUserChannel(channelId: ChannelId): Promise<void> {
    if (!isSafeText(channelId, 200)) {
      throw new Error("ChannelError.NoChannelFound: invalid channelId");
    }
    this.activeChannelId = channelId;
    await this.transport
      .sendNaf({
        kind: "request",
        method: "fdc.joinUserChannel",
        args: { channelId, source: this.defaultSource },
      })
      .catch(() => undefined);
  }

  async broadcast(
    context: DeskContext,
    metadata?: AppProvidableContextMetadata,
    channelId: ChannelId = this.activeChannelId,
  ): Promise<ContextMetadata> {
    const validated = validateDeskContext(context);
    const deliveredMeta = buildContextMetadata(
      this.defaultSource,
      metadata,
      this.now,
      this.traceIdFactory,
    );

    let channelMap = this.channelContexts.get(channelId);
    if (!channelMap) {
      channelMap = new Map();
      this.channelContexts.set(channelId, channelMap);
    }
    channelMap.set(validated.type, {
      context: validated,
      metadata: deliveredMeta,
    });

    for (const entry of [...this.contextListeners]) {
      if (
        entry.channelId === channelId &&
        (entry.contextType === null || entry.contextType === validated.type)
      ) {
        try {
          entry.handler(validated, deliveredMeta);
        } catch {
          // One failing listener must not break bus delivery.
        }
      }
    }

    await this.transport
      .sendNaf({
        kind: "event",
        event: "fdc.broadcast",
        payload: {
          channelId,
          context: validated,
          metadata: deliveredMeta,
        },
      })
      .catch(() => undefined);

    return deliveredMeta;
  }

  addContextListener(
    contextType: string | null,
    handler: ContextListener,
    channelId?: ChannelId,
  ): Promise<ListenerHandle>;
  addContextListener(handler: ContextListener): Promise<ListenerHandle>;
  addContextListener(
    contextTypeOrHandler: string | null | ContextListener,
    maybeHandler?: ContextListener,
    channelId: ChannelId = this.activeChannelId,
  ): Promise<ListenerHandle> {
    let contextType: string | null;
    let handler: ContextListener;

    if (typeof contextTypeOrHandler === "function") {
      contextType = null;
      handler = contextTypeOrHandler;
    } else {
      contextType = contextTypeOrHandler;
      if (!maybeHandler) {
        return Promise.reject(
          new Error("addContextListener requires a handler function"),
        );
      }
      handler = maybeHandler;
    }

    if (
      contextType !== null &&
      (contextType.length > 120 || !CONTEXT_TYPE_RE.test(contextType))
    ) {
      return Promise.reject(
        new Error("ResolveError.MalformedContext: invalid contextType filter"),
      );
    }

    const entry: ContextListenerEntry = {
      channelId,
      contextType,
      handler,
    };
    this.contextListeners.add(entry);

    return Promise.resolve({
      unsubscribe: () => {
        this.contextListeners.delete(entry);
      },
    });
  }

  getCurrentContextWithMetadata<T extends DeskContext = DeskContext>(
    contextType?: string,
    channelId: ChannelId = this.activeChannelId,
  ): Promise<ContextWithMetadata<T> | null> {
    const channelMap = this.channelContexts.get(channelId);
    if (!channelMap) return Promise.resolve(null);

    if (contextType !== undefined) {
      const hit = channelMap.get(contextType);
      return Promise.resolve(hit ? (hit as ContextWithMetadata<T>) : null);
    }

    const latest = [...channelMap.values()].at(-1);
    return Promise.resolve(latest ? (latest as ContextWithMetadata<T>) : null);
  }

  async clearContext(
    contextType?: string | null,
    channelId: ChannelId = this.activeChannelId,
  ): Promise<void> {
    const channelMap = this.channelContexts.get(channelId);
    const normalizedType = contextType ?? null;
    if (channelMap) {
      if (normalizedType === null) {
        channelMap.clear();
      } else {
        channelMap.delete(normalizedType);
      }
    }

    const payload = { channelId, contextType: normalizedType };
    for (const listener of [...this.clearedListeners]) {
      try {
        listener(payload);
      } catch {
        // ignore listener error
      }
    }

    await this.transport
      .sendNaf({
        kind: "event",
        event: "fdc.clearContext",
        payload,
      })
      .catch(() => undefined);
  }

  onContextCleared(
    handler: (event: {
      channelId: ChannelId;
      contextType: string | null;
    }) => void,
  ): ListenerHandle {
    this.clearedListeners.add(handler);
    return {
      unsubscribe: () => {
        this.clearedListeners.delete(handler);
      },
    };
  }

  addIntentListener(
    intent: string,
    handler: IntentListener,
  ): Promise<ListenerHandle> {
    if (!INTENT_NAME_RE.test(intent) || intent.length > 80) {
      return Promise.reject(
        new Error(`ResolveError.IntentDeliveryFailed: invalid intent "${intent}"`),
      );
    }

    let set = this.intentListeners.get(intent);
    if (!set) {
      set = new Set();
      this.intentListeners.set(intent, set);
    }
    set.add(handler);

    // Deliver bounded queued intents raised before listener registration
    const pending = this.pendingIntents.get(intent);
    if (pending && pending.length > 0) {
      this.pendingIntents.delete(intent);
      for (const item of pending) {
        void this.executeLocalIntent(
          handler,
          item.intent,
          item.context,
          item.metadata,
        ).then(item.resolve, item.reject);
      }
    }

    return Promise.resolve({
      unsubscribe: () => {
        const current = this.intentListeners.get(intent);
        if (!current) return;
        current.delete(handler);
        if (current.size === 0) {
          this.intentListeners.delete(intent);
        }
      },
    });
  }

  async raiseIntent(
    intent: string,
    context: DeskContext,
    targetOrOptions?: AppIdentifier | RaiseIntentOptions,
  ): Promise<IntentResolution> {
    if (!INTENT_NAME_RE.test(intent) || intent.length > 80) {
      throw new Error(`ResolveError.IntentDeliveryFailed: invalid intent "${intent}"`);
    }
    const validatedContext = validateDeskContext(context);

    let target: AppIdentifier | undefined;
    let source = this.defaultSource;
    let providedMeta: AppProvidableContextMetadata | undefined;

    if (targetOrOptions) {
      if (isAppIdentifier(targetOrOptions)) {
        target = normalizeAppIdentifier(targetOrOptions);
      } else {
        target = targetOrOptions.target
          ? normalizeAppIdentifier(targetOrOptions.target)
          : undefined;
        source = targetOrOptions.source
          ? normalizeAppIdentifier(targetOrOptions.source)
          : this.defaultSource;
        providedMeta = targetOrOptions.metadata;
      }
    }

    const requestMeta = buildContextMetadata(
      source,
      providedMeta,
      this.now,
      this.traceIdFactory,
    );

    // 1. Local registered listener resolution (single-process / microfrontend)
    const localHandlers = this.intentListeners.get(intent);
    if (localHandlers && localHandlers.size > 0) {
      const handler = [...localHandlers][0]!;
      return await this.executeLocalIntent(
        handler,
        intent,
        validatedContext,
        requestMeta,
        target,
      );
    }

    // 2. Remote / NAF hub intent resolution
    const remoteResult = await this.transport
      .sendNaf<{
        source?: AppIdentifier;
        version?: string;
        result?: DeskContext | null;
        resultMetadata?: ContextMetadata | null;
      } | null>({
        kind: "request",
        method: "fdc.raiseIntent",
        args: {
          intent,
          context: validatedContext,
          metadata: requestMeta,
          ...(target ? { target } : {}),
        },
      })
      .catch(() => null);

    if (remoteResult && remoteResult.source) {
      const resolvedSource = normalizeAppIdentifier(remoteResult.source);
      const resultContext = remoteResult.result ?? null;
      const resultMeta = remoteResult.resultMetadata ??
        (resultContext
          ? buildContextMetadata(
            resolvedSource,
            { traceId: requestMeta.traceId },
            this.now,
            this.traceIdFactory,
          )
          : null);
      return {
        source: resolvedSource,
        intent,
        version: remoteResult.version ?? "3.0",
        getResult: () => Promise.resolve(resultContext),
        getResultMetadata: () => Promise.resolve(resultMeta),
      };
    }

    throw new Error(`ResolveError.NoAppsFound: no handler registered for intent "${intent}"`);
  }

  /**
   * Queue an intent locally until a handler registers (used for lazy-mounted
   * modules) within `MAX_PENDING_INTENTS_PER_NAME`.
   */
  queuePendingIntent(
    intent: string,
    context: DeskContext,
    metadata?: AppProvidableContextMetadata,
  ): Promise<IntentResolution> {
    const validated = validateDeskContext(context);
    const meta = buildContextMetadata(
      this.defaultSource,
      metadata,
      this.now,
      this.traceIdFactory,
    );
    const existing = this.intentListeners.get(intent);
    if (existing && existing.size > 0) {
      return this.executeLocalIntent(
        [...existing][0]!,
        intent,
        validated,
        meta,
      );
    }
    const queue = this.pendingIntents.get(intent) ?? [];
    if (queue.length >= MAX_PENDING_INTENTS_PER_NAME) {
      queue.shift();
    }
    return new Promise<IntentResolution>((resolve, reject) => {
      queue.push({ intent, context: validated, metadata: meta, resolve, reject });
      this.pendingIntents.set(intent, queue);
    });
  }

  private async executeLocalIntent(
    handler: IntentListener,
    intent: string,
    context: DeskContext,
    requestMeta: ContextMetadata,
    target?: AppIdentifier,
  ): Promise<IntentResolution> {
    const resolvedSource: AppIdentifier = target ?? this.defaultSource;
    const rawResult = await handler(context, requestMeta);
    const resultContext = rawResult ? validateDeskContext(rawResult) : null;
    const resultMetadata = resultContext
      ? buildContextMetadata(
        resolvedSource,
        {
          traceId: requestMeta.traceId,
          ...(requestMeta.custom !== undefined
            ? { custom: requestMeta.custom }
            : {}),
        },
        this.now,
        this.traceIdFactory,
      )
      : null;

    return {
      source: resolvedSource,
      intent,
      version: "3.0",
      getResult: () => Promise.resolve(resultContext),
      getResultMetadata: () => Promise.resolve(resultMetadata),
    };
  }
}
