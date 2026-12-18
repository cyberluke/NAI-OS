//! Shared types for the Predictive Dock (next-focus prediction).
//!
//! These types cross the Rust → TS boundary via ts-rs bindings; keep them
//! serde- and ts-rs-friendly (no references, no tuple variants in tagged
//! enums, camelCase renames).
//!
//! Quantity separation (non-negotiable):
//!   * `next_probability` — the model's ranking score / raw probability,
//!   * `calibrated_probability` — empirical P(next) from observed outcomes;
//!     `None` until the calibration bin has enough evidence,
//!   * `activation_confidence` — the value hysteresis thresholds apply to
//!     (calibrated when available, otherwise explicitly treated as uncalibrated),
//!   * `expected_switch_ms` — a LEARNED ETA from the temporal head; `None`
//!     when no trained head exists (never a constant placeholder),
//!   * `switch_within_*` — empirical Markov interval probabilities, a separate
//!     signal used by the anticipation score.

/// One prediction for a likely next focus target.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FocusPrediction {
    /// Opaque prediction id used to join prediction → outcome.
    pub prediction_id: String,
    /// Stable application identity (e.g. `nai.app.microsoft-edge`).
    pub target_app_id: String,
    /// Human-readable app name resolved from the live window (e.g. "Microsoft
    /// Edge"). `None` for targets that are not currently open.
    pub target_display_name: Option<String>,
    /// Secondary human-readable detail: the active browser tab title for
    /// tab-level targets, or the window title for app-level targets.
    pub target_display_detail: Option<String>,
    /// Optional semantic window identity inside the app.
    pub target_window_semantic_id: Option<String>,
    /// Monitor ID currently hosting the predicted target's live window, if open.
    #[serde(default)]
    pub current_monitor_id: Option<String>,
    /// Short user-friendly reason tag (e.g. "Recent switch", "On-device pattern", "Pull from other screen").
    #[serde(default)]
    pub reason_tag: Option<String>,
    /// Raw model ranking score / P(next target = this app) before calibration.
    pub next_probability: f64,
    /// Empirically calibrated P(next) when enough outcomes exist.
    pub calibrated_probability: Option<f64>,
    /// Value used by hysteresis/activation thresholds. Equals the calibrated
    /// probability when available; otherwise the raw estimate with
    /// `calibration_ready == false` exposed in diagnostics.
    pub activation_confidence: f64,
    /// Learned time until the switch (lognormal median), milliseconds. `None`
    /// when the active model has no temporal head — never a placeholder.
    pub expected_switch_ms: Option<f64>,
    /// One-sigma uncertainty of the learned ETA, milliseconds.
    pub eta_uncertainty_ms: Option<f64>,
    /// Empirical P(switch within 1s / 2s / 3s / 5s) from the Markov intervals.
    pub switch_within_1s: f64,
    pub switch_within_2s: f64,
    pub switch_within_3s: f64,
    pub switch_within_5s: f64,
    /// Final score used by the Dock: raw P(next) × empirical imminence.
    pub anticipation_score: f64,
    /// Which model produced this ("markov-v1", "multihop-<version>", ...).
    pub model_id: String,
    pub model_version: String,
    /// Unix timestamp (ms) when this prediction was made.
    pub predicted_at_ms: u64,
    /// Age of the prediction at publish time (ms).
    pub prediction_age_ms: u64,
}

/// Ranked list of predictions plus the currently highlighted target after
/// hysteresis. This is the payload consumed directly by the Dock UI.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FocusPredictionState {
    /// Candidate predictions, sorted by model ranking / anticipation score.
    pub predictions: Vec<FocusPrediction>,
    /// The app id currently highlighted after hysteresis, if any.
    pub highlighted_app_id: Option<String>,
    /// Highlight strength 0.0..=1.0 for the highlighted target.
    pub highlight_strength: f64,
    /// Whether the predictor has enough data to emit visible predictions.
    pub warmed_up: bool,
    /// Total focus transitions observed so far.
    pub transition_count: u64,
    /// Active prediction profile id.
    pub active_profile: String,
    /// Model that produced the current ranking.
    pub model_id: String,
    /// Whether calibrated probabilities are currently available.
    pub calibration_ready: bool,
    /// Publish timestamp (ms) — lets the UI invalidate stale frames.
    pub updated_at_ms: u64,
}

/// Per-workflow-category accuracy (Inspector breakdown).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WorkflowAccuracy {
    pub category: String,
    pub evaluated: u64,
    pub top1: f64,
    pub top3: f64,
}

/// Rolling diagnostics for the observability surface (Inspector).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct FocusPredictionDiagnostics {
    // ---- dataset / identity ----
    pub transition_count: u64,
    pub vocabulary_size: u32,
    pub active_model: String,
    pub active_model_version: String,
    pub shadow_model: String,
    pub shadow_model_version: String,
    pub shadow_status: String,
    pub shadow_reason: String,
    pub shadow_device: String,
    pub shadow_eta_enabled: bool,
    pub shadow_trained_at_ms: u64,
    pub shadow_dataset_events: u64,
    pub shadow_dataset_samples: u64,
    pub shadow_model_bytes: u64,
    pub dataset_freshness_ms: u64,

    // ---- primary model rolling metrics ----
    pub rolling_top1: f64,
    pub rolling_top3: f64,
    pub rolling_top5: f64,
    pub rolling_mrr: f64,
    pub evaluated_predictions: u64,

    // ---- shadow challengers + mandatory baselines ----
    /// Model-native app-level metrics (the checkpoint is trained on apps).
    pub shadow_top1: f64,
    pub shadow_top3: f64,
    pub shadow_top5: f64,
    pub shadow_mrr: f64,
    /// Experimental scoped/virtual logit-space metric; not a headline number.
    pub multi_hop_scoped_top1: f64,
    /// Accuracy restricted to outcomes whose app-level top probability clears
    /// the abstain threshold (raw accuracy is `shadow_top1`).
    pub shadow_selective_top1: f64,
    pub shadow_selective_top3: f64,
    /// Production ranking measured on the same resolved outcomes as the
    /// challengers (includes the MRU pulse, so it is not pure Markov).
    pub production_top1: f64,
    pub production_app_top1: f64,
    /// Fraction of truths whose application is absent from the trained vocab.
    pub shadow_unseen_app_rate: f64,
    pub multi_hop_1hop_top1: f64,
    pub multi_hop_1hop_top3: f64,
    pub baseline_previous_top1: f64,
    pub baseline_mru_top1: f64,
    pub baseline_markov_top1: f64,
    pub baseline_varorder_top1: f64,
    /// App-level baseline hits (identical events, model-native granularity).
    pub baseline_previous_app_top1: f64,
    pub baseline_mru_app_top1: f64,
    pub baseline_markov_app_top1: f64,
    pub baseline_varorder_app_top1: f64,

    // ---- live expert trust (rolling app-level accuracy) ----
    /// Trust weights over [previous-window, variable-order Markov, Multi-Hop].
    /// This is a live rolling-accuracy weighting, not the offline learned
    /// contextual gate; the V2 gate is evaluated in the research artifact.
    pub expert_weights: [f64; 3],
    /// Expert currently leading the trust weights.
    pub expert_routing: String,
    /// Normalised expected-correct contribution of each expert.
    pub expert_contribution: [f64; 3],

    // ---- learned contextual gate (shadow only) ----
    pub gate_top1: f64,
    pub gate_router_top1: f64,
    pub gate_sampled: u32,
    pub gate_return_route_share: f64,
    pub gate_weights: [f64; 3],
    pub gate_contribution: [f64; 3],
    pub gate_expert_top1: [f64; 3],

    // ---- multi-monitor Dock relocation awareness ----
    pub cross_monitor_relocations: u64,
    pub cross_monitor_prediction_hits: u64,

    // ---- local AI variant, conformal calibration, bandit & semantic fallback ----
    pub local_ai_variant: String,
    pub privacy_local_only: bool,
    pub conformal_threshold: f64,
    pub conformal_coverage_estimate: f64,
    pub conformal_set_size_mean: f64,
    pub bandit_top1: f64,
    pub bandit_weights: [f64; 4],
    pub bandit_best_arm: String,
    pub semantic_fallback_hits: u64,
    pub temporal_gating_active: bool,

    // ---- calibration / coverage ----
    pub brier: f64,
    pub ece: f64,
    pub calibration_samples: u32,
    pub calibration_ready: bool,
    pub coverage: f64,
    pub abstention: f64,

    // ---- highlight + automatic focus observability ----
    pub anticipation_lead_ms_median: f64,
    pub anticipation_lead_ms_p95: f64,
    pub highlights_emitted: u64,
    pub false_highlights: u64,
    pub false_highlight_rate: f64,
    pub auto_focus_attempts: u64,
    pub false_auto_focus: u64,
    pub false_auto_focus_rate: f64,
    pub auto_focus_suspended: bool,

    // ---- graph / model / performance ----
    pub graph_nodes_mean: f64,
    pub graph_nodes_max: u32,
    pub hop_weights: [f64; 3],
    pub infer_latency_us_mean: f64,
    pub infer_latency_us_p95: f64,
    pub eta_error_median_ms: f64,
    pub eta_error_p95_ms: f64,

    // ---- breakdowns ----
    pub by_category: Vec<WorkflowAccuracy>,
    pub warmed_up: bool,
}

/// One Multi-Hop checkpoint available to the runtime.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PredictiveDockModelInfo {
    pub id: String,
    pub version: String,
    pub builtin: bool,
    pub bytes: u64,
    pub eta_head: bool,
    pub hierarchical: bool,
    pub created_at_ms: u64,
}

/// Training lifecycle (local PyTorch run; no cloud).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PredictiveDockTrainingStatus {
    pub state: String,
    pub reason: String,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub model_id: String,
    pub pid: u32,
    pub log_path: String,
    pub dataset_events: u64,
    pub dataset_samples: u64,
}

/// Offline chronological replay summary bundled with the active checkpoint.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PredictiveDockOfflineMetrics {
    pub source: String,
    pub evaluated: u64,
    pub acc1: f64,
    pub acc3: f64,
    pub acc5: f64,
    pub mrr: f64,
    pub brier: f64,
    pub ece: f64,
    pub coverage: f64,
    pub walk_forward_acc1: f64,
    pub note: String,
}

/// Full model lifecycle surface for settings + Inspector.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct PredictiveDockModelStatus {
    /// ready | unavailable | error
    pub status: String,
    pub reason: String,
    pub active_id: String,
    pub active_version: String,
    pub active_source: String,
    pub device: String,
    pub eta_head: bool,
    pub model_bytes: u64,
    pub trained_at_ms: u64,
    pub dataset_events: u64,
    pub dataset_samples: u64,
    pub previous_id: Option<String>,
    pub models: Vec<PredictiveDockModelInfo>,
    pub training: Option<PredictiveDockTrainingStatus>,
    pub offline: Option<PredictiveDockOfflineMetrics>,
}

/// Whether local training can start, with an explicit reason when it cannot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PredictiveDockTrainingEnvironment {
    pub available: bool,
    pub reason: String,
}
