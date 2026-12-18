/**
 * Workstation bus SDK clean-room UI kit utilities for `@nai/terminal-bus` (MIT OR Apache-2.0).
 *
 * Provides host-agnostic DOM root discovery, reactive Svelte-compatible i18n
 * catalogs, build feature flags, relative time formatting, and the `aiGateway`
 * client over `TerminalBus.invoke("nai_ai_request")`.
 */

import { terminalBus } from "./bus.ts";
import { TerminalCommand } from "./types.ts";

// ---------------------------------------------------------------------------
// 1. DOM Root Container Helper
// ---------------------------------------------------------------------------

export function getRootContainer(id = "root"): HTMLElement {
  const doc = (globalThis as { document?: Document }).document;
  if (!doc || typeof doc.getElementById !== "function") {
    throw new Error("Document is unavailable for getRootContainer()");
  }
  const element = doc.getElementById(id);
  if (!element) {
    throw new Error(
      id === "root"
        ? "Root element not found"
        : `Root element "#${id}" not found`,
    );
  }
  return element;
}

// ---------------------------------------------------------------------------
// 2. Svelte-Compatible Reactive i18n Catalog
// ---------------------------------------------------------------------------

export type TranslationDictionary = Record<string, unknown>;
export type TranslationCatalogMap = Record<string, TranslationDictionary>;
export type TranslateParams = Record<string, string | number>;
export type TranslateFn = (key: string, params?: TranslateParams) => string;

export interface ReadableStore<T> {
  subscribe(run: (value: T) => void): () => void;
}

export interface I18nLocaleController extends ReadableStore<string> {
  readonly value: string;
  set(nextLocale: string): Promise<void>;
  register(localeCode: string, dictionary: TranslationDictionary): void;
}

export interface I18nCatalog {
  locale: I18nLocaleController;
  t: ReadableStore<TranslateFn>;
}

export interface CreateI18nCatalogOptions {
  fallbackLocale?: string;
  loadLocale?: (
    locale: string,
  ) => Promise<TranslationDictionary | null | undefined>;
}

function lookupDottedKey(
  dictionary: TranslationDictionary | undefined,
  key: string,
): string | undefined {
  if (!dictionary) return undefined;
  if (typeof dictionary[key] === "string") {
    return dictionary[key] as string;
  }
  const parts = key.split(".");
  let cursor: unknown = dictionary;
  for (const part of parts) {
    if (cursor === null || typeof cursor !== "object") {
      return undefined;
    }
    cursor = (cursor as Record<string, unknown>)[part];
  }
  return typeof cursor === "string" ? cursor : undefined;
}

function interpolateParams(
  template: string,
  params?: TranslateParams,
): string {
  if (!params) return template;
  return template.replace(
    /\{\{([^}]+)\}\}|\{([^}]+)\}/g,
    (match, doubleKey: string | undefined, singleKey: string | undefined) => {
      const name = (doubleKey ?? singleKey ?? "").trim();
      if (!name) return match;
      const value = params[name];
      return value !== undefined ? String(value) : match;
    },
  );
}

export function createI18nCatalog(
  translationsByLocale: TranslationCatalogMap = {},
  initialLocale = "en",
  options: CreateI18nCatalogOptions = {},
): I18nCatalog {
  const catalog: TranslationCatalogMap = { ...translationsByLocale };
  const fallbackLocale = options.fallbackLocale ?? "en";
  let currentLocale = initialLocale.trim() || fallbackLocale;

  const tSubscribers = new Set<(fn: TranslateFn) => void>();
  const localeSubscribers = new Set<(loc: string) => void>();

  const translate: TranslateFn = (key, params) => {
    if (!key) return "";
    const resolved =
      lookupDottedKey(catalog[currentLocale], key) ??
      lookupDottedKey(catalog[fallbackLocale], key) ??
      key;
    return interpolateParams(resolved, params);
  };

  let currentTranslator: TranslateFn = (key, params) => translate(key, params);

  const notify = () => {
    currentTranslator = (key, params) => translate(key, params);
    for (const listener of [...tSubscribers]) {
      listener(currentTranslator);
    }
    for (const listener of [...localeSubscribers]) {
      listener(currentLocale);
    }
  };

  const locale: I18nLocaleController = {
    get value(): string {
      return currentLocale;
    },
    subscribe(run: (value: string) => void): () => void {
      run(currentLocale);
      localeSubscribers.add(run);
      return () => {
        localeSubscribers.delete(run);
      };
    },
    async set(nextLocale: string): Promise<void> {
      const normalized = nextLocale.trim();
      if (!normalized) return;
      if (!catalog[normalized] && options.loadLocale) {
        try {
          const loaded = await options.loadLocale(normalized);
          if (loaded && typeof loaded === "object") {
            catalog[normalized] = loaded;
          }
        } catch {
          // Keep fallback locale resolution intact when optional locale fetch fails.
        }
      }
      currentLocale = normalized;
      notify();
    },
    register(localeCode: string, dictionary: TranslationDictionary): void {
      const normalized = localeCode.trim();
      if (!normalized) return;
      catalog[normalized] = dictionary;
      notify();
    },
  };

  const t: ReadableStore<TranslateFn> = {
    subscribe(run: (value: TranslateFn) => void): () => void {
      run(currentTranslator);
      tSubscribers.add(run);
      return () => {
        tSubscribers.delete(run);
      };
    },
  };

  return { locale, t };
}

// ---------------------------------------------------------------------------
// 3. Build Feature Flags
// ---------------------------------------------------------------------------

export interface NaiBuildFeatures {
  castExperimental: boolean;
  v271: boolean;
  infra: boolean;
  activities: boolean;
}

declare const __NAI_FEATURES__: Partial<NaiBuildFeatures> | undefined;

function readBuildFeatures(): NaiBuildFeatures {
  const fromDefine =
    typeof __NAI_FEATURES__ !== "undefined" ? __NAI_FEATURES__ : undefined;
  const fromGlobal = (
    globalThis as { __NAI_FEATURES__?: Partial<NaiBuildFeatures> }
  ).__NAI_FEATURES__;
  const raw = fromDefine ?? fromGlobal;
  return {
    castExperimental: Boolean(raw?.castExperimental),
    v271: Boolean(raw?.v271),
    infra: Boolean(raw?.infra),
    activities: Boolean(raw?.activities),
  };
}

export const NAI_BUILD: NaiBuildFeatures = Object.freeze(readBuildFeatures());

// ---------------------------------------------------------------------------
// 4. Relative Time Formatter
// ---------------------------------------------------------------------------

export function relativeTimeFromNow(
  date: Date | number | string,
  locale?: string,
): string {
  const target = date instanceof Date ? date : new Date(date);
  const diffMs = target.getTime() - Date.now();
  if (!Number.isFinite(diffMs)) return "";

  const absSeconds = Math.floor(Math.abs(diffMs) / 1000);
  const sign = diffMs < 0 ? -1 : 1;

  const lang =
    locale ??
    (globalThis as { navigator?: { language?: string } }).navigator?.language ??
    "en";
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: "auto" });

  const years = Math.floor(absSeconds / (86400 * 365));
  if (years > 0) return rtf.format(sign * years, "year");

  const months = Math.floor(absSeconds / (86400 * 30));
  if (months > 0) return rtf.format(sign * months, "month");

  const weeks = Math.floor(absSeconds / (86400 * 7));
  if (weeks > 0) return rtf.format(sign * weeks, "week");

  const days = Math.floor(absSeconds / 86400);
  if (days > 0) return rtf.format(sign * days, "day");

  const hours = Math.floor(absSeconds / 3600);
  if (hours > 0) return rtf.format(sign * hours, "hour");

  const minutes = Math.floor(absSeconds / 60);
  if (minutes > 0) return rtf.format(sign * minutes, "minute");

  return rtf.format(sign * absSeconds, "second");
}

// ---------------------------------------------------------------------------
// 5. AI Gateway Client (`nai_ai_request` over TerminalBus)
// ---------------------------------------------------------------------------

export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

export type AiOperation =
  | "chat"
  | "embeddings"
  | "rerank"
  | "vision"
  | "models"
  | "capabilities"
  | "speech"
  | "transcriptions";

export interface SpeechOptions {
  voice?: string;
  model?: string;
  language?: string;
  speed?: number;
}

export interface SpeechAudio {
  blob: Blob;
  mimeType: string;
  engine: string;
  model: string;
  voice: string;
  language?: string;
  durationSec?: number;
  device?: string;
}

export interface TranscribeOptions {
  filename?: string;
  model?: string;
  language?: string;
  task?: "transcribe" | "translate";
  diarize?: boolean;
  timestamp_granularities?: "segment" | "segment,word";
}

export interface TranscribeSegment {
  start: number;
  end: number;
  text: string;
  speaker?: string;
}

export interface TranscribeResult {
  text: string;
  segments?: TranscribeSegment[];
}

async function aiRequest<T>(
  operation: AiOperation,
  payload: Record<string, JsonValue> = {},
): Promise<T> {
  return await terminalBus.invoke<T>(TerminalCommand.NaiAiRequest, {
    operation,
    payload,
  });
}

function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const raw = typeof reader.result === "string" ? reader.result : "";
      resolve(raw.split(",", 2)[1] ?? "");
    };
    reader.onerror = () => reject(new Error("AI_GATEWAY_AUDIO_READ_FAILED"));
    reader.readAsDataURL(blob);
  });
}

export interface AiGatewayClient {
  request<T>(
    operation: AiOperation,
    payload?: Record<string, JsonValue>,
  ): Promise<T>;
  transcribe(
    audio: Blob,
    options?: TranscribeOptions,
  ): Promise<TranscribeResult>;
  speak(input: string, options?: SpeechOptions): Promise<Blob>;
  speakNarration(
    input: string,
    options?: SpeechOptions,
  ): Promise<SpeechAudio>;
}

export const aiGateway: AiGatewayClient = {
  request: aiRequest,

  async transcribe(
    audio: Blob,
    options: TranscribeOptions = {},
  ): Promise<TranscribeResult> {
    if (!audio.size || audio.size > 25 * 1024 * 1024) {
      throw new Error("AI_GATEWAY_AUDIO_SIZE_LIMIT");
    }
    const audioBase64 = await blobToBase64(audio);
    const payload: Record<string, JsonValue> = {
      audioBase64,
      mimeType: audio.type || "audio/wav",
      response_format: "verbose_json",
    };
    for (const [key, value] of Object.entries(options)) {
      if (value !== undefined) payload[key] = value;
    }
    return await aiRequest<TranscribeResult>("transcriptions", payload);
  },

  async speak(input: string, options: SpeechOptions = {}): Promise<Blob> {
    return (await aiGateway.speakNarration(input, options)).blob;
  },

  async speakNarration(
    input: string,
    options: SpeechOptions = {},
  ): Promise<SpeechAudio> {
    const payload: Record<string, JsonValue> = { input };
    for (const [key, value] of Object.entries(options)) {
      if (value !== undefined) payload[key] = value;
    }
    const response = await aiRequest<{
      audioBase64?: string;
      mimeType?: string;
      engine?: string;
      provider?: string;
      model?: string;
      voice?: string;
      language?: string;
      durationSec?: number;
      device?: string;
    }>("speech", payload);

    if (!response.audioBase64) {
      throw new Error("SPEECH_AUDIO_MISSING");
    }
    if (response.audioBase64.length > 48 * 1024 * 1024) {
      throw new Error("SPEECH_AUDIO_SIZE_LIMIT");
    }
    const binary = atob(response.audioBase64);
    const bytes = Uint8Array.from(binary, (ch) => ch.charCodeAt(0));
    const mimeType = response.mimeType || "audio/wav";
    return {
      blob: new Blob([bytes], { type: mimeType }),
      mimeType,
      engine: response.engine || response.provider || "unknown",
      model: response.model || "",
      voice: response.voice || "",
      language: response.language || options.language || "",
      durationSec: response.durationSec,
      device: response.device,
    };
  },
};
