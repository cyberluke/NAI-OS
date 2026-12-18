/**
 * Workstation bus SDK clean-room Svelte 5 primitives for `@nai/terminal-bus` (MIT OR Apache-2.0).
 *
 * Provides `lazyRune`, `persistentRune` / `persistentRuneIdle` (backed by
 * `TerminalBus` `read_data_file` / `write_data_file`), and `iconPackState`
 * (`state_get_icon_packs` / `get_icon`) with zero `eythaann` / `@seelen-ui/lib` code.
 */

import { Settings, terminalBus } from "./bus.ts";
import { TerminalCommand, TerminalEvent } from "./types.ts";

// ---------------------------------------------------------------------------
// 1. LazyRune (Svelte 5 async event-safe rune)
// ---------------------------------------------------------------------------

export class LazyRune<T> {
  private _value = $state.raw<T | undefined>(undefined);
  private initialized = $state(false);
  private readonly loader: () => Promise<T> | T;

  constructor(loader: () => Promise<T> | T, fallback?: T) {
    this.loader = loader;
    this._value = fallback;
    this.setByPayload = this.setByPayload.bind(this);
  }

  get value(): T {
    return this._value as T;
  }

  set value(next: T) {
    this.initialized = true;
    this._value = next;
  }

  async init(): Promise<T> {
    if (!this.initialized) {
      const awaited = await this.loader();
      if (!this.initialized) {
        this.value = awaited;
      }
    }
    return this._value as T;
  }

  setByPayload({ payload }: { payload: T }): void {
    this.value = payload;
  }

  isInitialized(): boolean {
    return this.initialized;
  }
}

export function lazyRune<T>(
  loader: () => Promise<T> | T,
  fallback?: T,
): LazyRune<T> {
  return new LazyRune(loader, fallback);
}

// ---------------------------------------------------------------------------
// 2. PersistentRune (TerminalBus `read_data_file` / `write_data_file`)
// ---------------------------------------------------------------------------

export interface RuneValidator<T> {
  parse(raw: unknown): T;
}

function createDebouncer<TArgs extends unknown[]>(
  fn: (...args: TArgs) => void,
  waitMs: number,
): (...args: TArgs) => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return (...args: TArgs) => {
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      fn(...args);
    }, waitMs);
  };
}

export class PersistentRune<T> {
  private _ready = false;
  private _hasStoredValue = false;
  private _value: T;
  private readonly storeKey: string;
  private readonly validator?: RuneValidator<T>;
  private readonly debouncedSave: (value: T) => void;
  private _hydrated: Promise<void> = Promise.resolve();

  private constructor(
    storeKey: string,
    initial: T,
    validator?: RuneValidator<T>,
  ) {
    this.storeKey = storeKey;
    this.validator = validator;
    this._value = $state(initial);
    this.debouncedSave = createDebouncer((next: T) => {
      void this.saveToFile(next);
    }, 500);
  }

  static async create<T>(
    storeKey: string,
    initial: T,
    validator?: RuneValidator<T>,
  ): Promise<PersistentRune<T>> {
    const rune = new PersistentRune(storeKey, initial, validator);
    const stored = await rune.loadFromFile();
    if (stored !== null) {
      rune._value = stored;
      rune._hasStoredValue = true;
    }
    rune._ready = true;
    return rune;
  }

  static createNonBlocking<T>(
    storeKey: string,
    initial: T,
    validator?: RuneValidator<T>,
  ): PersistentRune<T> {
    const rune = new PersistentRune(storeKey, initial, validator);
    rune._hydrated = rune.loadFromFile().then((stored) => {
      if (stored !== null && !rune._hasStoredValue) {
        rune._value = stored;
        rune._hasStoredValue = true;
      }
      rune._ready = true;
    });
    return rune;
  }

  get hydrated(): Promise<void> {
    return this._hydrated;
  }

  get value(): T {
    return this._value;
  }

  set value(next: T) {
    this._value = next;
    if (this._ready) {
      this.debouncedSave(next);
    }
  }

  get hasStoredValue(): boolean {
    return this._hasStoredValue;
  }

  private async loadFromFile(): Promise<T | null> {
    try {
      const content = await terminalBus.invoke<string>(
        TerminalCommand.ReadFile,
        { filename: `${this.storeKey}.json` },
      );
      const parsed: unknown = JSON.parse(content);
      return this.validator ? this.validator.parse(parsed) : (parsed as T);
    } catch {
      return null;
    }
  }

  private async saveToFile(value: T): Promise<void> {
    try {
      await terminalBus.invoke(TerminalCommand.WriteFile, {
        filename: `${this.storeKey}.json`,
        content: JSON.stringify(value),
      });
    } catch (error) {
      console.error(
        `PersistentRune failed to write "${this.storeKey}.json":`,
        error,
      );
    }
  }
}

export function persistentRune<T>(
  key: string,
  initial: T,
  validator?: RuneValidator<T>,
): Promise<PersistentRune<T>> {
  return PersistentRune.create(key, initial, validator);
}

export function persistentRuneIdle<T>(
  key: string,
  initial: T,
  validator?: RuneValidator<T>,
): PersistentRune<T> {
  return PersistentRune.createNonBlocking(key, initial, validator);
}

// ---------------------------------------------------------------------------
// 3. IconPackState (`state_get_icon_packs` / `get_icon`)
// ---------------------------------------------------------------------------

export interface IconAsset {
  base: string | null;
  dark: string | null;
  light: string | null;
  mask: string | null;
  isAproximatelySquare: boolean;
}

export interface IconPackEntry {
  type: "unique" | "shared" | "custom";
  key?: string;
  path?: string | null;
  umid?: string | null;
  extension?: string;
  redirect?: string | null;
  icon?: IconAsset | null;
}

export interface IconPack {
  id: string;
  metadata?: { path?: string };
  missing?: IconAsset | null;
  entries?: IconPackEntry[];
}

export interface ResolvedIconState {
  src: string | null;
  mask: string | null;
  isSquare: boolean;
  source: "system" | "pack" | "none";
}

function toIconAssetUrl(
  basePath: string | undefined,
  rel: string | null | undefined,
): string | null {
  if (!rel) return null;
  if (/^(https?|asset|data):/i.test(rel)) return rel;
  let raw = rel;
  if (basePath) {
    const windowsStyle = basePath.includes("\\") || /^[a-zA-Z]:/.test(basePath);
    const sep = windowsStyle ? "\\" : "/";
    const normalizedRel = windowsStyle ? rel.replace(/\//g, "\\") : rel;
    raw = `${basePath.replace(/[\\/]+$/, "")}${sep}${normalizedRel.replace(/^[\\/]+/, "")}`;
  }
  const converter = (
    globalThis as {
      __TAURI_INTERNALS__?: { convertFileSrc?: (path: string) => string };
    }
  ).__TAURI_INTERNALS__?.convertFileSrc;
  return converter
    ? converter(raw)
    : `https://asset.localhost/${encodeURIComponent(raw)}`;
}

function normalizeIconAsset(
  basePath: string | undefined,
  asset: IconAsset,
): IconAsset {
  return {
    base: toIconAssetUrl(basePath, asset.base),
    dark: toIconAssetUrl(basePath, asset.dark),
    light: toIconAssetUrl(basePath, asset.light),
    mask: toIconAssetUrl(basePath, asset.mask),
    isAproximatelySquare: Boolean(asset.isAproximatelySquare),
  };
}

function normalizePacks(rawPacks: IconPack[]): IconPack[] {
  return rawPacks.map((pack) => {
    const basePath = pack.metadata?.path;
    return {
      ...pack,
      missing: pack.missing
        ? normalizeIconAsset(basePath, pack.missing)
        : null,
      entries: (pack.entries ?? []).map((entry) => ({
        ...entry,
        path: entry.type === "unique" ? (entry.path?.toLowerCase() ?? null) : entry.path,
        extension: entry.type === "shared" && entry.extension
          ? entry.extension.toLowerCase()
          : entry.extension,
        icon: entry.icon ? normalizeIconAsset(basePath, entry.icon) : null,
      })),
    };
  });
}

function extractActivePackIds(settings: unknown): string[] {
  if (!settings || typeof settings !== "object") return [];
  const rec = settings as Record<string, unknown>;
  if (Array.isArray(rec["activeIconPacks"])) {
    return rec["activeIconPacks"].filter(
      (id): id is string => typeof id === "string",
    );
  }
  const inner = rec["inner"];
  if (inner && typeof inner === "object") {
    const innerPacks = (inner as Record<string, unknown>)["activeIconPacks"];
    if (Array.isArray(innerPacks)) {
      return innerPacks.filter((id): id is string => typeof id === "string");
    }
  }
  return [];
}

class IconPackStateController {
  private availablePacks: IconPack[] = [];
  private activePackIds: string[] = [];
  private activePacks: IconPack[] = [];
  private _version = $state(0);
  private _prefersDark = $state(false);
  private initialized = $state(false);
  private initializing: Promise<void> | null = null;

  constructor() {
    if (typeof globalThis.matchMedia === "function") {
      const mq = globalThis.matchMedia("(prefers-color-scheme: dark)");
      this._prefersDark = mq.matches;
      mq.addEventListener("change", (ev) => {
        this._prefersDark = ev.matches;
        this._version += 1;
      });
    }
    if (typeof globalThis.window !== "undefined") {
      void this.ensureInitialized();
    }
  }

  get version(): number {
    return this._version;
  }

  get prefersDark(): boolean {
    return this._prefersDark;
  }

  get isInitialized(): boolean {
    return this.initialized;
  }

  private rebuildActivePacks(): void {
    const ordered: IconPack[] = [];
    for (let i = this.activePackIds.length - 1; i >= 0; i--) {
      const id = this.activePackIds[i];
      if (!id) continue;
      const found = this.availablePacks.find((p) => p.id === id);
      if (found) ordered.push(found);
    }
    this.activePacks = ordered;
    this._version += 1;
  }

  async ensureInitialized(): Promise<void> {
    if (this.initialized) return;
    if (this.initializing) return await this.initializing;
    this.initializing = (async () => {
      await this.refresh();
      await terminalBus
        .subscribe<IconPack[]>(
          TerminalEvent.StateIconPacksChanged,
          ({ payload }) => {
            if (Array.isArray(payload)) {
              this.availablePacks = normalizePacks(payload);
              this.rebuildActivePacks();
            }
          },
        )
        .catch(() => {});
      await terminalBus
        .subscribe<Record<string, unknown>>(
          TerminalEvent.StateSettingsChanged,
          ({ payload }) => {
            const ids = extractActivePackIds(payload);
            if (ids.length > 0 || (payload && "activeIconPacks" in payload)) {
              this.activePackIds = ids;
              this.rebuildActivePacks();
            }
          },
        )
        .catch(() => {});
      this.initialized = true;
    })();
    try {
      await this.initializing;
    } finally {
      this.initializing = null;
    }
  }

  async refresh(): Promise<void> {
    const [packs, settings] = await Promise.all([
      terminalBus
        .invoke<IconPack[]>(TerminalCommand.StateGetIconPacks)
        .catch(() => [] as IconPack[]),
      Settings.getAsync().catch(() => ({})),
    ]);
    this.availablePacks = Array.isArray(packs) ? normalizePacks(packs) : [];
    this.activePackIds = extractActivePackIds(settings);
    this.rebuildActivePacks();
  }

  private toResolved(
    asset: IconAsset | null | undefined,
    source: "system" | "pack",
  ): ResolvedIconState | null {
    if (!asset) return null;
    const src = (this._prefersDark ? asset.dark : asset.light) || asset.base;
    if (!src) return null;
    return {
      src,
      mask: asset.mask,
      isSquare: asset.isAproximatelySquare,
      source,
    };
  }

  private findEntryWithPack(
    args: {
      path?: string | null;
      umid?: string | null;
      target?: string | null;
    },
    seen = new Set<string>(),
  ): { entry: IconPackEntry; pack: IconPack } | null {
    const lowerPath = args.path?.toLowerCase();
    if (!lowerPath && !args.umid && !args.target) return null;
    if (lowerPath) seen.add(lowerPath);

    const lastDot = lowerPath?.lastIndexOf(".");
    const lastSlash = Math.max(
      lowerPath?.lastIndexOf("\\") ?? -1,
      lowerPath?.lastIndexOf("/") ?? -1,
    );
    const extension =
      lastDot !== undefined && lastDot > lastSlash
        ? lowerPath!.slice(lastDot + 1)
        : undefined;

    for (const pack of this.activePacks) {
      const entries = pack.entries ?? [];
      let entry = args.umid
        ? entries.find((e) => e.type === "unique" && e.umid === args.umid)
        : undefined;

      if (!entry && lowerPath) {
        const filename = extension === "exe"
          ? lowerPath.split(/[\\/]/).pop()
          : undefined;
        entry = entries.find(
          (e) =>
            e.type === "unique" &&
            !!e.path &&
            (e.path === lowerPath ||
              (filename !== undefined &&
                (e.path === filename || e.path.endsWith(`\\${filename}`)))),
        );
      }

      if (!entry && args.target) {
        const lowerTarget = args.target.toLowerCase();
        const filename = lowerTarget.endsWith(".exe")
          ? lowerTarget.split(/[\\/]/).pop()
          : undefined;
        entry = entries.find(
          (e) =>
            e.type === "unique" &&
            !!e.path &&
            (e.path === lowerTarget ||
              (filename !== undefined &&
                (e.path === filename || e.path.endsWith(`\\${filename}`)))),
        );
      }

      if (entry) {
        if (entry.redirect) {
          if (seen.has(entry.redirect)) return null;
          seen.add(entry.redirect);
          return this.findEntryWithPack({ path: entry.redirect }, seen);
        }
        if (entry.icon) {
          return { entry, pack };
        }
      }
    }

    if (!extension) {
      return null;
    }

    for (const pack of this.activePacks) {
      const entry = (pack.entries ?? []).find(
        (e) => e.type === "shared" && e.extension === extension,
      );
      if (entry?.icon) {
        return { entry, pack };
      }
    }
    return null;
  }

  resolveIcon(args: {
    path?: string | null;
    umid?: string | null;
    target?: string | null;
  }): ResolvedIconState | null {
    void this._version;
    const hit = this.findEntryWithPack(args);
    if (!hit?.entry.icon) return null;
    const source = hit.pack.id === "@system/icon-pack" ? "system" : "pack";
    return this.toResolved(hit.entry.icon, source);
  }

  getMissingIcon(preferredPackId?: string): ResolvedIconState | null {
    void this._version;
    if (preferredPackId) {
      const preferred = this.activePacks.find((p) => p.id === preferredPackId);
      if (preferred) {
        const resolved = this.toResolved(
          preferred.missing,
          preferred.id === "@system/icon-pack" ? "system" : "pack",
        );
        if (resolved) return resolved;
      }
    }
    for (const pack of this.activePacks) {
      const resolved = this.toResolved(
        pack.missing,
        pack.id === "@system/icon-pack" ? "system" : "pack",
      );
      if (resolved) return resolved;
    }
    return null;
  }

  getCustomIcon(name: string): ResolvedIconState | null {
    void this._version;
    for (const pack of this.activePacks) {
      const entry = (pack.entries ?? []).find(
        (e) => e.type === "custom" && e.key === name,
      );
      if (entry?.icon) {
        return this.toResolved(entry.icon, "pack");
      }
    }
    return null;
  }

  requestIconExtraction(args: {
    path?: string | null;
    umid?: string | null;
  }): Promise<void> {
    if (!args.path && !args.umid) return Promise.resolve();
    return terminalBus
      .invoke<void>(TerminalCommand.GetIcon, {
        path: args.path ?? null,
        umid: args.umid ?? null,
      })
      .catch(() => {});
  }
}

export const iconPackState = new IconPackStateController();
