use crate::AbiResult;
use crate::node::{HlcStamp, NodeId};
use serde::{Deserialize, Serialize};

/// Hardware execution backend advertised by a node on `compute.inventory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceleratorKind {
    Cpu,
    Cuda,
    Vulkan,
    DirectMl,
    OpenVinoNpu,
    OpenVinoGpu,
    MmxSse,
}

/// Compute accelerator resource advertised by a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputeAccelerator {
    pub id: String,
    pub kind: AcceleratorKind,
    pub name: String,
    pub vram_total_mb: u64,
    pub vram_free_mb: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub int8_tops: Option<u32>,
    pub available: bool,
}

/// Live compute capability and model inventory for a single node (`compute.inventory`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputeInventory {
    pub node_id: NodeId,
    #[serde(default)]
    pub accelerators: Vec<ComputeAccelerator>,
    #[serde(default)]
    pub loaded_models: Vec<String>,
    pub system_ram_free_mb: u64,
    pub queue_depth: u32,
    pub hlc: HlcStamp,
}

/// Workload classification used by the Hive compute router.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeTaskKind {
    ChatLlm,
    Embedding,
    VisionOcr,
    SpeechStt,
    SpeechTts,
    FocusPredict,
    TileClassifier,
    Custom,
}

/// Request to route or execute an AI/ML workload across the multi-node compute pool (`compute.dispatch`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputeDispatchRequest {
    pub request_id: String,
    pub origin_node: NodeId,
    pub task_kind: ComputeTaskKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_node: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_accelerator: Option<AcceleratorKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_vram_mb: Option<u64>,
    pub payload: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
}

/// Placement decision selected for a `ComputeDispatchRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputeRouteDecision {
    pub request_id: String,
    pub target_node: NodeId,
    pub accelerator_id: String,
    pub accelerator_kind: AcceleratorKind,
    pub model_id: String,
    pub estimated_queue_ms: u64,
    pub reason: String,
}

/// Port for discovering LAN/local AI accelerators and routing `compute.dispatch` work.
pub trait ComputePoolPort: Send + Sync {
    fn inventory(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<ComputeInventory>>;
    fn route(&self, request: &ComputeDispatchRequest) -> AbiResult<ComputeRouteDecision>;
    fn dispatch(&self, request: ComputeDispatchRequest) -> AbiResult<serde_json::Value>;
}
