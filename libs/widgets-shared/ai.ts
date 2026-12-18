import { terminalBus, TerminalCommand } from "@nai/terminal-bus";

type Json = string | number | boolean | null | Json[] | { [key: string]: Json };
type Operation = "chat" | "embeddings" | "rerank" | "vision" | "models" | "capabilities" | "speech" | "transcriptions";

/** NAI-owned AI features use IPC, never the paired secret or a provider URL. */
async function request<T>(operation: Operation, payload: { [key: string]: Json } = {}): Promise<T> {
  return await terminalBus.invoke<T>(TerminalCommand.NaiAiRequest, { operation, payload });
}

export const aiGateway = {
  request,
  async transcribe(audio: Blob, options: {
    filename?: string;
    model?: string;
    language?: string;
    task?: "transcribe" | "translate";
    diarize?: boolean;
    timestamp_granularities?: "segment" | "segment,word";
  } = {}) {
    if (!audio.size || audio.size > 25 * 1024 * 1024) throw new Error("KELVIN_AUDIO_SIZE_LIMIT");
    const data = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result).split(",", 2)[1] ?? "");
      reader.onerror = () => reject(new Error("KELVIN_AUDIO_READ_FAILED"));
      reader.readAsDataURL(audio);
    });
    const payload: { [key: string]: Json } = {
      audioBase64: data,
      mimeType: audio.type || "audio/wav",
      response_format: "verbose_json",
    };
    for (const [key, value] of Object.entries(options)) if (value !== undefined) payload[key] = value;
    return request<{ text: string; segments?: { start: number; end: number; text: string; speaker?: string }[] }>(
      "transcriptions",
      payload,
    );
  },
  async speak(input: string, options: SpeechOptions = {}): Promise<Blob> {
    return (await aiGateway.speakNarration(input, options)).blob;
  },
  /**
   * Narration synthesis with the engine metadata the UI needs for its cache
   * identity. The backend prefers the local LUSI Host and reports which engine,
   * model and voice actually served; Kelvin remains the fallback.
   */
  async speakNarration(input: string, options: SpeechOptions = {}): Promise<SpeechAudio> {
    const payload: { [key: string]: Json } = { input };
    for (const [key, value] of Object.entries(options)) if (value !== undefined) payload[key] = value;
    const response = await request<{
      audioBase64: string;
      mimeType?: string;
      engine?: string;
      provider?: string;
      model?: string;
      voice?: string;
      language?: string;
      durationSec?: number;
      device?: string;
    }>("speech", payload);
    if (!response.audioBase64) throw new Error("SPEECH_AUDIO_MISSING");
    // Bound the decode: the backend already caps the WAV, this only protects
    // the webview from a malformed/hostile envelope.
    if (response.audioBase64.length > 48 * 1024 * 1024) throw new Error("SPEECH_AUDIO_SIZE_LIMIT");
    const binary = atob(response.audioBase64);
    const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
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
