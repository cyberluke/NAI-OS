import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  EMPTY_THESELFIE_STATE,
  normalizeTheSelfieState,
  type TheSelfieAction,
  type TheSelfieState,
} from "../domain/theselfie.ts";

let state = $state<TheSelfieState>({ ...EMPTY_THESELFIE_STATE });
let lastError = $state<string | null>(null);
let busy = $state(false);
let initialized = false;

class TheSelfieController {
  get state() {
    return state;
  }
  get lastError() {
    return lastError;
  }
  get busy() {
    return busy;
  }

  async init() {
    if (!initialized) {
      initialized = true;
      void listen<unknown>("nai::theselfie-state-changed", (event) => {
        state = normalizeTheSelfieState(event.payload);
      }).catch(() => {});
    }
    await this.refresh();
    if (!state.installed) {
      setTimeout(() => void this.refresh(), 2000);
      setTimeout(() => void this.refresh(), 5000);
    }
  }

  async refresh() {
    try {
      const payload = await invoke("extension_invoke", { method: "workspace.theselfie_status" });
      state = normalizeTheSelfieState(payload);
    } catch {
      // Keep prior state on transient probe failures.
    }
  }

  async trigger(action: TheSelfieAction): Promise<void> {
    busy = true;
    lastError = null;
    try {
      const payload = await invoke("extension_invoke", {
        method: "workspace.theselfie_trigger",
        payload: { action },
      });
      state = normalizeTheSelfieState(payload);
    } catch (caught) {
      lastError = caught instanceof Error ? caught.message : String(caught);
    } finally {
      busy = false;
    }
  }
}

export const theselfieState = new TheSelfieController();
