use crate::AbiResult;
use crate::desk::{Point2D, Rect2D, SurfaceId};
use crate::node::{HlcStamp, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Query parameters for inspecting a node's accessibility / UI tree (`ui.tree`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTreeQuery {
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<SurfaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u16>,
    pub include_invisible: bool,
}

/// Normalized UI control role across Win98/2K/XP MSAA, Win11 UIA, OS/2 PM,
/// X11, and FreeDOS `0xB8000` text buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiNodeRole {
    Window,
    Pane,
    Button,
    TextInput,
    Label,
    Menu,
    MenuItem,
    List,
    ListItem,
    Tree,
    TreeItem,
    Tab,
    CheckBox,
    RadioButton,
    ScrollBar,
    TextBuffer,
    Custom,
}

/// Node in a captured UI accessibility/widget tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiElement {
    pub element_id: String,
    pub role: UiNodeRole,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect2D>,
    pub enabled: bool,
    pub focused: bool,
    #[serde(default)]
    pub children: Vec<UiElement>,
}

/// Snapshot returned by `ui.tree`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTreeSnapshot {
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<SurfaceId>,
    pub root: UiElement,
    pub hlc: HlcStamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Declarative input or accessibility action (`ui.act`).
/// Uses struct variants exclusively to satisfy serde tagged-enum invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiAction {
    Click {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<Point2D>,
        button: MouseButton,
    },
    DoubleClick {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<Point2D>,
        button: MouseButton,
    },
    TypeText {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element_id: Option<String>,
    },
    KeyPress {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Scroll {
        delta_x: i32,
        delta_y: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<Point2D>,
    },
    FocusElement {
        element_id: String,
    },
    Invoke {
        element_id: String,
    },
}

/// Lease-guarded UI automation request (`ui.act`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiActionRequest {
    pub node_id: NodeId,
    pub surface_id: SurfaceId,
    pub lease_holder: String,
    pub action: UiAction,
}

/// Result of a `ui.act` automation step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiActionResult {
    pub applied: bool,
    pub hlc: HlcStamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Non-interactive process execution request (`exec.run`) for modern and retro nodes
/// (`CreateProcessA`, `DosExecPgm`, `fork`/`execvp`, `DOS32A`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecRequest {
    pub node_id: NodeId,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    pub capture_output: bool,
}

/// Output and exit code produced by `exec.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResult {
    pub node_id: NodeId,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub hlc: HlcStamp,
}

/// Port for Playwright-for-Desktop UI inspection, lease-gated input, and process execution.
pub trait AutomationPort: Send + Sync {
    fn ui_tree(&self, query: UiTreeQuery) -> AbiResult<UiTreeSnapshot>;
    fn ui_act(&self, request: UiActionRequest) -> AbiResult<UiActionResult>;
    fn exec_run(&self, request: ExecRequest) -> AbiResult<ExecResult>;
}
