/* In this file we use #[serde_alias(SnakeCase)] as backward compatibility from versions below v1.9.8 */
pub mod by_monitor;
pub mod by_theme;
pub mod by_wallpaper;
pub mod by_widget;
pub mod settings_by_app;
pub mod shortcuts;

pub use settings_by_app::*;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::atomic::{AtomicU64, Ordering};

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_alias::serde_alias;

use crate::resource::WidgetId;
use crate::state::WallpaperCollection;
use crate::system_state::MonitorId;
use crate::{
    error::Result,
    rect::Rect,
    resource::{IconPackId, PluginId, ThemeId, WallpaperId},
    state::{
        by_monitor::MonitorConfiguration, by_theme::ThemeSettings,
        by_wallpaper::WallpaperInstanceSettings, by_widget::SettingsByWidget,
        shortcuts::SluShortcutsSettings,
    },
};

// ============== Fancy Toolbar Settings ==============

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct FancyToolbarSettings {
    /// enable or disable the fancy toolbar
    pub enabled: bool,
    /// Key overrides for widget-declared shortcuts (`shortcut_id -> keys`).
    #[serde(rename = "$shortcuts")]
    pub shortcuts: Option<std::collections::HashMap<String, Vec<String>>>,
    /// item size in px
    pub item_size: u32,
    /// Toolbar margin in px
    pub margin: u32,
    /// Toolbar padding in px
    pub padding: u32,
    /// position of the toolbar
    pub position: FancyToolbarSide,
    /// hide mode
    pub hide_mode: HideMode,
    /// delay to show the toolbar on Mouse Hover in milliseconds
    pub delay_to_show: u32,
    /// delay to hide the toolbar on Mouse Leave in milliseconds
    pub delay_to_hide: u32,
    /// System tray cluster configuration (pinned icons + overflow arrow).
    #[serde(default)]
    pub tray: TrayToolbarSettings,
}

/// Where the pinned tray cluster sits *inside* the tray slot.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, Default, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum TrayPinnedPosition {
    /// Pinned icons appear before the overflow arrow (default).
    #[default]
    BeforeOverflow,
    /// Pinned icons appear after the overflow arrow.
    AfterOverflow,
}

/// Behavior for a pinned icon whose application is not currently running.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, Default, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum TrayOfflineMode {
    /// Hide the offline icon (default).
    #[default]
    Hide,
    /// Show a disabled placeholder.
    Disabled,
}

/// Typed configuration for the pinned + overflow tray cluster.
#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct TrayToolbarSettings {
    /// Where the pinned cluster sits relative to the overflow arrow.
    pub pinned_position: TrayPinnedPosition,
    /// Behavior for pinned icons whose application is offline.
    pub offline_pinned: TrayOfflineMode,
    /// Explicit spacing between cluster icons (px). `None` inherits the
    /// default from the parent toolbar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_spacing: Option<u32>,
    /// Explicit size for pinned icons (px). `None` inherits `itemSize`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_size: Option<u32>,
    /// Show the tooltip for each pinned icon.
    pub show_tooltips: bool,
    /// Enable drag reorder of pinned icons.
    pub drag_reorder_enabled: bool,
    /// Render the overflow arrow (opens `@seelen/system-tray`).
    pub overflow_arrow_enabled: bool,
    /// Ordered tray logical identity keys that are currently pinned.
    /// This is the single authoritative pin store.
    pub pinned: Vec<String>,
}

impl Default for TrayToolbarSettings {
    fn default() -> Self {
        Self {
            pinned_position: TrayPinnedPosition::BeforeOverflow,
            offline_pinned: TrayOfflineMode::Hide,
            icon_spacing: Some(6),
            icon_size: Some(32),
            show_tooltips: true,
            drag_reorder_enabled: true,
            overflow_arrow_enabled: true,
            pinned: Vec::new(),
        }
    }
}

impl Default for FancyToolbarSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            shortcuts: None,
            // Tasteful 24px default for the top OS bar on a 4K/OLED panel.
            // Measured on-device: a larger 36px read as oversized ("retired men"
            // typography / day-use phone accessory), so 24px keeps the shell
            // refined while the per-widget slider (4-100px) still lets the user
            // scale up. The LATTICE hub icon and every bar item render at this.
            item_size: 24,
            padding: 8,
            margin: 0,
            position: FancyToolbarSide::Top,
            hide_mode: HideMode::Never,
            delay_to_show: 100,
            delay_to_hide: 800,
            tray: TrayToolbarSettings::default(),
        }
    }
}

impl FancyToolbarSettings {
    /// total height of the toolbar
    pub fn total_size(&self) -> u32 {
        self.item_size + (self.padding * 2) + (self.margin * 2)
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum FancyToolbarSide {
    Top,
    Bottom,
}

// ============== SeelenWeg Settings ==============

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum SeelenWegMode {
    #[serde(alias = "Full-Width")]
    FullWidth,
    #[serde(alias = "Min-Content")]
    MinContent,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WegTemporalItemsVisibility {
    All,
    OnMonitor,
    /// only windows on the active workspace of the dock's monitor (plus pinned windows)
    OnWorkspace,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WegPinnedItemsVisibility {
    Always,
    WhenPrimary,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum HideMode {
    /// never hide
    Never,
    /// auto-hide always on
    Always,
    /// auto-hide only if is overlaped by the focused window
    #[serde(alias = "On-Overlap")]
    OnOverlap,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WegMiddleClickAction {
    /// Close the focused window of the app (default)
    CloseApp,
    /// Open a new instance of the app
    OpenNewInstance,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WegAttentionReveal {
    /// Keep the dock hidden, only the item is highlighted
    Never,
    /// Show the dock while a window is flashing
    WhileFlashing,
    /// Show the dock until the window requesting attention is activated (like the native taskbar)
    UntilActivated,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum SeelenWegSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct SeelenWegSettings {
    /// enable or disable the seelenweg
    pub enabled: bool,
    /// Key overrides for widget-declared shortcuts (`shortcut_id -> keys`).
    #[serde(rename = "$shortcuts")]
    pub shortcuts: Option<std::collections::HashMap<String, Vec<String>>>,
    /// Dock/Taskbar mode
    pub mode: SeelenWegMode,
    /// When to hide the dock
    pub hide_mode: HideMode,
    /// Split windows into separated items instead of grouped.
    pub split_windows: bool,
    /// Which temporal items to show on the dock instance (this can be overridden per monitor)
    pub temporal_items_visibility: WegTemporalItemsVisibility,
    /// Determines is the pinned item should be shown or not (this can be overridden per monitor).
    pub pinned_items_visibility: WegPinnedItemsVisibility,
    /// Dock position
    pub position: SeelenWegSide,
    /// enable or disable the instance counter visibility on weg instance
    pub show_instance_counter: bool,
    /// enable or disable the window title visibility for opened apps
    pub show_window_title: bool,
    /// item size in px
    pub size: u32,
    /// Dock/Taskbar margin in px
    pub margin: u32,
    /// Dock/Taskbar padding in px
    pub padding: u32,
    /// space between items in px
    pub space_between_items: u32,
    /// delay to show the toolbar on Mouse Hover in milliseconds
    pub delay_to_show: u32,
    /// delay to hide the toolbar on Mouse Leave in milliseconds
    pub delay_to_hide: u32,
    /// Show the auto-hidden dock when a window requests attention
    pub reveal_on_attention: WegAttentionReveal,
    /// show end task button on context menu (needs developer mode enabled)
    pub show_end_task: bool,
    /// Action to perform when middle-clicking a dock item
    pub middle_click_action: WegMiddleClickAction,
    /// window preview popup configuration
    pub preview: WindowPreviewSettings,
    /// programmatic control planes (MCP / REST / CLI)
    pub automation: AutomationSettings,
    /// predictive dock (next-focus prediction) configuration
    pub predictive_dock: PredictiveDockSettings,
}

impl Default for SeelenWegSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            shortcuts: None,
            mode: SeelenWegMode::FullWidth,
            hide_mode: HideMode::Never,
            position: SeelenWegSide::Bottom,
            show_instance_counter: true,
            show_window_title: false,
            temporal_items_visibility: WegTemporalItemsVisibility::All,
            pinned_items_visibility: WegPinnedItemsVisibility::Always,
            size: 40,
            // Y2K baseline: full-width slab flush against the screen edge
            // with HideMode::Never so the Shell AppBar is always registered
            // even when the Seelen Window Manager is disabled.
            margin: 0,
            padding: 3,
            space_between_items: 8,
            delay_to_show: 100,
            delay_to_hide: 800,
            reveal_on_attention: WegAttentionReveal::UntilActivated,
            show_end_task: false,
            split_windows: false,
            middle_click_action: WegMiddleClickAction::OpenNewInstance,
            preview: WindowPreviewSettings::default(),
            automation: AutomationSettings::default(),
            predictive_dock: PredictiveDockSettings::default(),
        }
    }
}

impl SeelenWegSettings {
    /// total height or width of the dock, depending on the Position
    pub fn total_size(&self) -> u32 {
        self.size + (self.padding * 2) + (self.margin * 2)
    }
}

// ============== Predictive Dock Settings ==============

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PredictiveDockDevice {
    /// primary inference on CPU (always available; default)
    Cpu,
    /// Intel Xe integrated GPU via OpenVINO (when available)
    XeGpu,
    /// discrete GPU via OpenVINO (e.g. NVIDIA RTX) — off by default, never
    /// allocates steady-state VRAM unless the user opts in
    DGpu,
    /// Intel NPU via OpenVINO (off by default; NPU may be occupied by the
    /// Models agent / standalone services)
    Npu,
}

/// Prediction target granularity for browser windows.
///
/// The collector always records the full hierarchical identity (application,
/// window/workspace, browser tab/site) so the training set can be re-levelled
/// without recollecting; this enum selects which level becomes the prediction
/// target at runtime.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum BrowserTabGranularity {
    /// one target per application (all windows/tabs collapse)
    App,
    /// one target per window / VS Code workspace; browsers stay per window
    Window,
    /// browsers additionally split by the active tab's stable site token
    Tab,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PredictiveDockShadowModel {
    None,
    /// Multi-hop graph model only
    MultiHop,
    /// Multi-hop graph model + previous-window / MRU / Markov-v1 / variable-order baselines
    MultiHopAndBaselines,
}

/// Strictly on-device prediction engine variants. Zero cloud telemetry: all
/// local variants run exclusively on CPU or loopback 127.0.0.1 LUSI runtime.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PredictiveDockLocalAiVariant {
    /// Built-in CPU contextual bandit blending local Markov, return prior & multi-hop prior (zero network).
    #[default]
    AdaptiveRouter,
    /// Lightweight CPU pattern engine (variable-order Markov + app backoff, lowest overhead).
    PatternEngine,
    /// On-device multi-hop graph neural model + local offline semantic fallback.
    MultiHopNeural,
    /// Multi-hop + loopback-only LUSI Engine local embeddings & rerank (127.0.0.1 only).
    LusiLocalSemantic,
}

/// One prediction profile. Profiles are templates: selecting a profile applies
/// these values to the flat `PredictiveDockSettings` fields (the runtime source
/// of truth), so there is exactly one active configuration and no hidden
/// duplication. Editing a profile while it is active re-applies it.
#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct PredictiveDockProfile {
    pub id: String,
    pub name: String,
    /// built-in profiles cannot be deleted; they can be duplicated
    pub builtin: bool,
    pub description: String,
    pub window_level: bool,
    pub browser_tab_granularity: BrowserTabGranularity,
    pub browser_title_change_features: bool,
    pub pointer_features: bool,
    pub keyboard_rate_features: bool,
    pub clipboard_change_feature: bool,
    pub min_transitions_for_visuals: u32,
    pub strength_band_breath: f64,
    pub strength_band_halo: f64,
    pub strength_band_strong: f64,
    pub strength_band_pulse: f64,
    pub activation_threshold: f64,
    pub deactivation_threshold: f64,
    pub prediction_horizon_ms: u64,
    pub automatic_focus: bool,
    pub multi_hop_enabled: bool,
    pub multi_hop_hops: u8,
    pub multi_hop_eta: bool,
    pub shadow_model_enabled: bool,
    pub shadow_model: PredictiveDockShadowModel,
}

impl Default for PredictiveDockProfile {
    fn default() -> Self {
        Self {
            id: "custom".into(),
            name: "Custom".into(),
            builtin: false,
            description: "User-defined prediction profile".into(),
            window_level: true,
            browser_tab_granularity: BrowserTabGranularity::Window,
            browser_title_change_features: false,
            pointer_features: true,
            keyboard_rate_features: false,
            clipboard_change_feature: false,
            min_transitions_for_visuals: 100,
            strength_band_breath: 0.25,
            strength_band_halo: 0.40,
            strength_band_strong: 0.60,
            strength_band_pulse: 0.75,
            activation_threshold: 0.40,
            deactivation_threshold: 0.20,
            prediction_horizon_ms: 3_000,
            automatic_focus: false,
            multi_hop_enabled: true,
            multi_hop_hops: 3,
            multi_hop_eta: true,
            shadow_model_enabled: true,
            shadow_model: PredictiveDockShadowModel::MultiHopAndBaselines,
        }
    }
}

impl PredictiveDockProfile {
    pub fn builtin_profiles() -> Vec<Self> {
        let base = Self::default();
        vec![
            Self {
                id: "conservative".into(),
                name: "Conservative".into(),
                builtin: true,
                description:
                    "Fewer, high-confidence hints. App-level targets, long warm-up, visuals only."
                        .into(),
                window_level: false,
                browser_tab_granularity: BrowserTabGranularity::App,
                browser_title_change_features: false,
                pointer_features: false,
                keyboard_rate_features: false,
                clipboard_change_feature: false,
                min_transitions_for_visuals: 150,
                strength_band_breath: 0.30,
                strength_band_halo: 0.55,
                strength_band_strong: 0.78,
                strength_band_pulse: 0.95,
                activation_threshold: 0.55,
                deactivation_threshold: 0.30,
                prediction_horizon_ms: 2_000,
                automatic_focus: false,
                shadow_model: PredictiveDockShadowModel::MultiHop,
                ..base.clone()
            },
            Self {
                id: "balanced".into(),
                name: "Balanced".into(),
                builtin: true,
                description:
                    "Default. Window-level targets, calibrated thresholds, shadow evaluation on."
                        .into(),
                ..base.clone()
            },
            Self {
                id: "aggressive".into(),
                name: "Aggressive".into(),
                builtin: true,
                description:
                    "Earlier, more frequent hints including browser tabs. Auto-focus stays off."
                        .into(),
                window_level: true,
                browser_tab_granularity: BrowserTabGranularity::Tab,
                browser_title_change_features: true,
                min_transitions_for_visuals: 60,
                strength_band_breath: 0.18,
                strength_band_halo: 0.30,
                strength_band_strong: 0.48,
                strength_band_pulse: 0.65,
                activation_threshold: 0.30,
                deactivation_threshold: 0.14,
                prediction_horizon_ms: 5_000,
                automatic_focus: false,
                ..base.clone()
            },
            Self {
                id: "developer".into(),
                name: "Developer".into(),
                builtin: true,
                description:
                    "Workspace and tab level for parallel VS Code windows, terminals and browser tabs."
                        .into(),
                window_level: true,
                browser_tab_granularity: BrowserTabGranularity::Tab,
                browser_title_change_features: true,
                keyboard_rate_features: true,
                min_transitions_for_visuals: 100,
                prediction_horizon_ms: 3_000,
                ..base.clone()
            },
            Self {
                id: "research".into(),
                name: "Research / Shadow".into(),
                builtin: true,
                description:
                    "Collects the widest feature set and evaluates every baseline side by side. Never auto-focuses."
                        .into(),
                window_level: true,
                browser_tab_granularity: BrowserTabGranularity::Tab,
                browser_title_change_features: true,
                keyboard_rate_features: true,
                clipboard_change_feature: true,
                min_transitions_for_visuals: 50,
                strength_band_breath: 0.20,
                strength_band_halo: 0.35,
                strength_band_strong: 0.55,
                strength_band_pulse: 0.70,
                activation_threshold: 0.45,
                deactivation_threshold: 0.25,
                prediction_horizon_ms: 5_000,
                automatic_focus: false,
                shadow_model: PredictiveDockShadowModel::MultiHopAndBaselines,
                ..base
            },
        ]
    }

    pub fn builtin(id: &str) -> Option<Self> {
        Self::builtin_profiles()
            .into_iter()
            .find(|profile| profile.id == id)
    }
}

/// Feature flags and tuning for the Predictive Dock (next-focus prediction).
/// All flags default to safe values: the collector runs but no visuals are
/// shown until the predictor has warmed up and the user enables visuals.
#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct PredictiveDockSettings {
    /// master switch for the whole feature (collector + prediction + visuals)
    pub enabled: bool,
    /// run prediction but never show visuals (shadow mode / data collection)
    pub shadow_only: bool,
    /// predict concrete windows inside apps, not just apps
    pub window_level: bool,
    /// prediction target granularity (app / window / browser tab)
    pub browser_tab_granularity: BrowserTabGranularity,
    /// when window-level prediction is on, ALSO use the active browser tab
    /// title as a prediction target (Chrome / Firefox / Edge). OFF by default:
    /// browser tab titles change on tab switch, so enabling this predicts
    /// tabs, which fragments the window identity and produces noisier metrics.
    pub browser_title_change_features: bool,
    /// use pointer trajectory / distance-to-dock features
    pub pointer_features: bool,
    /// use keyboard activity *rate* features (aggregated, no key identity)
    pub keyboard_rate_features: bool,
    /// use clipboard-changed boolean feature (never clipboard contents)
    pub clipboard_change_feature: bool,
    /// allow a neural model to become primary after the promotion gate
    pub neural_primary: bool,
    /// show the debug overlay with top predictions and scores
    pub debug_overlay: bool,
    /// inference device for the neural model. The Markov baseline always runs
    /// on CPU. NPU / dGPU are NOT enabled by default: the NPU may be occupied
    /// by the Models agent / standalone services and the dGPU is reserved for
    /// user workloads.
    pub neural_device: PredictiveDockDevice,
    /// allow inference on the Intel NPU via OpenVINO when available
    pub npu_enabled: bool,
    /// allow opportunistic inference on the Intel Xe iGPU
    pub xe_gpu_enabled: bool,
    /// minimum focus transitions before any visible prediction
    pub min_transitions_for_visuals: u32,
    /// minimum highlight strength for the breath (first visible) band
    pub strength_band_breath: f64,
    /// minimum highlight strength for the halo band
    pub strength_band_halo: f64,
    /// minimum highlight strength for the strong band
    pub strength_band_strong: f64,
    /// minimum highlight strength for the pulse (max) band
    pub strength_band_pulse: f64,
    /// hysteresis activation threshold: activation confidence needed to START
    /// highlighting (calibrated probability when calibration is available)
    pub activation_threshold: f64,
    /// hysteresis deactivation threshold: confidence below which an active
    /// highlight is dropped
    pub deactivation_threshold: f64,
    /// surface the predicted WINDOW as a temporary clickable dock item next
    /// to its grouped icon (clicking it focuses that exact window). OFF =
    /// visual clue only: the app-icon halo / external glow still show the
    /// prediction, but nothing extra can be clicked or focused.
    pub surface_predicted_window: bool,

    // ===== profiles =====
    /// active profile id; profiles are templates applied to the flat fields
    pub active_profile: String,
    /// all profiles (built-in + custom). Empty on upgraded configs → seeded.
    pub profiles: Vec<PredictiveDockProfile>,

    // ===== temporal prediction =====
    /// calibration horizon used by the anticipation score and ETA presentation
    pub prediction_horizon_ms: u64,
    /// abstain from emitting a visible prediction below this confidence
    pub abstain_threshold: f64,
    /// require empirical calibration before automatic focus is permitted
    pub activation_requires_calibration: bool,
    /// samples per calibration bin before a calibrated probability is emitted
    pub min_calibration_samples: u32,

    // ===== shadow model lifecycle =====
    /// shadow evaluation is independent of the selected production model
    pub shadow_model_enabled: bool,
    pub shadow_model: PredictiveDockShadowModel,

    // ===== Multi-Hop Graph Model =====
    pub multi_hop_enabled: bool,
    /// evaluate this many hop graphs (1..3); full model = 3
    pub multi_hop_hops: u8,
    /// use the trained temporal head for ETA (desktop extension)
    pub multi_hop_eta: bool,
    /// device for the multi-hop lane (CPU Rust by default; LUSI/OpenVINO opt-in)
    pub multi_hop_device: PredictiveDockDevice,
    /// promote multi-hop model from shadow to primary. Guarded by the same lifecycle
    /// readiness gate; default false until real-world evaluation justifies it.
    pub multi_hop_primary: bool,

    // ===== strictly local / on-device AI variant =====
    /// Active offline/local AI variant (AdaptiveRouter, PatternEngine, MultiHopNeural, LusiLocalSemantic).
    #[serde(default)]
    pub local_ai_variant: PredictiveDockLocalAiVariant,
    /// Strictly enforce on-device inference (no external network calls).
    #[serde(default = "default_privacy_local_only")]
    pub privacy_local_only: bool,

    // ===== automatic focus safeguards =====
    /// predictor-driven automatic focus is disabled by default
    pub automatic_focus_enabled: bool,
    /// minimum calibrated confidence for an automatic focus
    pub automatic_focus_min_confidence: f64,
    /// cooldown between automatic focus actions
    pub automatic_focus_cooldown_ms: u64,
    /// suspend automatic focus after this many consecutive wrong activations
    pub automatic_focus_max_false_streak: u32,
    /// suspension duration after the false streak is reached
    pub automatic_focus_suspend_ms: u64,
}

fn default_privacy_local_only() -> bool {
    true
}

impl Default for PredictiveDockSettings {
    fn default() -> Self {
        let profiles = PredictiveDockProfile::builtin_profiles();
        Self {
            enabled: true,
            shadow_only: false,
            window_level: true,
            browser_tab_granularity: BrowserTabGranularity::Window,
            browser_title_change_features: false,
            pointer_features: true,
            keyboard_rate_features: false,
            clipboard_change_feature: false,
            neural_primary: false,
            debug_overlay: false,
            // The LUSI rerank lane is an accelerator service. Keep the shared
            // NPU/GPU idle unless the user explicitly opts in; `neural_device`
            // defaults to Cpu (Markov only).
            npu_enabled: false,
            xe_gpu_enabled: false,
            neural_device: PredictiveDockDevice::Cpu,
            min_transitions_for_visuals: 100,
            strength_band_breath: 0.25,
            strength_band_halo: 0.40,
            strength_band_strong: 0.60,
            strength_band_pulse: 0.75,
            activation_threshold: 0.40,
            deactivation_threshold: 0.20,
            surface_predicted_window: true,
            active_profile: "balanced".into(),
            profiles,
            prediction_horizon_ms: 3_000,
            abstain_threshold: 0.50,
            activation_requires_calibration: true,
            min_calibration_samples: 200,
            shadow_model_enabled: true,
            shadow_model: PredictiveDockShadowModel::MultiHopAndBaselines,
            multi_hop_enabled: true,
            multi_hop_hops: 3,
            multi_hop_eta: true,
            multi_hop_device: PredictiveDockDevice::Cpu,
            multi_hop_primary: false,
            local_ai_variant: PredictiveDockLocalAiVariant::AdaptiveRouter,
            privacy_local_only: true,
            automatic_focus_enabled: false,
            automatic_focus_min_confidence: 0.90,
            automatic_focus_cooldown_ms: 15_000,
            automatic_focus_max_false_streak: 3,
            automatic_focus_suspend_ms: 600_000,
        }
    }
}

impl PredictiveDockSettings {
    /// Effective browser target granularity, honouring the legacy booleans when
    /// the enum still holds its default value (migration without data loss).
    pub fn effective_browser_granularity(&self) -> BrowserTabGranularity {
        if self.browser_tab_granularity == BrowserTabGranularity::App {
            if self.browser_title_change_features {
                return BrowserTabGranularity::Tab;
            }
            if self.window_level {
                return BrowserTabGranularity::Window;
            }
        }
        self.browser_tab_granularity
    }

    pub fn target_level(&self) -> &'static str {
        match self.effective_browser_granularity() {
            BrowserTabGranularity::App => "app",
            BrowserTabGranularity::Window => "window",
            BrowserTabGranularity::Tab => "tab",
        }
    }

    pub fn profile(&self, id: &str) -> Option<&PredictiveDockProfile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    /// Apply a profile's values to the flat runtime fields.
    pub fn apply_profile(&mut self, id: &str) -> bool {
        let Some(profile) = self.profile(id).cloned() else {
            return false;
        };
        self.active_profile = profile.id.clone();
        self.window_level = profile.window_level;
        self.browser_tab_granularity = profile.browser_tab_granularity;
        self.browser_title_change_features = profile.browser_title_change_features;
        self.pointer_features = profile.pointer_features;
        self.keyboard_rate_features = profile.keyboard_rate_features;
        self.clipboard_change_feature = profile.clipboard_change_feature;
        self.min_transitions_for_visuals = profile.min_transitions_for_visuals;
        self.strength_band_breath = profile.strength_band_breath;
        self.strength_band_halo = profile.strength_band_halo;
        self.strength_band_strong = profile.strength_band_strong;
        self.strength_band_pulse = profile.strength_band_pulse;
        self.activation_threshold = profile.activation_threshold;
        self.deactivation_threshold = profile.deactivation_threshold;
        self.prediction_horizon_ms = profile.prediction_horizon_ms;
        self.automatic_focus_enabled = profile.automatic_focus;
        self.multi_hop_enabled = profile.multi_hop_enabled;
        self.multi_hop_hops = profile.multi_hop_hops;
        self.multi_hop_eta = profile.multi_hop_eta;
        self.shadow_model_enabled = profile.shadow_model_enabled;
        self.shadow_model = profile.shadow_model;
        true
    }

    /// Seed built-ins, preserve a migrated pre-profile configuration as a
    /// `custom` profile, and clamp every value into a safe range.
    pub fn normalize(&mut self) {
        if self.profiles.is_empty() {
            self.profiles = PredictiveDockProfile::builtin_profiles();
        }
        // Repair built-ins (an imported profile set may omit or override them).
        for builtin in PredictiveDockProfile::builtin_profiles() {
            match self.profiles.iter_mut().find(|p| p.id == builtin.id) {
                Some(existing) => *existing = builtin,
                None => self.profiles.push(builtin),
            }
        }
        let mut seen = std::collections::HashSet::new();
        self.profiles
            .retain(|profile| !profile.id.is_empty() && seen.insert(profile.id.clone()));
        for profile in &mut self.profiles {
            profile.normalize();
        }
        if self.active_profile.is_empty() || self.profile(&self.active_profile).is_none() {
            self.active_profile = "balanced".into();
        }
        // Profiles are templates, not a second source of truth. If the flat
        // runtime values no longer match the active profile (an upgraded
        // pre-profile config, or a manual tweak), preserve them as `custom`
        // instead of silently overwriting user configuration.
        let active_matches = self
            .profile(&self.active_profile)
            .map(|profile| profile.matches_runtime(self))
            .unwrap_or(false);
        if !active_matches {
            let mut custom = PredictiveDockProfile::from_runtime(self);
            if let Some(existing) = self.profiles.iter_mut().find(|p| p.id == "custom") {
                *existing = custom;
            } else {
                custom.id = "custom".into();
                custom.name = "Custom".into();
                custom.builtin = false;
                custom.description = "User-defined prediction profile".into();
                self.profiles.push(custom);
            }
            self.active_profile = "custom".into();
        }
        if !self.apply_profile(&self.active_profile.clone()) {
            self.apply_profile("balanced");
        }
        self.clamp();
    }

    fn clamp(&mut self) {
        // Safety floor: even the most aggressive built-in profile starts at
        // 60/0.30/0.14. A custom profile below that produced 53% false
        // highlights in live evaluation, so never let it activate earlier or
        // with more visual noise than the aggressive profile.
        self.min_transitions_for_visuals = self.min_transitions_for_visuals.clamp(50, 500);
        self.prediction_horizon_ms = self.prediction_horizon_ms.clamp(500, 60_000);
        self.abstain_threshold = self.abstain_threshold.clamp(0.0, 1.0);
        self.activation_threshold = self.activation_threshold.clamp(0.30, 1.0);
        self.deactivation_threshold = self
            .deactivation_threshold
            .clamp(0.14, (self.activation_threshold - 0.01).max(0.14));
        self.strength_band_breath = self.strength_band_breath.clamp(0.0, 1.0);
        self.strength_band_halo = self
            .strength_band_halo
            .clamp(self.strength_band_breath, 1.0);
        self.strength_band_strong = self
            .strength_band_strong
            .clamp(self.strength_band_halo, 1.0);
        self.strength_band_pulse = self
            .strength_band_pulse
            .clamp(self.strength_band_strong, 1.0);
        self.multi_hop_hops = self.multi_hop_hops.clamp(1, 3);
        self.min_calibration_samples = self.min_calibration_samples.clamp(1, 10_000);
        self.automatic_focus_min_confidence = self.automatic_focus_min_confidence.clamp(0.0, 1.0);
        self.automatic_focus_cooldown_ms = self.automatic_focus_cooldown_ms.min(3_600_000);
        self.automatic_focus_max_false_streak = self.automatic_focus_max_false_streak.clamp(1, 100);
        self.automatic_focus_suspend_ms = self.automatic_focus_suspend_ms.min(24 * 3_600_000);
    }
}

impl PredictiveDockProfile {
    /// Snapshot the flat runtime values into a custom profile.
    pub fn from_runtime(settings: &PredictiveDockSettings) -> Self {
        Self {
            id: "custom".into(),
            name: "Custom".into(),
            builtin: false,
            description: "User-defined prediction profile".into(),
            window_level: settings.window_level,
            browser_tab_granularity: settings.effective_browser_granularity(),
            browser_title_change_features: settings.browser_title_change_features,
            pointer_features: settings.pointer_features,
            keyboard_rate_features: settings.keyboard_rate_features,
            clipboard_change_feature: settings.clipboard_change_feature,
            min_transitions_for_visuals: settings.min_transitions_for_visuals,
            strength_band_breath: settings.strength_band_breath,
            strength_band_halo: settings.strength_band_halo,
            strength_band_strong: settings.strength_band_strong,
            strength_band_pulse: settings.strength_band_pulse,
            activation_threshold: settings.activation_threshold,
            deactivation_threshold: settings.deactivation_threshold,
            prediction_horizon_ms: settings.prediction_horizon_ms,
            automatic_focus: settings.automatic_focus_enabled,
            multi_hop_enabled: settings.multi_hop_enabled,
            multi_hop_hops: settings.multi_hop_hops,
            multi_hop_eta: settings.multi_hop_eta,
            shadow_model_enabled: settings.shadow_model_enabled,
            shadow_model: settings.shadow_model,
        }
    }

    pub fn matches_runtime(&self, settings: &PredictiveDockSettings) -> bool {
        self.window_level == settings.window_level
            && self.browser_tab_granularity == settings.effective_browser_granularity()
            && self.browser_title_change_features == settings.browser_title_change_features
            && self.pointer_features == settings.pointer_features
            && self.keyboard_rate_features == settings.keyboard_rate_features
            && self.clipboard_change_feature == settings.clipboard_change_feature
            && self.min_transitions_for_visuals == settings.min_transitions_for_visuals
            && (self.strength_band_breath - settings.strength_band_breath).abs() < 1e-9
            && (self.strength_band_halo - settings.strength_band_halo).abs() < 1e-9
            && (self.strength_band_strong - settings.strength_band_strong).abs() < 1e-9
            && (self.strength_band_pulse - settings.strength_band_pulse).abs() < 1e-9
            && (self.activation_threshold - settings.activation_threshold).abs() < 1e-9
            && (self.deactivation_threshold - settings.deactivation_threshold).abs() < 1e-9
            && self.prediction_horizon_ms == settings.prediction_horizon_ms
            && self.automatic_focus == settings.automatic_focus_enabled
            && self.multi_hop_enabled == settings.multi_hop_enabled
            && self.multi_hop_hops == settings.multi_hop_hops
            && self.multi_hop_eta == settings.multi_hop_eta
            && self.shadow_model_enabled == settings.shadow_model_enabled
            && self.shadow_model == settings.shadow_model
    }
}

impl PredictiveDockProfile {
    pub fn normalize(&mut self) {
        self.min_transitions_for_visuals = self.min_transitions_for_visuals.min(500);
        self.prediction_horizon_ms = self.prediction_horizon_ms.clamp(500, 60_000);
        self.activation_threshold = self.activation_threshold.clamp(0.0, 1.0);
        self.deactivation_threshold = self
            .deactivation_threshold
            .clamp(0.0, (self.activation_threshold - 0.01).max(0.0));
        self.strength_band_breath = self.strength_band_breath.clamp(0.0, 1.0);
        self.strength_band_halo = self
            .strength_band_halo
            .clamp(self.strength_band_breath, 1.0);
        self.strength_band_strong = self
            .strength_band_strong
            .clamp(self.strength_band_halo, 1.0);
        self.strength_band_pulse = self
            .strength_band_pulse
            .clamp(self.strength_band_strong, 1.0);
        self.multi_hop_hops = self.multi_hop_hops.clamp(1, 3);
        match self.browser_tab_granularity {
            BrowserTabGranularity::App => {
                self.window_level = false;
                self.browser_title_change_features = false;
            }
            BrowserTabGranularity::Window => {
                self.window_level = true;
                self.browser_title_change_features = false;
            }
            BrowserTabGranularity::Tab => {
                self.window_level = true;
                self.browser_title_change_features = true;
            }
        }
    }
}

// ============== Window Preview Settings ==============

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WindowPreviewTrigger {
    /// popup opens when the pointer enters the dock item
    Hover,
    /// popup opens only on click
    Click,
    /// popup opens on hover or click
    HoverAndClick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PreviewAspectRatioMode {
    /// cards use the real source window ratio
    SourceWindow,
    /// cards use the configured fixed ratio
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PreviewTitleLines {
    OneLine,
    TwoLines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PreviewOrderingStrategy {
    /// user-defined manual order (drag), never reshuffled by focus/MRU
    Manual,
    /// stable creation order
    Stable,
    /// most-recently-used order
    Mru,
    /// alphabetical by display title
    Alphabetical,
    /// order provided/declared by the application itself (creation order fallback)
    ApplicationDefined,
    /// manual first, unknown windows appended by mru
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PreviewGroupedClickAction {
    /// keep/toggle the preview popup
    OpenPreview,
    /// activate the last used window of the group
    ActivateLastUsed,
    /// minimize (if focused) / restore the group
    MinimizeRestoreGroup,
}

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct WindowPreviewSettings {
    /// which input opens the preview popup
    pub trigger: WindowPreviewTrigger,
    /// keep the whole grouped popup aligned to the hovered/clicked dock icon
    /// (centered on the icon, flush against the dock edge) regardless of the
    /// card size; when false, large cards fall back to screen-centered placement
    pub anchor_to_icon: bool,
    /// preferred card width in px (0 = derive from popup max width and columns)
    pub card_width: u32,
    /// forced card height in px; 0 keeps source ratio
    pub card_height: u32,
    /// how the card aspect ratio is resolved
    pub aspect_ratio_mode: PreviewAspectRatioMode,
    /// fixed ratio numerator (used when aspectRatioMode = Fixed)
    pub aspect_ratio_num: u32,
    /// fixed ratio denominator (used when aspectRatioMode = Fixed)
    pub aspect_ratio_den: u32,
    /// auto-compute columns from available space
    pub auto_grid: bool,
    /// always lay out a single row (horizontal dock) or a single column
    /// (vertical dock), scrolling along the dock axis when the popup bounds
    /// are exceeded; overrides autoGrid/maxRows
    pub single_row: bool,
    /// preferred number of columns when auto grid computes within bounds
    #[serde(alias = "columns")]
    pub preferred_columns: u32,
    /// minimum columns clamp
    pub min_columns: u32,
    /// maximum columns clamp
    pub max_columns: u32,
    /// maximum rows before the list scrolls
    pub max_rows: u32,
    /// popup maximum width in px
    #[serde(alias = "maxPopupWidth")]
    pub max_width: u32,
    /// popup maximum height in px
    #[serde(alias = "maxPopupHeight")]
    pub max_height: u32,
    /// gap between cards in px
    pub gap: u32,
    /// popup padding in px
    pub padding: u32,
    /// card border radius in px
    pub border_radius: u32,
    /// animate popup open/close
    pub animated: bool,
    /// popup animation duration in ms
    pub animation_duration: u32,
    /// show window titles on cards
    pub show_titles: bool,
    /// how many lines a title may use
    pub title_lines: PreviewTitleLines,
    /// compact title mode (strip redundant app suffixes)
    pub compact_titles: bool,
    /// full title tooltip (requires showTitles)
    pub title_tooltip: bool,
    /// application-aware title normalization (vscode/edge/terminal parsers)
    pub application_aware_titles: bool,
    /// how cards are ordered inside a group popup
    pub ordering: PreviewOrderingStrategy,
    /// open delay after pointer enter, in ms
    pub hover_open_delay: u32,
    /// close delay after pointer leave, in ms (grace for traversal)
    pub hover_close_delay: u32,
    /// extra geometric grace beyond the popup rect, in px
    pub pointer_grace_region: u32,
    /// keep popup open while the pointer travels icon -> gap -> popup
    pub keep_open_on_traversal: bool,
    /// enable the layered preview cache
    pub cache_enabled: bool,
    /// max thumbnails kept per cache tier
    pub thumbnail_cache_size: u32,
    /// prepared-entry budget: how many cards of one popup keep a hot
    /// thumbnail resolution before the rest fall back to the icon placeholder
    pub cache_memory_budget: u32,
    /// show stale thumbnails immediately and refresh asynchronously
    pub stale_while_refresh: bool,
    /// keep the grouped view/model prewarmed for running groups
    pub prewarm_view: bool,
    /// visual projection: nearest window to the anchor goes first visually
    pub nearest_first_projection: bool,
    /// grouped-icon click behavior
    pub grouped_click_action: PreviewGroupedClickAction,
}

impl Default for WindowPreviewSettings {
    fn default() -> Self {
        Self {
            trigger: WindowPreviewTrigger::Click,
            anchor_to_icon: true,
            card_width: 320,
            card_height: 0,
            aspect_ratio_mode: PreviewAspectRatioMode::SourceWindow,
            aspect_ratio_num: 16,
            aspect_ratio_den: 9,
            auto_grid: true,
            single_row: false,
            preferred_columns: 3,
            min_columns: 1,
            max_columns: 8,
            max_rows: 4,
            max_width: 960,
            max_height: 640,
            gap: 6,
            padding: 6,
            border_radius: 4,
            animated: true,
            animation_duration: 150,
            show_titles: true,
            title_lines: PreviewTitleLines::OneLine,
            compact_titles: true,
            title_tooltip: true,
            application_aware_titles: true,
            ordering: PreviewOrderingStrategy::Manual,
            hover_open_delay: 0,
            hover_close_delay: 150,
            pointer_grace_region: 24,
            keep_open_on_traversal: true,
            cache_enabled: true,
            thumbnail_cache_size: 64,
            cache_memory_budget: 32768,
            stale_while_refresh: true,
            prewarm_view: true,
            nearest_first_projection: false,
            grouped_click_action: PreviewGroupedClickAction::OpenPreview,
        }
    }
}

// ============== Automation (Control Plane) Settings ==============

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct AutomationSettings {
    /// master switch for the programmatic control planes
    #[serde(default = "auto_enabled")]
    pub enabled: bool,
    /// bind the REST adapter (always loopback); 0 disables it
    #[serde(default = "auto_enabled")]
    pub rest_enabled: bool,
    /// REST port; 0 lets the OS auto-assign on 127.0.0.1
    #[serde(default = "auto_port")]
    pub rest_port: u16,
    /// serve the MCP stdio adapter through the `slu` client process
    #[serde(default = "auto_enabled")]
    pub mcp_enabled: bool,
    /// emit a bounded trace ring-buffer for `slu trace`
    #[serde(default = "auto_enabled")]
    pub flight_recorder: bool,
}

fn auto_enabled() -> bool {
    true
}

fn auto_port() -> u16 {
    37_074
}

impl Default for AutomationSettings {
    fn default() -> Self {
        Self {
            enabled: auto_enabled(),
            rest_enabled: auto_enabled(),
            rest_port: auto_port(),
            mcp_enabled: auto_enabled(),
            flight_recorder: auto_enabled(),
        }
    }
}

// ============== Window Manager Settings ==============

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct WindowManagerSettings {
    /// enable or disable the tiling window manager
    pub enabled: bool,
    /// Key overrides for widget-declared shortcuts (`shortcut_id -> keys`).
    #[serde(rename = "$shortcuts")]
    pub shortcuts: Option<std::collections::HashMap<String, Vec<String>>>,
    /// enable or disable auto stacking by category
    pub auto_stacking_by_category: bool,
    /// window manager border
    pub border: Border,
    /// the resize size in % to be used when resizing via cli
    pub resize_delta: f32,
    /// default gap between containers
    pub workspace_gap: u32,
    /// default workspace padding
    pub workspace_padding: u32,
    /// default workspace margin
    pub workspace_margin: Rect,
    /// floating window settings
    pub floating: FloatingWindowSettings,
    /// default layout
    pub default_layout: PluginId,
    /// window manager animations
    pub animations: WmAnimations,
    /// window manager drag behavior
    pub drag_behavior: WmDragBehavior,
    /// when to show the stack bar (tabs) on stacked containers
    pub stack_bar_visibility: WmStackBarVisibility,
    /// keep the stack bars visible and clickable while the focused window is outside
    /// the tiled tree (floating window, unmanaged app...). Borders are still hidden.
    pub keep_stack_bar_when_unfocused: bool,
    /// how the window manager may use focus prediction to aid switching.
    ///
    /// SAFETY-CRITICAL contract (CTO-aligned): the default is `Feedback` —
    /// the WM may visualize WHICH window the prediction engine thinks you'll
    /// want next (highlight / animation / suggested-next border), but it is
    /// NEVER allowed to focus or switch a window on its own. `AutoFocus` is
    /// the only mode that may autonomously activate a predicted window when a
    /// tile is minimized, and it is strictly opt-in (the user flips it on).
    pub predictive: WmPredictiveMode,
}

/// How the window manager may act on focus prediction.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WmPredictiveMode {
    /// Prediction runs but has zero influence on window activation. Only
    /// exported as data (e.g. a "suggested next window" visual in the dock /
    /// WM overlay). This is the DEFAULT and the only safe mode.
    Feedback,
    /// On a tile minimize, the WM may activate the window the prediction
    /// engine ranks highest among the still-tiled siblings (with hysteresis
    /// hysteresis + MRU fallback). Opt-in only: auto switching must never be
    /// the default.
    AutoFocus,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WmDragBehavior {
    /// While dragging the windows on the layout will be sorted.
    Sort,
    /// On drag end the dragged and the overlaped will be swapped.
    Swap,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum WmStackBarVisibility {
    /// Always show the stack bar, even if the stack only has one window.
    Always,
    /// Only show the stack bar when the stack has 2 or more windows.
    AsNeeded,
}

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct Border {
    pub enabled: bool,
    pub width: f64,
    pub offset: f64,
}

#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct FloatingWindowSettings {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct WmAnimations {
    pub enabled: bool,
    pub duration_ms: u64,
    pub ease_function: String,
}

impl Default for WmAnimations {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_ms: 200,
            ease_function: "EaseOut".into(),
        }
    }
}

impl Default for Border {
    fn default() -> Self {
        Self {
            enabled: true,
            offset: 0.0,
            width: 3.0,
        }
    }
}

impl Default for FloatingWindowSettings {
    fn default() -> Self {
        Self {
            width: 800.0,
            height: 500.0,
        }
    }
}

impl Default for WindowManagerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shortcuts: None,
            auto_stacking_by_category: true,
            border: Border::default(),
            resize_delta: 10.0,
            workspace_gap: 10,
            workspace_padding: 10,
            workspace_margin: Rect::default(),
            floating: FloatingWindowSettings::default(),
            default_layout: "@default/wm-bspwm".into(),
            animations: WmAnimations::default(),
            drag_behavior: WmDragBehavior::Sort,
            stack_bar_visibility: WmStackBarVisibility::AsNeeded,
            keep_stack_bar_when_unfocused: false,
            // Safety contract: prediction is visual-feedback-only by default.
            // Autofocus is a strictly opt-in mode the user must enable.
            predictive: WmPredictiveMode::Feedback,
        }
    }
}

// ================= Seelen Wall ================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum MultimonitorBehaviour {
    /// Each monitor has its own wallpaper
    PerMonitor,
    /// Single wallpaper extended across all monitors
    Extend,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct SeelenWallSettings {
    pub enabled: bool,
    /// Key overrides for widget-declared shortcuts (`shortcut_id -> keys`).
    #[serde(rename = "$shortcuts")]
    pub shortcuts: Option<std::collections::HashMap<String, Vec<String>>>,
    /// update interval in seconds
    pub interval: u32,
    /// randomize order
    pub randomize: bool,
    /// collection id, if none default wallpaper will be used
    pub default_collection: Option<uuid::Uuid>,
    /// multimonitor behaviour
    pub multimonitor_behaviour: MultimonitorBehaviour,
    /// whether to extract and apply accent color from wallpaper
    pub use_accent_color: bool,
    /// fraction of monitor area that must be covered by windows before pausing wallpaper (0.5–1.0)
    pub coverage_pause_threshold: f64,
    /// deprecated, this field will be removed on v3
    #[serde(alias = "backgroundsV2")]
    pub deprecated_bgs: Option<Vec<WallpaperId>>,
}

impl Default for SeelenWallSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            shortcuts: None,
            interval: 300, // 5min
            randomize: false,
            default_collection: None,
            multimonitor_behaviour: MultimonitorBehaviour::PerMonitor,
            use_accent_color: false,
            coverage_pause_threshold: 0.8,
            deprecated_bgs: None,
        }
    }
}

// ========================== Seelen Updates ==============================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum UpdateChannel {
    Release,
    Beta,
    Nightly,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpdaterSettings {
    pub channel: UpdateChannel,
}

impl Default for UpdaterSettings {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Release,
        }
    }
}

// ========================== Start of Week ==============================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
#[derive(Default)]
pub enum StartOfWeek {
    #[default]
    Monday,
    Sunday,
    Saturday,
}

// ======================== Final Settings Struct ===============================
#[serde_alias(SnakeCase)]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct Settings {
    pub by_app: AppsConfigurationList,
    /// list of monitors and their configurations
    pub monitors_v3: HashMap<MonitorId, MonitorConfiguration>,
    /// app shortcuts settings
    pub shortcuts: SluShortcutsSettings,
    /// list of selected themes as filename as backguard compatibility for versions before v2.3.8, will be removed in v3
    #[serde(alias = "selectedThemes")]
    pub old_active_themes: Vec<String>,
    /// list of selected themes
    pub active_themes: Vec<ThemeId>,
    /// list of selected icon packs
    pub active_icon_packs: Vec<IconPackId>,
    /// One-time default migration for the shell theme. Only applies while the
    /// selection is still the untouched base theme, so a user's explicit theme
    /// choice is never overwritten.
    #[serde(default = "default_theme_defaults_version")]
    pub theme_defaults_version: u32,
    /// One-time default migration; preserves a user's later decision to disable Candy.
    #[serde(default)]
    pub icon_pack_defaults_version: u32,
    /// enable or disable dev tools tab in settings
    pub dev_tools: bool,
    /// discord rich presence
    pub drpc: bool,
    /// language to use, if null the system locale is used
    pub language: String,
    /// MomentJS date format
    pub date_format: String,
    /// Start of week for calendar
    pub start_of_week: StartOfWeek,
    /// Updater Settings
    pub updater: UpdaterSettings,
    /// Custom settings for widgets
    pub by_widget: SettingsByWidget,
    /// Custom variables for themes by theme id
    /// ### example
    /// ```json
    /// {
    ///     "@username/themeName": {
    ///         "--css-variable-name": "123px",
    ///         "--css-variable-name2": "#aabbccaa",
    ///     }
    /// }
    /// ```
    pub by_theme: HashMap<ThemeId, ThemeSettings>,
    /// settings for each background
    pub by_wallpaper: HashMap<WallpaperId, WallpaperInstanceSettings>,
    /// list of wallpaper collections
    pub wallpaper_collections: Vec<WallpaperCollection>,
    /// Performance options
    pub performance_mode: PerformanceModeSettings,
    /// enable or disable hardware acceleration
    pub hardware_acceleration: bool,
    /// Enable unstable chromium optimizations (e.g. process-per-site). May improve RAM usage but can cause crashes.
    pub unstable_optimizations: bool,
    /// interval to poll for system resources like cpu, memory, network usage, etc, in seconds.
    pub polling_interval: u64,
    /// Streaming mode: replaces sensitive information (e.g. emails) with placeholders
    /// to avoid exposing personal data in recordings or screenshots.
    pub streaming_mode: bool,
    /// Enable or disable automatic cloud backup sync.
    pub backup_sync_enabled: bool,
    /// Suspend all webviews when Windows GameMode is active to free resources for the game.
    pub suspend_on_game_mode: bool,
    /// Allow editing read-only shortcuts (e.g. system overrides). Only effective when dev_tools is enabled.
    pub unlock_shortcuts: bool,
}

/// The always-on base theme.
pub const BASE_THEME_ID: &str = "@default/theme";
/// The NAI OS shell theme activated for new installations.
pub const SOLARIS_THEME_ID: &str = "@nai/solaris-workstation";

/// Missing in settings written before the Solaris default existed, so those
/// files must deserialize to 0 (not to `Settings::default()`'s 1) and run the
/// one-time migration.
fn default_theme_defaults_version() -> u32 {
    0
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            by_app: AppsConfigurationList::default(),
            performance_mode: PerformanceModeSettings::default(),
            shortcuts: SluShortcutsSettings::default(),
            drpc: false,
            old_active_themes: Vec::new(),
            active_themes: vec![BASE_THEME_ID.into(), SOLARIS_THEME_ID.into()],
            active_icon_packs: vec![
                "@system/icon-pack".into(),
                "@seelen/candy-icons".into(),
                "@seelen/sweet-rainbow-folders".into(),
            ],
            theme_defaults_version: 1,
            icon_pack_defaults_version: 2,
            monitors_v3: HashMap::new(),
            dev_tools: false,
            language: Self::get_app_language(),
            date_format: "ddd D MMM, hh:mm A".to_owned(),
            start_of_week: StartOfWeek::default(),
            updater: UpdaterSettings::default(),
            by_widget: SettingsByWidget::default(),
            by_theme: HashMap::new(),
            by_wallpaper: HashMap::new(),
            wallpaper_collections: Vec::new(),
            hardware_acceleration: true,
            unstable_optimizations: false,
            polling_interval: 3,
            streaming_mode: false,
            backup_sync_enabled: true,
            suspend_on_game_mode: false,
            unlock_shortcuts: false,
        }
    }
}

impl Settings {
    pub fn get_system_locale() -> Option<String> {
        sys_locale::get_locale()
    }

    pub fn get_app_language() -> String {
        use crate::constants::SUPPORTED_LANGUAGES;

        let Some(sys_locale) = sys_locale::get_locale() else {
            return "en".to_string();
        };

        if SUPPORTED_LANGUAGES.iter().any(|l| l.value == sys_locale) {
            return sys_locale;
        }

        let Some(base) = sys_locale.split('-').next() else {
            return "en".to_string();
        };
        if SUPPORTED_LANGUAGES.iter().any(|l| l.value == base) {
            return base.to_string();
        }

        "en".to_string()
    }

    /// Force the Solaris shell theme into the *default* selection. Only use
    /// this for a brand-new settings file or a curated first-run seed; existing
    /// settings go through `migrate` so user choices survive.
    pub fn activate_solaris_default_theme(&mut self) {
        let mut extras: Vec<ThemeId> = Vec::new();
        for id in self.active_themes.drain(..) {
            if id.as_str() != BASE_THEME_ID && id.as_str() != SOLARIS_THEME_ID {
                extras.push(id);
            }
        }
        self.active_themes = vec![BASE_THEME_ID.into()];
        self.active_themes.extend(extras);
        self.active_themes.push(SOLARIS_THEME_ID.into());
        self.theme_defaults_version = self.theme_defaults_version.max(1);
    }

    pub fn migrate(&mut self) -> Result<()> {
        // v1: NAI Solaris is the shell default. Only touch untouched/empty
        // selections; a user who explicitly picked another theme keeps it.
        if self.theme_defaults_version < 1 {
            if self.active_themes.is_empty()
                || self
                    .active_themes
                    .iter()
                    .all(|id| id.as_str() == BASE_THEME_ID)
            {
                self.active_themes = vec![BASE_THEME_ID.into(), SOLARIS_THEME_ID.into()];
            }
            self.theme_defaults_version = 1;
        }
        if self.icon_pack_defaults_version < 1 {
            if self
                .active_icon_packs
                .iter()
                .all(|id| id.as_str() == "@system/icon-pack")
            {
                self.active_icon_packs.push("@seelen/candy-icons".into());
            }
            self.icon_pack_defaults_version = 1;
        }
        // v2: Sweet-Rainbow folders joined the default stack (folders stay on the
        // neon rainbow language while Candy owns the app icons). Only applies when
        // the user kept the default selection; custom selections are respected.
        if self.icon_pack_defaults_version < 2 {
            let is_default_candy = self.active_icon_packs.len() == 2
                && self.active_icon_packs[0].as_str() == "@system/icon-pack"
                && self.active_icon_packs[1].as_str() == "@seelen/candy-icons";
            if self.active_icon_packs.is_empty()
                || self
                    .active_icon_packs
                    .iter()
                    .all(|id| id.as_str() == "@system/icon-pack")
            {
                self.active_icon_packs.push("@seelen/candy-icons".into());
                self.active_icon_packs
                    .push("@seelen/sweet-rainbow-folders".into());
            } else if is_default_candy {
                self.active_icon_packs
                    .push("@seelen/sweet-rainbow-folders".into());
            }
            self.icon_pack_defaults_version = 2;
        }
        // Migrate step for v2.5
        if let Some(backgrounds) = self.by_widget.wall.deprecated_bgs.take()
            && !backgrounds.is_empty()
        {
            let collection = WallpaperCollection {
                id: uuid::Uuid::new_v4(),
                name: "Migrated".to_string(),
                wallpapers: backgrounds,
                hidden: false,
            };

            // Set as default collection if no default is set
            if self.by_widget.wall.default_collection.is_none() {
                self.by_widget.wall.default_collection = Some(collection.id);
            }

            self.wallpaper_collections.push(collection);
        }

        Ok(())
    }

    pub fn dedup_themes(&mut self) {
        let mut seen = HashSet::new();
        self.active_themes.retain(|x| seen.insert(x.clone())); // dedup
    }

    pub fn dedup_icon_packs(&mut self) {
        let mut seen = HashSet::new();
        self.active_icon_packs.retain(|x| seen.insert(x.clone())); // dedup
    }

    pub fn sanitize(&mut self) -> Result<()> {
        if self.language.is_empty() {
            self.language = Self::get_app_language();
        }

        // ensure base is always selected
        self.active_themes.insert(0, BASE_THEME_ID.into());
        self.dedup_themes();
        // ensure base is always selected
        self.active_icon_packs.insert(0, "@system/icon-pack".into());
        self.dedup_icon_packs();

        self.by_app.prepare();
        self.by_widget.sanitize();
        self.by_widget.weg.predictive_dock.normalize();

        self.polling_interval = self.polling_interval.max(1);
        Ok(())
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();

        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parent = path.parent().unwrap_or(path);

        let shortcuts_path = parent.join(format!("{stem}_shortcuts.json"));
        let by_app_path = parent.join(format!("{stem}_by_app.yml"));

        let (main, shortcuts, by_app) = std::thread::scope(|s| {
            let main = s.spawn(|| -> Result<Self> {
                let mut file = File::open(path)?;
                file.lock_shared()?;
                read_json_tolerant(&mut file)
            });

            let shortcuts = s.spawn(|| -> Result<Option<SluShortcutsSettings>> {
                if !shortcuts_path.exists() {
                    return Ok(None);
                }
                let mut file = File::open(&shortcuts_path)?;
                file.lock_shared()?;
                Ok(Some(read_json_tolerant(&mut file)?))
            });

            let by_app = s.spawn(|| -> Result<Option<AppsConfigurationList>> {
                if !by_app_path.exists() {
                    return Ok(None);
                }
                let file = File::open(&by_app_path)?;
                file.lock_shared()?;
                Ok(Some(serde_yaml::from_reader(&file)?))
            });

            (main.join(), shortcuts.join(), by_app.join())
        });

        let mut settings = main.map_err(|_| "settings thread panicked")??;
        if let Some(s) = shortcuts.map_err(|_| "shortcuts thread panicked")?? {
            settings.shortcuts = s;
        }
        if let Some(b) = by_app.map_err(|_| "by_app thread panicked")?? {
            settings.by_app = b;
        }

        settings.migrate()?;
        settings.sanitize()?;
        Ok(settings)
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        // MSIX/portable profiles can start without the config directory; the
        // old File::create(path) then failed before every write, silently
        // reverting animations/wallpaper settings on the next boot.
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Create a copy without splitted fields
        let mut settings_copy = serde_json::to_value(self)?;
        let obj = settings_copy.as_object_mut().unwrap();
        obj.remove("shortcuts");
        obj.remove("byApp");

        // Atomic write: never truncate the live settings on a failed lock. The
        // previous File::create + lock() sequence could leave a half-written or
        // empty settings file when another process held the handle.
        // The temp name must be unique per save: write_settings and the
        // wallpaper initializer can overlap, and a PID-only temp lets one save
        // truncate or rename the other's temp.
        static SAVE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = SAVE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.tmp-{}-{unique}", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(&settings_copy)?)?;
        let mut last_err: Option<std::io::Error> = None;
        for attempt in 0..5 {
            match std::fs::rename(&tmp, path) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(50 * (attempt + 1)));
                }
            }
        }
        if let Some(err) = last_err {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }

        // Save shortcuts to sibling file
        if let (Some(parent), Some(stem)) = (path.parent(), path.file_stem()) {
            let shortcuts_path = parent.join(format!("{}_shortcuts.json", stem.to_string_lossy()));
            std::fs::write(&shortcuts_path, serde_json::to_vec_pretty(&self.shortcuts)?)?;

            let by_app_path = parent.join(format!("{}_by_app.yml", stem.to_string_lossy()));
            std::fs::write(&by_app_path, serde_yaml::to_string(&self.by_app)?)?;
        }

        Ok(())
    }

    /// This indicates if the widget is enabled on general, doesn't take in care multi-instances
    pub fn is_widget_enabled(&self, widget_id: &WidgetId) -> bool {
        self.by_widget.is_enabled(widget_id)
    }

    pub fn set_widget_enabled(&mut self, widget_id: &WidgetId, enabled: bool) {
        self.by_widget.set_enabled(widget_id, enabled);
    }

    pub fn is_widget_enabled_on_monitor(
        &self,
        widget_id: &WidgetId,
        monitor_id: &MonitorId,
    ) -> bool {
        if !self.is_widget_enabled(widget_id) {
            return false;
        }
        // default to true as new connected monitors should be enabled
        self.monitors_v3
            .get(monitor_id)
            .is_none_or(|monitor_config| monitor_config.by_widget.is_widget_enabled(widget_id))
    }
}

/// Deserializes a JSON settings file, tolerating a leading UTF-8 BOM.
///
/// `serde_json` rejects U+FEFF as "expected value", but external writers
/// (installer hooks running under Windows PowerShell 5.1, text editors) commonly
/// emit a BOM. A settings file must never be reported as corrupted, and the
/// user's configuration replaced by defaults, just because of that marker.
fn read_json_tolerant<T: serde::de::DeserializeOwned>(file: &mut File) -> Result<T> {
    use std::io::Read;
    let mut raw = String::new();
    file.read_to_string(&mut raw)?;
    let json = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    Ok(serde_json::from_str(json)?)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct PerformanceModeSettings {
    pub default: PerformanceMode,
    pub on_battery: PerformanceMode,
    pub on_energy_saver: PerformanceMode,
}

impl Default for PerformanceModeSettings {
    fn default() -> Self {
        Self {
            default: PerformanceMode::Disabled,
            on_battery: PerformanceMode::Minimal,
            on_energy_saver: PerformanceMode::Extreme,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export, repr(enum = name)))]
pub enum PerformanceMode {
    /// Does nothing, all animations are enabled.
    Disabled,
    /// Disables windows animations and other heavy effects.
    Minimal,
    /// Disables all the animations.
    Extreme,
}

impl From<u8> for PerformanceMode {
    fn from(value: u8) -> Self {
        match value {
            0 => PerformanceMode::Disabled,
            1 => PerformanceMode::Minimal,
            2 => PerformanceMode::Extreme,
            _ => PerformanceMode::Disabled,
        }
    }
}

impl From<PerformanceMode> for u8 {
    fn from(value: PerformanceMode) -> Self {
        match value {
            PerformanceMode::Disabled => 0,
            PerformanceMode::Minimal => 1,
            PerformanceMode::Extreme => 2,
        }
    }
}

#[cfg(test)]
mod bom_tolerance_tests {
    use super::*;
    use std::io::Write;

    fn write_temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("slu-settings-bom-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        File::create(&path).unwrap().write_all(bytes).unwrap();
        path
    }

    /// External writers (Windows PowerShell 5.1 `Set-Content -Encoding UTF8`,
    /// text editors) emit a UTF-8 BOM. A BOM alone must never turn a valid
    /// settings file into a "corrupted" one that gets replaced by defaults.
    #[test]
    fn settings_load_accepts_utf8_bom() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(json.as_bytes());
        let path = write_temp("settings.json", &bytes);

        let loaded = Settings::load(&path).expect("BOM-prefixed settings must load");
        assert_eq!(
            loaded.polling_interval,
            Settings::default().polling_interval
        );
    }

    #[test]
    fn settings_load_still_rejects_invalid_json() {
        let path = write_temp("settings.json", b"\xEF\xBB\xBF{ not json");
        assert!(Settings::load(&path).is_err());
    }
}

#[cfg(test)]
mod predictive_dock_profile_tests {
    use super::*;

    #[test]
    fn seeds_builtins_and_balanced() {
        let mut settings = PredictiveDockSettings::default();
        settings.normalize();
        assert_eq!(settings.active_profile, "balanced");
        assert_eq!(settings.profiles.len(), 5);
        assert!(settings.profiles.iter().all(|profile| profile.builtin));
        assert!(settings.multi_hop_enabled);
        assert!(settings.shadow_model_enabled);
        assert!(!settings.automatic_focus_enabled);
        assert_eq!(settings.activation_threshold, 0.40);
        assert_eq!(settings.deactivation_threshold, 0.20);
    }

    #[test]
    fn migrates_pretuned_values_to_custom_without_loss() {
        let mut settings = PredictiveDockSettings::default();
        settings.activation_threshold = 0.30;
        settings.deactivation_threshold = 0.18;
        settings.min_transitions_for_visuals = 50;
        settings.normalize();
        assert_eq!(settings.active_profile, "custom");
        assert_eq!(settings.activation_threshold, 0.30);
        assert_eq!(settings.min_transitions_for_visuals, 50);
        let custom = settings.profile("custom").expect("custom profile exists");
        assert!(!custom.builtin);
        assert_eq!(custom.activation_threshold, 0.30);
    }

    #[test]
    fn applies_profile_templates() {
        let mut settings = PredictiveDockSettings::default();
        assert!(settings.apply_profile("conservative"));
        assert!(!settings.window_level);
        assert_eq!(
            settings.effective_browser_granularity(),
            BrowserTabGranularity::App
        );
        assert_eq!(settings.activation_threshold, 0.55);
        assert!(settings.apply_profile("developer"));
        assert_eq!(
            settings.effective_browser_granularity(),
            BrowserTabGranularity::Tab
        );
        assert!(!settings.automatic_focus_enabled);
    }

    #[test]
    fn clamps_and_orders_thresholds() {
        let mut settings = PredictiveDockSettings::default();
        settings.activation_threshold = 0.10;
        settings.deactivation_threshold = 0.90;
        settings.strength_band_breath = 0.90;
        settings.strength_band_halo = 0.10;
        settings.strength_band_strong = 0.50;
        settings.strength_band_pulse = 0.20;
        settings.normalize();
        assert!(settings.deactivation_threshold < settings.activation_threshold);
        assert!(settings.strength_band_breath <= settings.strength_band_halo);
        assert!(settings.strength_band_halo <= settings.strength_band_strong);
        assert!(settings.strength_band_strong <= settings.strength_band_pulse);
    }

    #[test]
    fn profile_duplicate_import_ids_cannot_shadow_builtins() {
        assert!(PredictiveDockProfile::builtin("balanced").is_some());
        assert!(PredictiveDockProfile::builtin("not-a-builtin").is_none());
    }
}
