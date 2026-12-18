use crate::AbiResult;
use crate::node::NodeId;
use serde::{Deserialize, Serialize};

/// FINOS FDC3 3.0-compatible application identity extended with optional NAF/1 node routing.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIdentifier {
    #[serde(alias = "app_id")]
    pub app_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "instance_id"
    )]
    pub instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "node_id")]
    pub node_id: Option<NodeId>,
}

/// FINOS FDC3 3.0-compatible metadata accompanying context broadcasts and intents.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<AppIdentifier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "trace_id")]
    pub trace_id: Option<String>,
}

/// Typed FINOS FDC3 3.0 context object (`type`, optional `id`/`name`, plus flattened payload fields).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeskContext {
    #[serde(rename = "type", alias = "context_type", alias = "contextType")]
    pub context_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, flatten)]
    pub payload: serde_json::Map<String, serde_json::Value>,
}

impl DeskContext {
    #[must_use]
    pub fn new(context_type: impl Into<String>) -> Self {
        Self {
            context_type: context_type.into(),
            id: None,
            name: None,
            payload: serde_json::Map::new(),
        }
    }
}

/// Request to resolve and invoke an FDC3 intent across local or federated nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntentRequest {
    pub intent: String,
    pub context: DeskContext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<AppIdentifier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<ContextMetadata>,
}

/// Resolution returned by `LatticeInteropHub` or a federated desktop agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntentResolution {
    pub source: AppIdentifier,
    pub intent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "result_context"
    )]
    pub result_context: Option<DeskContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<ContextMetadata>,
}

/// Context paired with its optional FDC3 3.0 metadata (`getCurrentContextWithMetadata`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextWithMetadata {
    pub context: DeskContext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<ContextMetadata>,
}

/// Port matching NAI-Lattice `LatticeInteropHub` (`fdc.*` bus namespace).
pub trait FdcBusPort: Send + Sync {
    fn broadcast(
        &self,
        context: DeskContext,
        metadata: Option<ContextMetadata>,
    ) -> AbiResult<ContextMetadata>;

    fn raise_intent(&self, request: IntentRequest) -> AbiResult<IntentResolution>;

    fn get_current_context(&self, context_type: &str) -> AbiResult<Option<ContextWithMetadata>>;
}
