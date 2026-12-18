<script lang="ts">
  // ===== Predictive Dock — debug overlay =====
  // Shows the live prediction surface: top candidates (app id, P, ETA,
  // score), the active model and rolling diagnostics. Renders nothing unless
  // settings.byWidget["@seelen/weg"].predictiveDock.debugOverlay is enabled.
  // Pure read-only surface: pointer-events: none (see weg.scss).
  import { t } from "../i18n/index.ts";
  import { predictionState, type FocusPredictionDiagnostics } from "../state/prediction.svelte.ts";

  const predictions = $derived(predictionState.state?.predictions ?? []);
  const diagnostics = $derived(predictionState.diagnostics);
  const highlightedAppId = $derived(predictionState.highlightedAppId);

  function formatPct(value: number | null | undefined): string {
    if (value == null || Number.isNaN(value)) return "—";
    return `${(value * 100).toFixed(0)}%`;
  }

  /**
   * Neural shadow top-1: the backend reports `shadowModel: "none"` while no
   * real neural inference is active (feature off / placeholder scorer), so a
   * literal 0% would be misleading — show "n/a" instead (review #9).
   */
  function formatShadowTop1(d: FocusPredictionDiagnostics | null): string {
    if (!d || !d.shadowModel || d.shadowModel === "none") return "n/a";
    return formatPct(d.shadowTop1);
  }

  function formatMs(value: number | null | undefined): string {
    if (value == null || Number.isNaN(value)) return "—";
    return `${Math.round(value)}ms`;
  }

  function scoreClass(score: number): string {
    // Balanced profile defaults: activation 0.40 / deactivation 0.20.
    if (score >= 0.4) return "score-good";
    if (score >= 0.2) return "score-ok";
    return "score-low";
  }
</script>

{#if predictionState.debugEnabled}
  <div class="weg-prediction-overlay" data-weg-prediction-overlay>
    <div class="weg-prediction-overlay-header">
      <span class="weg-prediction-overlay-title">{$t("prediction_overlay.title")}</span>
      <span class="weg-prediction-overlay-model" title={diagnostics?.activeModel}>
        {diagnostics?.activeModel ?? "—"}
      </span>
    </div>

    <div class="weg-prediction-overlay-stats">
      <span>{$t("prediction_overlay.rolling_top1")} <b>{formatPct(diagnostics?.rollingTop1)}</b></span>
      <span>{$t("prediction_overlay.shadow_top1")} <b>{formatShadowTop1(diagnostics)}</b></span>
      <span title={diagnostics?.shadowReason}>{diagnostics?.shadowModel ?? "—"}</span>
      <span>{$t("prediction_overlay.lead_median")} <b>{formatMs(diagnostics?.anticipationLeadMsMedian)}</b></span>
      <span>{$t("prediction_overlay.transitions")} <b>{diagnostics?.transitionCount ?? 0}</b></span>
    </div>

    <ol class="weg-prediction-overlay-list">
      {#each predictions as p (p.predictionId)}
        <li class:is-target={p.targetAppId === highlightedAppId}>
          <span class="weg-prediction-overlay-app" title={p.targetAppId}>{p.targetAppId}</span>
          <span class="weg-prediction-overlay-num">{formatPct(p.calibratedProbability ?? p.nextProbability)}</span>
          <span class="weg-prediction-overlay-num">{formatMs(p.expectedSwitchMs)}</span>
          <span
            class="weg-prediction-overlay-num weg-prediction-overlay-score {scoreClass(p.anticipationScore)}"
          >
            {p.anticipationScore.toFixed(2)}
          </span>
        </li>
      {:else}
        <li class="weg-prediction-overlay-empty">{$t("prediction_overlay.empty")}</li>
      {/each}
    </ol>
  </div>
{/if}