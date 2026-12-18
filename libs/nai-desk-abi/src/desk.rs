use crate::AbiResult;
use crate::node::{HlcStamp, NodeDescriptor, NodeId};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Integer 2D screen or surface coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Point2D {
    pub x: i32,
    pub y: i32,
}

/// Integer 2D rectangle in virtual desktop or surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rect2D {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect2D {
    #[must_use]
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    #[must_use]
    pub const fn area(&self) -> u64 {
        (self.width as u64) * (self.height as u64)
    }

    #[must_use]
    pub fn contains(&self, point: Point2D) -> bool {
        let right = i64::from(self.x) + i64::from(self.width);
        let bottom = i64::from(self.y) + i64::from(self.height);
        let px = i64::from(point.x);
        let py = i64::from(point.y);
        px >= i64::from(self.x) && px < right && py >= i64::from(self.y) && py < bottom
    }

    #[must_use]
    pub fn intersects(&self, other: &Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        let a_left = i64::from(self.x);
        let a_right = a_left + i64::from(self.width);
        let a_top = i64::from(self.y);
        let a_bottom = a_top + i64::from(self.height);

        let b_left = i64::from(other.x);
        let b_right = b_left + i64::from(other.width);
        let b_top = i64::from(other.y);
        let b_bottom = b_top + i64::from(other.height);

        a_left < b_right && a_right > b_left && a_top < b_bottom && a_bottom > b_top
    }
}

/// Display output reference reported by a node (`desk.outputs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorRef {
    pub id: String,
    pub name: String,
    pub bounds: Rect2D,
    pub scale_factor: f64,
    pub is_primary: bool,
}

/// Canonical identifier for a window, pane, or framebuffer surface on a node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SurfaceId(pub String);

impl SurfaceId {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SurfaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for SurfaceId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<String> for SurfaceId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SurfaceId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// Snapshot descriptor for an open application window/surface (`desk.windows`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceDescriptor {
    pub id: SurfaceId,
    pub node_id: NodeId,
    pub title: String,
    pub app_id: String,
    pub pid: u32,
    pub bounds: Rect2D,
    pub focused: bool,
    pub minimized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_id: Option<String>,
}

/// Focus change telemetry emitted by shell hosts (`desk.focus.stream`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusTelemetryEvent {
    pub node_id: NodeId,
    pub surface_id: SurfaceId,
    pub app_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_id: Option<String>,
    pub hlc: HlcStamp,
}

/// Request to launch an application on the local or a remote node (`desk.app.launch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLaunchRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    pub app_id: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
}

/// Result returned when an application launch is accepted by a node host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLaunchReceipt {
    pub node_id: NodeId,
    pub app_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<SurfaceId>,
}

/// GoF Facade/Port separating desktop shell adapters (`SeelenWin32Bridge`,
/// `UnixDeskHost`, `WslFabricBridge`, `nai-retro-seat`) from external extension engines.
pub trait WorkstationPlane: Send + Sync {
    fn node_descriptor(&self) -> AbiResult<NodeDescriptor>;
    fn list_nodes(&self) -> AbiResult<Vec<NodeDescriptor>>;
    fn list_monitors(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<MonitorRef>>;
    fn list_surfaces(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<SurfaceDescriptor>>;
    fn focus_surface(&self, node_id: &NodeId, surface_id: &SurfaceId) -> AbiResult<()>;
    fn launch_app(&self, request: AppLaunchRequest) -> AbiResult<AppLaunchReceipt>;
    fn record_focus_event(&self, event: FocusTelemetryEvent) -> AbiResult<()>;
}
