use std::path::PathBuf;

use super::Color;
use crate::{rect::Rect, system_state::MonitorId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum ZOrder {
    TopMost,
    NoTopMost,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FocusedApp {
    pub hwnd: isize,
    pub owner_hwnd: isize,
    pub monitor: MonitorId,
    pub title: String,
    pub class: String,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub umid: Option<String>,
    pub is_maximized: bool,
    pub is_fullscreened: bool,
    /// this is the rect of the window, without the shadow.
    pub rect: Option<Rect>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UserAppWindow {
    pub hwnd: isize,
    pub monitor: MonitorId,
    pub title: String,
    pub app_name: String,
    pub is_zoomed: bool,
    pub is_iconic: bool,
    pub is_fullscreen: bool,
    /// this can be from the window property store, or inherited from the process
    pub umid: Option<String>,
    /// if the window is a frame, this information will be mapped to the process creator
    pub process: ProcessInformation,
    /// this app window can not be pinned
    pub prevent_pinning: bool,
    /// custom method to create start this application
    pub relaunch: Option<Relaunch>,
    /// rect of the window without shadow, in screen coordinates
    pub rect: Option<Rect>,
    /// unix timestamp (ms) of the last time this window was brought to the foreground;
    /// 0 means it has never been focused since tracking started.
    /// clients that want z-order-like sorting should sort descending by this field.
    pub last_foreground_at: i64,
    /// attention requested by the window via `FlashWindowEx`, cleared when it gets activated.
    pub attention: WindowAttention,
    /// Whether this window is a picture-in-picture overlay. Tagged by stable
    /// window identity (NAI PiP label or Chromium PiP scene class + topmost),
    /// **never by size** — the user scales PiP freely (4K, 2K, or small).
    /// Dock group-click must skip these and activate the main window instead.
    pub is_pip: bool,
    /// Per-tab / per-window title for surfaces like the process list where a
    /// browser's many sub-processes all share the same app name. e.g. the active
    /// tab title of a Chromium browser window. Empty when the window is not a
    /// tabled browser surface.
    pub tab_name: String,
    /// Stable logical window identity (VS Code workspace/project) computed
    /// from the user's actual `window.title` template. Empty for other
    /// providers, which keep their existing identity path.
    #[serde(default)]
    pub logical_id: String,
    /// Canonical application key for windows owned by a first-class provider
    /// instead of the executable/AUMID fallback. Installed PWAs resolve here
    /// (the launcher's app key), so every surface can group the PWA window as
    /// its own application instead of the browser that hosts the process.
    /// Empty for windows that keep the path/AUMID identity.
    #[serde(default)]
    pub app_key: String,
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum WindowAttention {
    /// the window is not requesting attention
    #[default]
    None,
    /// the window is actively flashing
    Flashing,
    /// the window stopped flashing but still waits to be activated, like the
    /// orange taskbar button left after a flash limited by `uCount`
    Highlighted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
pub struct ProcessInformation {
    pub id: u32,
    pub path: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct UserAppWindowPreview {
    pub hash: String,
    pub data: String,
    pub width: u32,
    pub height: u32,
    /// unix timestamp (ms) when this frame was captured
    pub captured_at_ms: u64,
    /// window title observed at capture time, used to detect stale frames
    pub title_at_capture: String,
    /// content generation this bitmap belongs to; a preview whose generation
    /// is older than the live generation of the window is stale
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
pub struct UserAppWindowColors {
    pub top: Vec<Color>,
    pub bottom: Vec<Color>,
    pub left: Vec<Color>,
    pub right: Vec<Color>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct Relaunch {
    /// program to be executed
    pub command: String,
    /// arguments to be passed to the relaunch program
    pub args: Option<RelaunchArguments>,
    /// path where ejecute the relaunch command
    pub working_dir: Option<PathBuf>,
    /// custom relaunch/window icon
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(untagged)]
pub enum RelaunchArguments {
    Array(Vec<String>),
    String(String),
}

impl std::fmt::Display for RelaunchArguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let args = match self {
            RelaunchArguments::String(args) => args.clone(),
            RelaunchArguments::Array(args) => args.join(" ").trim().to_owned(),
        };
        write!(f, "{}", args)
    }
}
