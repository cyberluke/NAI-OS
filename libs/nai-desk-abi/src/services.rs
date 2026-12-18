use crate::AbiResult;
use crate::desk::{FocusTelemetryEvent, SurfaceId};
use crate::fdc::DeskContext;
use crate::node::{HlcStamp, NodeId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const JSONRPC_VERSION: &str = "2.0";
pub const ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;
pub const ERR_UNSUPPORTED: i64 = -32001;

fn default_jsonrpc_version() -> String {
    JSONRPC_VERSION.to_owned()
}

/// Canonical JSON-RPC 2.0 request envelope shared across workstation
/// line-framed IPC transports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    #[serde(default = "default_jsonrpc_version")]
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl JsonRpcRequest {
    #[must_use]
    pub fn new(id: impl Into<Value>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// Canonical JSON-RPC 2.0 error object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Canonical JSON-RPC 2.0 response envelope shared across workstation
/// line-framed IPC transports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    #[serde(default = "default_jsonrpc_version")]
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    #[must_use]
    pub fn ok(id: impl Into<Value>, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }

    #[must_use]
    pub fn err(id: impl Into<Value>, code: i64, msg: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            result: None,
            error: Some(JsonRpcError {
                code,
                message: msg.into(),
                data: None,
            }),
        }
    }

    #[must_use]
    pub fn err_with_data(
        id: impl Into<Value>,
        code: i64,
        msg: impl Into<String>,
        data: Value,
    ) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            result: None,
            error: Some(JsonRpcError {
                code,
                message: msg.into(),
                data: Some(data),
            }),
        }
    }
}

/// Single ranked window/surface prediction produced by the external focus predictor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictedSurface {
    pub surface_id: SurfaceId,
    pub node_id: NodeId,
    pub app_id: String,
    pub score: f64,
    pub rank: u32,
    pub reason: String,
}

/// Ranked prediction batch returned by `VanguardPredictorPort`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictionBatch {
    #[serde(default)]
    pub predictions: Vec<PredictedSurface>,
    pub hlc: HlcStamp,
    pub model_version: String,
}

/// Port for the external focus predictor (`VanguardPredictorPort`).
pub trait VanguardPredictorPort: Send + Sync {
    fn ingest_focus_event(&self, event: &FocusTelemetryEvent) -> AbiResult<()>;
    fn predict_next(&self, limit: usize) -> AbiResult<PredictionBatch>;
}

/// Catalog listing descriptor served by the external Store broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreAppEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub category: String,
    pub agentic: bool,
    pub installed: bool,
}

/// Receipt returned after installing or activating a Store entry on a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreInstallResult {
    pub app_id: String,
    pub version: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Port for the external Store broker (`StoreBrokerPort`).
pub trait StoreBrokerPort: Send + Sync {
    fn search_catalog(&self, query: &str, limit: usize) -> AbiResult<Vec<StoreAppEntry>>;
    fn install_app(
        &self,
        app_id: &str,
        target_node: Option<&NodeId>,
    ) -> AbiResult<StoreInstallResult>;
}

/// Available `.nai-pkg` or delta runtime update descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageUpdateInfo {
    pub package_id: String,
    pub current_version: String,
    pub available_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_bytes: Option<u64>,
    pub sha256: String,
}

/// Receipt emitted after applying a package or delta update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateApplyReceipt {
    pub package_id: String,
    pub installed_version: String,
    pub hot_reloaded: bool,
}

/// Port for the external `nai-updater-service` (FastCDC delta + `.nai-pkg` updates).
pub trait UpdaterServicePort: Send + Sync {
    fn check_updates(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<PackageUpdateInfo>>;
    fn apply_update(
        &self,
        package_id: &str,
        target_version: Option<&str>,
    ) -> AbiResult<UpdateApplyReceipt>;
}

/// Request dispatched to the external N-Pilot kernel across the `NAF/1` boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PilotTurnRequest {
    pub thread_id: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_node: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_surface: Option<SurfaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<DeskContext>,
}

/// Response returned by the external N-Pilot kernel for an interactive turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PilotTurnResponse {
    pub thread_id: String,
    pub run_id: String,
    pub reply: String,
    #[serde(default)]
    pub invoked_tools: Vec<String>,
}

/// Port for the external N-Pilot Kernel (agent workflows + MCP dispatch).
pub trait PilotKernelPort: Send + Sync {
    fn run_turn(&self, request: PilotTurnRequest) -> AbiResult<PilotTurnResponse>;
    fn cancel_run(&self, run_id: &str) -> AbiResult<bool>;
}

/// Port for the external `nai-audio-service` (hardware audio profiling & spatial FX).
pub trait AudioCapabilitiesPort: Send + Sync {
    fn list_profiles(&self) -> AbiResult<Value>;
    fn rme_status(&self, hardware_id: &str) -> AbiResult<Value>;
    fn spatial_formats(&self, endpoint_id: &str) -> AbiResult<Value>;
    fn endpoint_processing(&self, endpoint_id: &str) -> AbiResult<Value>;
    fn vendor_info(&self, hardware_id: &str) -> AbiResult<Value>;
    fn toggle_pin(&self, hardware_id: &str) -> AbiResult<Value>;
}

/// Port for the external `nai-local-ai` hub (local inference, vision, TTS/dictation, search).
pub trait LocalAiHubPort: Send + Sync {
    fn invoke(&self, method: &str, params: Value) -> AbiResult<Value>;
}

/// Port for the external `nai-media-service` (casting, YouTube, media sessions, FFmpeg/Demucs, PiP).
pub trait MediaCastPort: Send + Sync {
    fn invoke(&self, method: &str, params: Value) -> AbiResult<Value>;
}

/// Port for the external `nai-workspace-service` (activities, pins, PWA, files, social, agents, prefs).
pub trait WorkspaceHubPort: Send + Sync {
    fn invoke(&self, method: &str, params: Value) -> AbiResult<Value>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockServicePort;

    impl LocalAiHubPort for MockServicePort {
        fn invoke(&self, method: &str, params: Value) -> AbiResult<Value> {
            Ok(serde_json::json!({ "port": "local_ai", "method": method, "params": params }))
        }
    }

    impl MediaCastPort for MockServicePort {
        fn invoke(&self, method: &str, params: Value) -> AbiResult<Value> {
            Ok(serde_json::json!({ "port": "media", "method": method, "params": params }))
        }
    }

    impl WorkspaceHubPort for MockServicePort {
        fn invoke(&self, method: &str, params: Value) -> AbiResult<Value> {
            Ok(serde_json::json!({ "port": "workspace", "method": method, "params": params }))
        }
    }

    #[test]
    fn eight_service_extension_port_traits_are_object_safe() {
        let svc = MockServicePort;
        let local_ai: &dyn LocalAiHubPort = &svc;
        let media: &dyn MediaCastPort = &svc;
        let workspace: &dyn WorkspaceHubPort = &svc;

        assert_eq!(
            local_ai
                .invoke("local_ai.models", serde_json::json!({}))
                .unwrap()["port"],
            "local_ai"
        );
        assert_eq!(
            media
                .invoke("media.cast_status", serde_json::json!({}))
                .unwrap()["port"],
            "media"
        );
        assert_eq!(
            workspace
                .invoke("workspace.activities", serde_json::json!({}))
                .unwrap()["port"],
            "workspace"
        );
    }
}
