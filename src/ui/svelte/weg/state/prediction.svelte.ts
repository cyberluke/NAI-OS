// ===== Predictive Dock — frontend state =====
// Consumes the focus-prediction contract defined in
// libs/core/src/system_state/focus_prediction.rs (camelCase serde) and
// bridged by src/background/modules/focus_prediction/.
// Spec: docs/v2/predictive_dock_next_focus.md (§13 visualization, §27 failure
// containment).
//
// Pure matching/parsing rules live in ./predictionMatch.ts (unit-testable);
// this module owns the reactive state (lazyRune + class-with-getters, see
// AGENTS.md).

import {
  type FocusPrediction,
  type FocusPredictionDiagnostics,
  type FocusPredictionState,
  terminalBus,
  TerminalCommand,
  TerminalEvent,
} from "@nai/terminal-bus";
import { lazyRune } from "libs/ui/svelte/utils";
import { settings } from "./getters.svelte.ts";
import {
  DEFAULT_STRENGTH_BANDS,
  offMonitorWindowsForItem,
  predictedCrossMonitorWindow,
  predictedWindowForTarget,
  PREDICTION_ID_PREFIX,
  predictionTargetsItem,
} from "./predictionMatch.ts";

// Re-exported for import compatibility with the pre-refactor surface.
export {
  offMonitorWindowsForItem,
  predictedCrossMonitorWindow,
  predictedWindowForTarget,
  PREDICTION_ID_PREFIX,
  predictionTargetsItem,
};

// Extension bus types are the single source of truth; this module only
// adds reactive state and UI helpers on top.
export type {
  FocusPrediction,
  FocusPredictionDiagnostics,
  FocusPredictionState,
};

// Listeners first: they may fire before the initial fetch resolves; init()
// never overwrites a value an event set during the fetch (double-check).
const prediction = lazyRune<FocusPredictionState>(() =>
  terminalBus.invoke(TerminalCommand.GetFocusPrediction),
);
const diagnostics = lazyRune<FocusPredictionDiagnostics>(() =>
  terminalBus.invoke(TerminalCommand.GetFocusPredictionDiagnostics),
);

void terminalBus
  .subscribe(TerminalEvent.FocusPredictionChanged, prediction.setByPayload)
  .catch(() => {});
void terminalBus
  .subscribe(TerminalEvent.FocusPredictionDiagnosticsChanged, diagnostics.setByPayload)
  .catch(() => {});

// Spec §27: prediction is disposable state — a failing backend must never
// break the dock, so init errors are swallowed.
void prediction.init().catch(() => {});
void diagnostics.init().catch(() => {});

class PredictionState {
  get state(): FocusPredictionState | null {
    return prediction.value ?? null;
  }

  get diagnostics(): FocusPredictionDiagnostics | null {
    return diagnostics.value ?? null;
  }

  /** The app id currently highlighted after hysteresis, if any. */
  get highlightedAppId(): string | null {
    return prediction.value?.highlightedAppId ?? null;
  }

  /** Highlight strength 0..=1 for the highlighted target. */
  get highlightStrength(): number {
    return prediction.value?.highlightStrength ?? 0;
  }

  get isWarmedUp(): boolean {
    return prediction.value?.warmedUp ?? false;
  }

  get enabled(): boolean {
    return (settings.value as any)?.byWidget?.["@seelen/weg"]?.predictiveDock?.enabled ?? true;
  }

  get shadowOnly(): boolean {
    return (settings.value as any)?.byWidget?.["@seelen/weg"]?.predictiveDock?.shadowOnly ?? false;
  }

  get debugEnabled(): boolean {
    return (settings.value as any)?.byWidget?.["@seelen/weg"]?.predictiveDock?.debugOverlay ?? false;
  }

  /**
   * Visual band for the current highlight strength, or null when below the
   * minimum visible band. Bands: breath · halo · strong · pulse.
   *
   * Band minimums are user-tunable settings (`predictiveDock.strengthBand*`,
   * defaults in DEFAULT_STRENGTH_BANDS); both camelCase and snake_case keys
   * are accepted. See weg.scss `// ===== Predictive Dock =====`.
   */
  get strengthBand(): "pulse" | "strong" | "halo" | "breath" | null {
    const s = this.highlightStrength;
    const pd = (settings.value as any)?.byWidget?.["@seelen/weg"]?.predictiveDock ?? {};
    const breath = pd.strengthBandBreath ?? pd.strength_band_breath ?? DEFAULT_STRENGTH_BANDS.breath;
    const halo = pd.strengthBandHalo ?? pd.strength_band_halo ?? DEFAULT_STRENGTH_BANDS.halo;
    const strong = pd.strengthBandStrong ?? pd.strength_band_strong ?? DEFAULT_STRENGTH_BANDS.strong;
    const pulse = pd.strengthBandPulse ?? pd.strength_band_pulse ?? DEFAULT_STRENGTH_BANDS.pulse;
    if (s >= pulse) return "pulse";
    if (s >= strong) return "strong";
    if (s >= halo) return "halo";
    if (s >= breath) return "breath";
    return null;
  }
}

export const predictionState = new PredictionState();
