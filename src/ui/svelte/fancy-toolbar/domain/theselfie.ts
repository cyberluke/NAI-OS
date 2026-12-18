export type TheSelfieAction =
  | "capture-rect"
  | "take-selfie"
  | "save-viral"
  | "toggle-viral"
  | "controller"
  | "open-last"
  | "open"
  | "start-tray";

export interface TheSelfieState {
  installed: boolean;
  running: boolean;
  rollingBufferActive: boolean;
  lastFilePath: string | null;
  lastFileName: string | null;
  lastFileExists: boolean;
  lastTitle: string | null;
  isHdr: boolean;
  peakNits: number | null;
  timestamp: string | null;
  eventType: string | null;
}

export const EMPTY_THESELFIE_STATE: TheSelfieState = {
  installed: false,
  running: false,
  rollingBufferActive: false,
  lastFilePath: null,
  lastFileName: null,
  lastFileExists: false,
  lastTitle: null,
  isHdr: false,
  peakNits: null,
  timestamp: null,
  eventType: null,
};

export type TheSelfieStatusKind = "recording" | "ready" | "stopped" | "uninstalled";

export function theselfieStatusKind(state: TheSelfieState): TheSelfieStatusKind {
  if (state.rollingBufferActive) return "recording";
  if (state.running) return "ready";
  if (state.installed) return "stopped";
  return "uninstalled";
}

export function normalizeTheSelfieState(raw: unknown): TheSelfieState {
  if (!raw || typeof raw !== "object") return { ...EMPTY_THESELFIE_STATE };
  const obj = raw as Record<string, unknown>;
  return {
    installed: Boolean(obj.installed),
    running: Boolean(obj.running),
    rollingBufferActive: Boolean(obj.rollingBufferActive),
    lastFilePath: typeof obj.lastFilePath === "string" ? obj.lastFilePath : null,
    lastFileName: typeof obj.lastFileName === "string" ? obj.lastFileName : null,
    lastFileExists: Boolean(obj.lastFileExists),
    lastTitle: typeof obj.lastTitle === "string" ? obj.lastTitle : null,
    isHdr: Boolean(obj.isHdr),
    peakNits: typeof obj.peakNits === "number" && Number.isFinite(obj.peakNits)
      ? obj.peakNits
      : null,
    timestamp: typeof obj.timestamp === "string" ? obj.timestamp : null,
    eventType: typeof obj.eventType === "string" ? obj.eventType : null,
  };
}

export function theselfieTooltip(state: TheSelfieState): string {
  const parts: string[] = ["The Selfie!"];
  const kind = theselfieStatusKind(state);
  if (kind === "recording") {
    parts.push("Rolling buffer recording");
  } else if (kind === "ready") {
    parts.push("Running in tray");
  } else if (kind === "stopped") {
    parts.push("Installed (click to capture or open settings)");
  } else {
    parts.push("Not installed yet");
  }
  if (state.lastFileName) {
    parts.push(`Last: ${state.lastFileName}`);
  }
  return parts.join(" · ");
}
