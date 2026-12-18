//! GoF Extension Boundary (`NaiExtensionRegistry`) for NAI OS.
//!
//! Decouples the open Desktop Host / Workstation ABI shell from external
//! extension packs (focus predictor, Store broker, FastCDC updater,
//! N-Pilot kernel, audio capabilities, local AI hub, media/cast service,
//! and workspace hub) using four classic GoF patterns:
//!
//! - **Abstract Factory** (`ExtensionBundleFactory`): creates a cohesive family
//!   of `VanguardPredictorPort`, `StoreBrokerPort`, `UpdaterServicePort`,
//!   `PilotKernelPort`, `AudioCapabilitiesPort`, `LocalAiHubPort`,
//!   `MediaCastPort`, and `WorkspaceHubPort` implementations.
//! - **Null Object** (`NullExtensionBundle`): open fallback returning clean
//!   empty / not-installed responses when no external extension pack is installed.
//! - **Out-of-Process Proxy** (`ProcessProxyExtensionBundle`): discovers
//!   `%APPDATA%\com.naios.nai-os\extensions\extensions.json` or sibling
//!   executables (`nai-predictor-daemon.exe`, `nai-store-broker.exe`,
//!   `nai-updater-service.exe`, `nai-pilot-kernel.exe`, `nai-audio-service.exe`,
//!   `nai-local-ai.exe`, `nai-media-service.exe`, `nai-workspace-service.exe`)
//!   and dispatches bounded JSON-lines RPC across the process boundary.
//! - **Strategy** (`ExtensionIpcTransport`): pluggable transport strategy per
//!   extension endpoint (Windows named pipe or managed worker subprocess via
//!   `crate::utils::process::run_managed_worker`).

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nai_desk_abi::desk::FocusTelemetryEvent;
use nai_desk_abi::node::{HlcStamp, NodeId};
use nai_desk_abi::services::{
    AudioCapabilitiesPort, JsonRpcRequest, JsonRpcResponse, LocalAiHubPort, MediaCastPort,
    PackageUpdateInfo, PilotKernelPort, PilotTurnRequest, PilotTurnResponse, PredictionBatch,
    StoreAppEntry, StoreBrokerPort, StoreInstallResult, UpdateApplyReceipt, UpdaterServicePort,
    VanguardPredictorPort, WorkspaceHubPort,
};
use nai_desk_abi::{AbiError, AbiResult, ProtocolError};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const EXTENSION_MANIFEST_SCHEMA: &str = "nai.extensions.manifest.v1";
pub const EXTENSION_APP_DIR_NAME: &str = "com.naios.nai-os";
pub const DEFAULT_IPC_TIMEOUT_MS: u64 = 5_000;
const MIN_IPC_TIMEOUT_MS: u64 = 100;
const MAX_IPC_TIMEOUT_MS: u64 = 30_000;
const MAX_IPC_LINE_BYTES: usize = 1024 * 1024;

pub const SIBLING_PREDICTOR_EXE: &str = "nai-predictor-daemon.exe";
pub const SIBLING_STORE_BROKER_EXE: &str = "nai-store-broker.exe";
pub const SIBLING_UPDATER_EXE: &str = "nai-updater-service.exe";
pub const SIBLING_PILOT_KERNEL_EXE: &str = "nai-pilot-kernel.exe";
pub const SIBLING_AUDIO_EXE: &str = "nai-audio-service.exe";
pub const SIBLING_LOCAL_AI_EXE: &str = "nai-local-ai.exe";
pub const SIBLING_MEDIA_EXE: &str = "nai-media-service.exe";
pub const SIBLING_WORKSPACE_EXE: &str = "nai-workspace-service.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionPortKind {
    Vanguard,
    Store,
    Updater,
    Pilot,
    Audio,
    LocalAi,
    Media,
    Workspace,
}

impl ExtensionPortKind {
    pub fn sibling_executable_name(self) -> &'static str {
        match self {
            Self::Vanguard => SIBLING_PREDICTOR_EXE,
            Self::Store => SIBLING_STORE_BROKER_EXE,
            Self::Updater => SIBLING_UPDATER_EXE,
            Self::Pilot => SIBLING_PILOT_KERNEL_EXE,
            Self::Audio => SIBLING_AUDIO_EXE,
            Self::LocalAi => SIBLING_LOCAL_AI_EXE,
            Self::Media => SIBLING_MEDIA_EXE,
            Self::Workspace => SIBLING_WORKSPACE_EXE,
        }
    }

    pub fn capability_name(self) -> &'static str {
        match self {
            Self::Vanguard => "extension.vanguard",
            Self::Store => "extension.store",
            Self::Updater => "extension.updater",
            Self::Pilot => "extension.pilot_kernel",
            Self::Audio => "extension.audio",
            Self::LocalAi => "extension.local_ai",
            Self::Media => "extension.media",
            Self::Workspace => "extension.workspace",
        }
    }

    fn slot_index(self) -> usize {
        match self {
            Self::Vanguard => 0,
            Self::Store => 1,
            Self::Updater => 2,
            Self::Pilot => 3,
            Self::Audio => 4,
            Self::LocalAi => 5,
            Self::Media => 6,
            Self::Workspace => 7,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_manifest_schema() -> String {
    EXTENSION_MANIFEST_SCHEMA.to_owned()
}

/// Per-service endpoint descriptor inside `extensions.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionServiceSpec {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

impl ExtensionServiceSpec {
    pub fn effective_timeout(&self) -> Duration {
        let ms = self
            .timeout_ms
            .unwrap_or(DEFAULT_IPC_TIMEOUT_MS)
            .clamp(MIN_IPC_TIMEOUT_MS, MAX_IPC_TIMEOUT_MS);
        Duration::from_millis(ms)
    }
}

/// On-disk `%APPDATA%\com.naios.nai-os\extensions\extensions.json` manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManifest {
    #[serde(default = "default_manifest_schema")]
    pub schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vanguard: Option<ExtensionServiceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<ExtensionServiceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updater: Option<ExtensionServiceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pilot: Option<ExtensionServiceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<ExtensionServiceSpec>,
    #[serde(default, alias = "local_ai", skip_serializing_if = "Option::is_none")]
    pub local_ai: Option<ExtensionServiceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<ExtensionServiceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<ExtensionServiceSpec>,
}

impl Default for ExtensionManifest {
    fn default() -> Self {
        Self {
            schema: EXTENSION_MANIFEST_SCHEMA.to_owned(),
            vanguard: None,
            store: None,
            updater: None,
            pilot: None,
            audio: None,
            local_ai: None,
            media: None,
            workspace: None,
        }
    }
}

impl ExtensionManifest {
    pub fn load_from_path(path: &Path) -> AbiResult<Self> {
        let raw = fs::read_to_string(path).map_err(|e| ProtocolError::Internal {
            message: format!("failed to read extension manifest {}: {e}", path.display()),
        })?;
        serde_json::from_str(&raw).map_err(|e| ProtocolError::InvalidArgument {
            field: "extensions.json".to_owned(),
            reason: format!("invalid manifest JSON: {e}"),
        })
    }

    pub fn spec_for(&self, kind: ExtensionPortKind) -> Option<&ExtensionServiceSpec> {
        match kind {
            ExtensionPortKind::Vanguard => self.vanguard.as_ref(),
            ExtensionPortKind::Store => self.store.as_ref(),
            ExtensionPortKind::Updater => self.updater.as_ref(),
            ExtensionPortKind::Pilot => self.pilot.as_ref(),
            ExtensionPortKind::Audio => self.audio.as_ref(),
            ExtensionPortKind::LocalAi => self.local_ai.as_ref(),
            ExtensionPortKind::Media => self.media.as_ref(),
            ExtensionPortKind::Workspace => self.workspace.as_ref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionPortStatus {
    pub port: ExtensionPortKind,
    pub installed: bool,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl ExtensionPortStatus {
    pub fn null_status(port: ExtensionPortKind) -> Self {
        Self {
            port,
            installed: false,
            mode: "null".to_owned(),
            id: None,
            version: None,
            transport: None,
            target: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRegistryStatus {
    pub bundle_mode: String,
    pub extension_pack_installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_path: Option<String>,
    pub manifest_present: bool,
    pub vanguard: ExtensionPortStatus,
    pub store: ExtensionPortStatus,
    pub updater: ExtensionPortStatus,
    pub pilot: ExtensionPortStatus,
    pub audio: ExtensionPortStatus,
    pub local_ai: ExtensionPortStatus,
    pub media: ExtensionPortStatus,
    pub workspace: ExtensionPortStatus,
}

// ---------------------------------------------------------------------------
// GoF Abstract Factory
// ---------------------------------------------------------------------------

/// GoF Abstract Factory producing the coherent family of external extension ports.
pub trait ExtensionBundleFactory: Send + Sync {
    fn bundle_kind(&self) -> &'static str;
    fn create_vanguard_predictor(&self) -> Arc<dyn VanguardPredictorPort>;
    fn create_store_broker(&self) -> Arc<dyn StoreBrokerPort>;
    fn create_updater_service(&self) -> Arc<dyn UpdaterServicePort>;
    fn create_pilot_kernel(&self) -> Arc<dyn PilotKernelPort>;
    fn create_audio_capabilities(&self) -> Arc<dyn AudioCapabilitiesPort>;
    fn create_local_ai_hub(&self) -> Arc<dyn LocalAiHubPort>;
    fn create_media_cast(&self) -> Arc<dyn MediaCastPort>;
    fn create_workspace_hub(&self) -> Arc<dyn WorkspaceHubPort>;
    fn describe_status(&self) -> ExtensionRegistryStatus;
    fn raw_transport(&self, _kind: ExtensionPortKind) -> Option<Arc<dyn ExtensionIpcTransport>> {
        None
    }
}

// ---------------------------------------------------------------------------
// GoF Null Object (`NullExtensionBundle`)
// ---------------------------------------------------------------------------

/// Open-desktop Null Object bundle returning clean empty / not-installed
/// responses when no external extension pack is installed.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullExtensionBundle;

impl NullExtensionBundle {
    pub fn new() -> Self {
        Self
    }
}

impl VanguardPredictorPort for NullExtensionBundle {
    fn ingest_focus_event(&self, _event: &FocusTelemetryEvent) -> AbiResult<()> {
        Ok(())
    }

    fn predict_next(&self, _limit: usize) -> AbiResult<PredictionBatch> {
        Ok(PredictionBatch {
            predictions: Vec::new(),
            hlc: HlcStamp::new(now_unix_ms(), 0, "local"),
            model_version: "none".to_owned(),
        })
    }
}

impl StoreBrokerPort for NullExtensionBundle {
    fn search_catalog(&self, _query: &str, _limit: usize) -> AbiResult<Vec<StoreAppEntry>> {
        Ok(Vec::new())
    }

    fn install_app(
        &self,
        app_id: &str,
        _target_node: Option<&NodeId>,
    ) -> AbiResult<StoreInstallResult> {
        Ok(StoreInstallResult {
            app_id: app_id.to_owned(),
            version: String::new(),
            installed: false,
            message: Some("external store broker extension is not installed".to_owned()),
        })
    }
}

impl UpdaterServicePort for NullExtensionBundle {
    fn check_updates(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<PackageUpdateInfo>> {
        Ok(Vec::new())
    }

    fn apply_update(
        &self,
        package_id: &str,
        _target_version: Option<&str>,
    ) -> AbiResult<UpdateApplyReceipt> {
        Err(ProtocolError::UnsupportedCapability {
            node_id: "local".to_owned(),
            capability: format!("extension.updater:{package_id}"),
        })
    }
}

impl PilotKernelPort for NullExtensionBundle {
    fn run_turn(&self, _request: PilotTurnRequest) -> AbiResult<PilotTurnResponse> {
        Err(ProtocolError::UnsupportedCapability {
            node_id: "local".to_owned(),
            capability: "extension.pilot_kernel".to_owned(),
        })
    }

    fn cancel_run(&self, _run_id: &str) -> AbiResult<bool> {
        Ok(false)
    }
}

impl AudioCapabilitiesPort for NullExtensionBundle {
    fn list_profiles(&self) -> AbiResult<Value> {
        Ok(json!([]))
    }

    fn rme_status(&self, hardware_id: &str) -> AbiResult<Value> {
        Ok(json!({
            "installed": false,
            "supported": false,
            "hardwareId": hardware_id,
            "message": "external audio capabilities extension is not installed",
        }))
    }

    fn spatial_formats(&self, endpoint_id: &str) -> AbiResult<Value> {
        Ok(json!({
            "installed": false,
            "supported": false,
            "endpointId": endpoint_id,
            "formats": [],
        }))
    }

    fn endpoint_processing(&self, endpoint_id: &str) -> AbiResult<Value> {
        Ok(json!({
            "installed": false,
            "supported": false,
            "endpointId": endpoint_id,
        }))
    }

    fn vendor_info(&self, hardware_id: &str) -> AbiResult<Value> {
        Ok(json!({
            "installed": false,
            "supported": false,
            "hardwareId": hardware_id,
        }))
    }

    fn toggle_pin(&self, hardware_id: &str) -> AbiResult<Value> {
        Ok(json!({
            "installed": false,
            "supported": false,
            "hardwareId": hardware_id,
            "pinned": false,
        }))
    }
}

impl LocalAiHubPort for NullExtensionBundle {
    fn invoke(&self, _method: &str, _params: Value) -> AbiResult<Value> {
        Err(ProtocolError::UnsupportedCapability {
            node_id: "local".to_owned(),
            capability: "extension.local_ai".to_owned(),
        })
    }
}

impl MediaCastPort for NullExtensionBundle {
    fn invoke(&self, _method: &str, _params: Value) -> AbiResult<Value> {
        Err(ProtocolError::UnsupportedCapability {
            node_id: "local".to_owned(),
            capability: "extension.media".to_owned(),
        })
    }
}

impl WorkspaceHubPort for NullExtensionBundle {
    fn invoke(&self, _method: &str, _params: Value) -> AbiResult<Value> {
        Err(ProtocolError::UnsupportedCapability {
            node_id: "local".to_owned(),
            capability: "extension.workspace".to_owned(),
        })
    }
}

impl ExtensionBundleFactory for NullExtensionBundle {
    fn bundle_kind(&self) -> &'static str {
        "null"
    }

    fn create_vanguard_predictor(&self) -> Arc<dyn VanguardPredictorPort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_store_broker(&self) -> Arc<dyn StoreBrokerPort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_updater_service(&self) -> Arc<dyn UpdaterServicePort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_pilot_kernel(&self) -> Arc<dyn PilotKernelPort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_audio_capabilities(&self) -> Arc<dyn AudioCapabilitiesPort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_local_ai_hub(&self) -> Arc<dyn LocalAiHubPort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_media_cast(&self) -> Arc<dyn MediaCastPort> {
        Arc::new(NullExtensionBundle)
    }

    fn create_workspace_hub(&self) -> Arc<dyn WorkspaceHubPort> {
        Arc::new(NullExtensionBundle)
    }

    fn describe_status(&self) -> ExtensionRegistryStatus {
        ExtensionRegistryStatus {
            bundle_mode: "null".to_owned(),
            extension_pack_installed: false,
            manifest_path: None,
            manifest_present: false,
            vanguard: ExtensionPortStatus::null_status(ExtensionPortKind::Vanguard),
            store: ExtensionPortStatus::null_status(ExtensionPortKind::Store),
            updater: ExtensionPortStatus::null_status(ExtensionPortKind::Updater),
            pilot: ExtensionPortStatus::null_status(ExtensionPortKind::Pilot),
            audio: ExtensionPortStatus::null_status(ExtensionPortKind::Audio),
            local_ai: ExtensionPortStatus::null_status(ExtensionPortKind::LocalAi),
            media: ExtensionPortStatus::null_status(ExtensionPortKind::Media),
            workspace: ExtensionPortStatus::null_status(ExtensionPortKind::Workspace),
        }
    }
}

// ---------------------------------------------------------------------------
// GoF Strategy (`ExtensionIpcTransport`)
// ---------------------------------------------------------------------------

/// Callback invoked when an out-of-process extension worker pushes a JSON-RPC
/// notification (`{"method":"event","params":{"name":...,"payload":...}}`).
pub type ExtensionEventSink = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// Strategy interface for executing one bounded JSON-lines RPC call against an
/// out-of-process extension service.
pub trait ExtensionIpcTransport: Send + Sync {
    fn transport_kind(&self) -> &'static str;
    fn target_label(&self) -> String;
    fn call(&self, method: &str, params: Value) -> AbiResult<Value>;
    fn set_event_sink(&self, _sink: Option<ExtensionEventSink>) {}
}

static IPC_REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn encode_jsonrpc_line(method: &str, params: Value) -> AbiResult<(u64, String)> {
    let id = IPC_REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let envelope = JsonRpcRequest::new(id, method, params);
    let line = serde_json::to_string(&envelope).map_err(|e| ProtocolError::Internal {
        message: format!("failed to serialize extension RPC request: {e}"),
    })?;
    if line.len() > MAX_IPC_LINE_BYTES {
        return Err(ProtocolError::InvalidArgument {
            field: "params".to_owned(),
            reason: "extension RPC payload exceeds 1 MiB line budget".to_owned(),
        });
    }
    Ok((id, line))
}

fn decode_jsonrpc_line(raw: &str, operation: &str) -> AbiResult<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProtocolError::Transport {
            message: format!("empty JSON-lines response for {operation}"),
        });
    }
    let parsed: JsonRpcResponse =
        serde_json::from_str(trimmed).map_err(|e| ProtocolError::Transport {
            message: format!("malformed JSON-lines response for {operation}: {e}"),
        })?;
    if let Some(err_obj) = parsed.error {
        return Err(ProtocolError::Transport {
            message: format!(
                "extension RPC error ({}) on {operation}: {}",
                err_obj.code, err_obj.message
            ),
        });
    }
    Ok(parsed.result.unwrap_or(Value::Null))
}

/// Named-pipe JSON-lines transport strategy (`\\.\pipe\...`).
pub struct NamedPipeJsonLineTransport {
    pipe_path: String,
}

impl NamedPipeJsonLineTransport {
    pub fn new(pipe_path: impl Into<String>) -> Self {
        Self {
            pipe_path: pipe_path.into(),
        }
    }
}

impl ExtensionIpcTransport for NamedPipeJsonLineTransport {
    fn transport_kind(&self) -> &'static str {
        "named_pipe"
    }

    fn target_label(&self) -> String {
        self.pipe_path.clone()
    }

    fn call(&self, method: &str, params: Value) -> AbiResult<Value> {
        let (_id, line) = encode_jsonrpc_line(method, params)?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.pipe_path)
            .map_err(|e| ProtocolError::Transport {
                message: format!("failed to open pipe {}: {e}", self.pipe_path),
            })?;

        file.write_all(line.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.flush())
            .map_err(|e| ProtocolError::Transport {
                message: format!("failed to write pipe {}: {e}", self.pipe_path),
            })?;

        let mut reader = BufReader::new(std::io::Read::take(file, MAX_IPC_LINE_BYTES as u64));
        let mut response_line = String::new();
        reader
            .read_line(&mut response_line)
            .map_err(|e| ProtocolError::Transport {
                message: format!("failed to read pipe {}: {e}", self.pipe_path),
            })?;
        decode_jsonrpc_line(&response_line, method)
    }
}

type PendingResponseMap = Arc<Mutex<HashMap<u64, SyncSender<AbiResult<Value>>>>>;

struct PersistentWorker {
    process: Arc<Mutex<Option<crate::utils::process::ManagedPipedWorker>>>,
    stdin: std::process::ChildStdin,
    pending: PendingResponseMap,
    alive: Arc<AtomicBool>,
    shutting_down: Arc<AtomicBool>,
}

impl Drop for PersistentWorker {
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::Release);
        let owned = self.process.lock().take();
        drop(owned);
    }
}

fn is_one_shot_command(executable: &Path, base_args: &[String]) -> bool {
    let exe_name = executable
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        exe_name.as_str(),
        "cmd" | "cmd.exe" | "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
    ) {
        return base_args.iter().any(|arg| {
            let low = arg.to_ascii_lowercase();
            low == "/c" || low == "-c" || low == "-command" || low == "-file"
        });
    }
    matches!(
        executable
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("cmd" | "bat" | "ps1")
    )
}

fn is_node_sidecar(executable: &Path, base_args: &[String]) -> bool {
    let exe_name = executable
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_node = matches!(exe_name.as_str(), "node" | "node.exe");
    let has_sidecar = base_args
        .iter()
        .any(|arg| arg.to_ascii_lowercase().ends_with("sidecar-main.mjs"));
    is_node || has_sidecar
}

/// Managed worker subprocess JSON-lines transport strategy routed through
/// `crate::utils::process::spawn_managed_piped_worker` (persistent stdio loop with
/// `CREATE_NO_WINDOW` + Job Object + event push reader) or `run_managed_worker`
/// when `one_shot` is enabled.
pub struct ManagedWorkerJsonLineTransport {
    executable: PathBuf,
    base_args: Vec<String>,
    working_dir: Option<PathBuf>,
    timeout: Duration,
    one_shot: bool,
    event_sink: Arc<RwLock<Option<ExtensionEventSink>>>,
    worker: Mutex<Option<PersistentWorker>>,
}

impl ManagedWorkerJsonLineTransport {
    pub fn new(executable: PathBuf, base_args: Vec<String>, timeout: Duration) -> Self {
        let one_shot = is_one_shot_command(&executable, &base_args);
        Self {
            executable,
            base_args,
            working_dir: None,
            timeout,
            one_shot,
            event_sink: Arc::new(RwLock::new(None)),
            worker: Mutex::new(None),
        }
    }

    pub fn new_one_shot(executable: PathBuf, base_args: Vec<String>, timeout: Duration) -> Self {
        Self::new(executable, base_args, timeout).with_one_shot(true)
    }

    pub fn with_one_shot(mut self, one_shot: bool) -> Self {
        self.one_shot = one_shot;
        self
    }

    pub fn with_working_dir(mut self, working_dir: Option<PathBuf>) -> Self {
        self.working_dir = working_dir;
        self
    }

    fn spawn_persistent_worker(&self) -> AbiResult<PersistentWorker> {
        let exe_str = self.executable.to_string_lossy().into_owned();
        let mut owned_args = self.base_args.clone();
        if is_node_sidecar(&self.executable, &self.base_args)
            && !owned_args.iter().any(|arg| arg == "--rpc-stdio")
        {
            owned_args.push("--rpc-stdio".to_owned());
        }
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();

        let mut process = crate::utils::process::spawn_managed_piped_worker(
            exe_str,
            &arg_refs,
            self.working_dir.as_deref(),
        )
        .map_err(|e| ProtocolError::Transport {
            message: format!(
                "failed to spawn persistent extension worker {}: {e}",
                self.executable.display()
            ),
        })?;

        let stdin = process
            .child
            .stdin
            .take()
            .ok_or_else(|| ProtocolError::Transport {
                message: format!(
                    "extension worker {} missing piped stdin",
                    self.executable.display()
                ),
            })?;
        let stdout = process
            .child
            .stdout
            .take()
            .ok_or_else(|| ProtocolError::Transport {
                message: format!(
                    "extension worker {} missing piped stdout",
                    self.executable.display()
                ),
            })?;
        let stderr = process.child.stderr.take();

        let pending: PendingResponseMap = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let shutting_down = Arc::new(AtomicBool::new(false));
        let shared_process = Arc::new(Mutex::new(Some(process)));

        if let Some(stderr_pipe) = stderr {
            let exe_label = self.executable.display().to_string();
            let _ = std::thread::Builder::new()
                .name("ext-worker-stderr".to_owned())
                .spawn(move || {
                    let mut reader = BufReader::new(stderr_pipe);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match std::io::Read::take(&mut reader, 16 * 1024).read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let trimmed = line.trim();
                                if !trimmed.is_empty() {
                                    log::warn!("extension worker {exe_label} stderr: {trimmed}");
                                }
                            }
                        }
                    }
                });
        }

        let reader_pending = Arc::clone(&pending);
        let reader_alive = Arc::clone(&alive);
        let reader_shutting_down = Arc::clone(&shutting_down);
        let reader_process = Arc::downgrade(&shared_process);
        let reader_sink = Arc::clone(&self.event_sink);
        let exe_label = self.executable.display().to_string();
        std::thread::Builder::new()
            .name("ext-worker-stdout".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                let mut eof_reason = "EOF".to_owned();
                loop {
                    line.clear();
                    match std::io::Read::take(&mut reader, MAX_IPC_LINE_BYTES as u64)
                        .read_line(&mut line)
                    {
                        Ok(0) => break,
                        Err(err) => {
                            eof_reason = format!("read error: {err}");
                            break;
                        }
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                                log::warn!(
                                    "extension worker {exe_label} emitted non-JSON line: {trimmed}"
                                );
                                continue;
                            };

                            let has_response_payload = val.get("id").is_some_and(|v| !v.is_null())
                                && (val.get("result").is_some() || val.get("error").is_some());
                            if has_response_payload {
                                if let Some(id) = val.get("id").and_then(Value::as_u64)
                                    && let Some(tx) = reader_pending.lock().remove(&id)
                                {
                                    let outcome = if let Some(err_val) =
                                        val.get("error").filter(|v| !v.is_null())
                                    {
                                        let code = err_val
                                            .get("code")
                                            .and_then(Value::as_i64)
                                            .unwrap_or(-32000);
                                        let message = err_val
                                            .get("message")
                                            .and_then(Value::as_str)
                                            .unwrap_or("unknown extension RPC error");
                                        Err(ProtocolError::Transport {
                                            message: format!(
                                                "extension RPC error ({code}): {message}"
                                            ),
                                        })
                                    } else {
                                        Ok(val.get("result").cloned().unwrap_or(Value::Null))
                                    };
                                    let _ = tx.try_send(outcome);
                                }
                                continue;
                            }

                            if val.get("method").and_then(Value::as_str) == Some("event") {
                                let params = val.get("params");
                                if let Some(name) = params
                                    .and_then(|p| p.get("name"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                {
                                    let payload = params
                                        .and_then(|p| p.get("payload"))
                                        .cloned()
                                        .unwrap_or(Value::Null);
                                    let sink_opt = reader_sink.read().clone();
                                    if let Some(sink) = sink_opt {
                                        sink(name, payload);
                                    }
                                }
                            }
                        }
                    }
                }

                reader_alive.store(false, Ordering::Release);
                {
                    let mut map = reader_pending.lock();
                    for (_, tx) in map.drain() {
                        let _ = tx.try_send(Err(ProtocolError::Transport {
                            message: format!(
                                "extension worker {exe_label} closed stdout before responding"
                            ),
                        }));
                    }
                }

                if !reader_shutting_down.load(Ordering::Acquire) {
                    let probe_status = || -> Option<std::result::Result<Option<std::process::ExitStatus>, String>> {
                        reader_process.upgrade().and_then(|proc_arc| {
                            let mut guard = proc_arc.lock();
                            guard
                                .as_mut()
                                .map(|p| p.child.try_wait().map_err(|e| e.to_string()))
                        })
                    };
                    let mut status_res = probe_status();
                    if matches!(status_res, Some(Ok(None)))
                        && !reader_shutting_down.load(Ordering::Acquire)
                    {
                        std::thread::sleep(Duration::from_millis(5));
                        if !reader_shutting_down.load(Ordering::Acquire) {
                            status_res = probe_status();
                        }
                    }
                    if !reader_shutting_down.load(Ordering::Acquire) {
                        let exit_desc = match status_res {
                            Some(Ok(Some(status))) => format!("exit={status}"),
                            Some(Ok(None)) => "still running".to_owned(),
                            Some(Err(err)) => format!("try_wait error: {err}"),
                            None => "process dropped".to_owned(),
                        };
                        log::warn!(
                            "extension worker {exe_label} closed stdout early ({eof_reason}; {exit_desc})"
                        );
                    }
                }
            })
            .map_err(|e| ProtocolError::Transport {
                message: format!(
                    "failed to start stdout reader for {}: {e}",
                    self.executable.display()
                ),
            })?;

        Ok(PersistentWorker {
            process: shared_process,
            stdin,
            pending,
            alive,
            shutting_down,
        })
    }

    fn call_one_shot(&self, method: &str, params: Value) -> AbiResult<Value> {
        let (_id, request_line) = encode_jsonrpc_line(method, params)?;
        let exe_str = self.executable.to_string_lossy().into_owned();
        let mut owned_args: Vec<String> = self.base_args.clone();
        owned_args.push("--rpc-jsonl".to_owned());
        owned_args.push(request_line);
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();

        let output = crate::utils::process::run_managed_worker(exe_str, &arg_refs, self.timeout)
            .map_err(|e| ProtocolError::Transport {
                message: format!(
                    "failed to spawn extension worker {}: {e}",
                    self.executable.display()
                ),
            })?
            .ok_or_else(|| ProtocolError::Timeout {
                operation: method.to_owned(),
                elapsed_ms: self.timeout.as_millis() as u64,
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ProtocolError::Transport {
                message: format!(
                    "extension worker {} exited with {:?}: {}",
                    self.executable.display(),
                    output.status.code(),
                    stderr.trim()
                ),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let first_line = stdout
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        decode_jsonrpc_line(first_line, method)
    }

    fn call_persistent(&self, method: &str, params: Value) -> AbiResult<Value> {
        let (id, line) = encode_jsonrpc_line(method, params)?;

        for attempt in 0..2 {
            let (tx, rx) = sync_channel(1);
            let pending_ref = {
                let mut guard = self.worker.lock();
                let needs_spawn = guard
                    .as_ref()
                    .is_none_or(|w| !w.alive.load(Ordering::Acquire));
                if needs_spawn {
                    *guard = None;
                    *guard = Some(self.spawn_persistent_worker()?);
                }

                let worker = guard.as_mut().expect("persistent worker initialized");
                worker.pending.lock().insert(id, tx);
                let write_res = worker
                    .stdin
                    .write_all(line.as_bytes())
                    .and_then(|_| worker.stdin.write_all(b"\n"))
                    .and_then(|_| worker.stdin.flush());

                if let Err(err) = write_res {
                    worker.pending.lock().remove(&id);
                    *guard = None;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(ProtocolError::Transport {
                        message: format!(
                            "failed to write RPC `{method}` to persistent worker {}: {err}",
                            self.executable.display()
                        ),
                    });
                }

                Arc::clone(&worker.pending)
            };

            return match rx.recv_timeout(self.timeout) {
                Ok(res) => res,
                Err(RecvTimeoutError::Timeout) => {
                    pending_ref.lock().remove(&id);
                    Err(ProtocolError::Timeout {
                        operation: method.to_owned(),
                        elapsed_ms: self.timeout.as_millis() as u64,
                    })
                }
                Err(RecvTimeoutError::Disconnected) => {
                    pending_ref.lock().remove(&id);
                    Err(ProtocolError::Transport {
                        message: format!(
                            "extension worker {} disconnected while awaiting `{method}`",
                            self.executable.display()
                        ),
                    })
                }
            };
        }

        Err(ProtocolError::Transport {
            message: format!(
                "extension worker {} failed after restart for `{method}`",
                self.executable.display()
            ),
        })
    }
}

impl ExtensionIpcTransport for ManagedWorkerJsonLineTransport {
    fn transport_kind(&self) -> &'static str {
        "managed_worker"
    }

    fn target_label(&self) -> String {
        self.executable.to_string_lossy().into_owned()
    }

    fn call(&self, method: &str, params: Value) -> AbiResult<Value> {
        if self.one_shot {
            self.call_one_shot(method, params)
        } else {
            self.call_persistent(method, params)
        }
    }

    fn set_event_sink(&self, sink: Option<ExtensionEventSink>) {
        *self.event_sink.write() = sink;
    }
}

// ---------------------------------------------------------------------------
// GoF Out-of-Process Proxy (`ProcessProxyExtensionBundle`)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ProxyChannel {
    transport: Arc<dyn ExtensionIpcTransport>,
    status: ExtensionPortStatus,
}

impl ProxyChannel {
    fn call_typed<P: Serialize, R: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        params: &P,
    ) -> AbiResult<R> {
        let params_val = serde_json::to_value(params).map_err(|e| ProtocolError::Internal {
            message: format!("failed to serialize params for {method}: {e}"),
        })?;
        let result = self.transport.call(method, params_val)?;
        serde_json::from_value(result).map_err(|e| ProtocolError::Transport {
            message: format!("invalid response shape for {method}: {e}"),
        })
    }
}

pub struct ProcessProxyVanguard {
    channel: ProxyChannel,
}

impl ProcessProxyVanguard {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Vanguard,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl VanguardPredictorPort for ProcessProxyVanguard {
    fn ingest_focus_event(&self, event: &FocusTelemetryEvent) -> AbiResult<()> {
        let _: Value = self
            .channel
            .call_typed("vanguard.ingest_focus_event", event)?;
        Ok(())
    }

    fn predict_next(&self, limit: usize) -> AbiResult<PredictionBatch> {
        self.channel
            .call_typed("vanguard.predict_next", &json!({ "limit": limit }))
    }
}

pub struct ProcessProxyStoreBroker {
    channel: ProxyChannel,
}

impl ProcessProxyStoreBroker {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Store,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl StoreBrokerPort for ProcessProxyStoreBroker {
    fn search_catalog(&self, query: &str, limit: usize) -> AbiResult<Vec<StoreAppEntry>> {
        self.channel.call_typed(
            "store.search_catalog",
            &json!({ "query": query, "limit": limit }),
        )
    }

    fn install_app(
        &self,
        app_id: &str,
        target_node: Option<&NodeId>,
    ) -> AbiResult<StoreInstallResult> {
        self.channel.call_typed(
            "store.install_app",
            &json!({ "app_id": app_id, "target_node": target_node }),
        )
    }
}

pub struct ProcessProxyUpdaterService {
    channel: ProxyChannel,
}

impl ProcessProxyUpdaterService {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Updater,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl UpdaterServicePort for ProcessProxyUpdaterService {
    fn check_updates(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<PackageUpdateInfo>> {
        self.channel
            .call_typed("updater.check_updates", &json!({ "node_id": node_id }))
    }

    fn apply_update(
        &self,
        package_id: &str,
        target_version: Option<&str>,
    ) -> AbiResult<UpdateApplyReceipt> {
        self.channel.call_typed(
            "updater.apply_update",
            &json!({ "package_id": package_id, "target_version": target_version }),
        )
    }
}

pub struct ProcessProxyPilotKernel {
    channel: ProxyChannel,
}

impl ProcessProxyPilotKernel {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Pilot,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl PilotKernelPort for ProcessProxyPilotKernel {
    fn run_turn(&self, request: PilotTurnRequest) -> AbiResult<PilotTurnResponse> {
        self.channel.call_typed("pilot.run_turn", &request)
    }

    fn cancel_run(&self, run_id: &str) -> AbiResult<bool> {
        self.channel
            .call_typed("pilot.cancel_run", &json!({ "run_id": run_id }))
    }
}

pub struct ProcessProxyAudioCapabilities {
    channel: ProxyChannel,
}

impl ProcessProxyAudioCapabilities {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Audio,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl AudioCapabilitiesPort for ProcessProxyAudioCapabilities {
    fn list_profiles(&self) -> AbiResult<Value> {
        self.channel.transport.call("audio.list_profiles", json!({}))
    }

    fn rme_status(&self, hardware_id: &str) -> AbiResult<Value> {
        self.channel
            .transport
            .call("audio.rme_status", json!({ "hardware_id": hardware_id }))
    }

    fn spatial_formats(&self, endpoint_id: &str) -> AbiResult<Value> {
        self.channel
            .transport
            .call("audio.spatial_formats", json!({ "endpoint_id": endpoint_id }))
    }

    fn endpoint_processing(&self, endpoint_id: &str) -> AbiResult<Value> {
        self.channel
            .transport
            .call("audio.endpoint_processing", json!({ "endpoint_id": endpoint_id }))
    }

    fn vendor_info(&self, hardware_id: &str) -> AbiResult<Value> {
        self.channel
            .transport
            .call("audio.vendor_info", json!({ "hardware_id": hardware_id }))
    }

    fn toggle_pin(&self, hardware_id: &str) -> AbiResult<Value> {
        self.channel
            .transport
            .call("audio.toggle_pin", json!({ "hardware_id": hardware_id }))
    }
}

pub struct ProcessProxyLocalAiHub {
    channel: ProxyChannel,
}

impl ProcessProxyLocalAiHub {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::LocalAi,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl LocalAiHubPort for ProcessProxyLocalAiHub {
    fn invoke(&self, method: &str, params: Value) -> AbiResult<Value> {
        self.channel.transport.call(method, params)
    }
}

pub struct ProcessProxyMediaCast {
    channel: ProxyChannel,
}

impl ProcessProxyMediaCast {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Media,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl MediaCastPort for ProcessProxyMediaCast {
    fn invoke(&self, method: &str, params: Value) -> AbiResult<Value> {
        self.channel.transport.call(method, params)
    }
}

pub struct ProcessProxyWorkspaceHub {
    channel: ProxyChannel,
}

impl ProcessProxyWorkspaceHub {
    pub fn new(
        transport: Arc<dyn ExtensionIpcTransport>,
        id: String,
        version: Option<String>,
    ) -> Self {
        let status = ExtensionPortStatus {
            port: ExtensionPortKind::Workspace,
            installed: true,
            mode: "process_proxy".to_owned(),
            id: Some(id),
            version,
            transport: Some(transport.transport_kind().to_owned()),
            target: Some(transport.target_label()),
        };
        Self {
            channel: ProxyChannel { transport, status },
        }
    }
}

impl WorkspaceHubPort for ProcessProxyWorkspaceHub {
    fn invoke(&self, method: &str, params: Value) -> AbiResult<Value> {
        self.channel.transport.call(method, params)
    }
}

/// Out-of-process GoF Proxy + Abstract Factory bundle. Each port resolves from
/// `extensions.json` or sibling executables and falls back per-port to
/// `NullExtensionBundle` if that particular external binary is absent.
pub struct ProcessProxyExtensionBundle {
    vanguard: Arc<dyn VanguardPredictorPort>,
    store: Arc<dyn StoreBrokerPort>,
    updater: Arc<dyn UpdaterServicePort>,
    pilot: Arc<dyn PilotKernelPort>,
    audio: Arc<dyn AudioCapabilitiesPort>,
    local_ai: Arc<dyn LocalAiHubPort>,
    media: Arc<dyn MediaCastPort>,
    workspace: Arc<dyn WorkspaceHubPort>,
    transports: [Option<Arc<dyn ExtensionIpcTransport>>; 8],
    status: ExtensionRegistryStatus,
}

impl ProcessProxyExtensionBundle {
    /// Discover extensions from the default `%APPDATA%\com.naios.nai-os\extensions`
    /// directory and the current executable's sibling and parent directories.
    pub fn discover_default() -> Self {
        let extensions_dir = default_extensions_dir();
        let mut sibling_dirs = Vec::new();
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            sibling_dirs.push(parent.to_path_buf());
            if let Some(grandparent) = parent.parent() {
                sibling_dirs.push(grandparent.to_path_buf());
            }
        }
        if let Some(ref ext_dir) = extensions_dir {
            sibling_dirs.push(ext_dir.clone());
            sibling_dirs.push(ext_dir.join("bin"));
        }
        Self::discover(extensions_dir.as_deref(), &sibling_dirs)
    }

    /// Discover extensions deterministically from an explicit `extensions_dir`
    /// (containing `extensions.json`) and candidate `sibling_dirs`.
    pub fn discover(extensions_dir: Option<&Path>, sibling_dirs: &[PathBuf]) -> Self {
        let resolved_manifest = find_manifest_path(extensions_dir, sibling_dirs);
        let manifest_dir = resolved_manifest
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf);
        let reported_manifest_path = resolved_manifest
            .clone()
            .or_else(|| extensions_dir.map(|d| d.join("extensions.json")));

        let (manifest, manifest_present) = match resolved_manifest.as_ref() {
            Some(path) if path.is_file() => match ExtensionManifest::load_from_path(path) {
                Ok(m) => (m, true),
                Err(err) => {
                    log::warn!(
                        "Failed to parse extension manifest {}: {err}; falling back to sibling discovery",
                        path.display()
                    );
                    (ExtensionManifest::default(), true)
                }
            },
            _ => (ExtensionManifest::default(), false),
        };

        let resolved_vanguard = resolve_port_transport(
            ExtensionPortKind::Vanguard,
            manifest.spec_for(ExtensionPortKind::Vanguard),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_store = resolve_port_transport(
            ExtensionPortKind::Store,
            manifest.spec_for(ExtensionPortKind::Store),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_updater = resolve_port_transport(
            ExtensionPortKind::Updater,
            manifest.spec_for(ExtensionPortKind::Updater),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_pilot = resolve_port_transport(
            ExtensionPortKind::Pilot,
            manifest.spec_for(ExtensionPortKind::Pilot),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_audio = resolve_port_transport(
            ExtensionPortKind::Audio,
            manifest.spec_for(ExtensionPortKind::Audio),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_local_ai = resolve_port_transport(
            ExtensionPortKind::LocalAi,
            manifest.spec_for(ExtensionPortKind::LocalAi),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_media = resolve_port_transport(
            ExtensionPortKind::Media,
            manifest.spec_for(ExtensionPortKind::Media),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );
        let resolved_workspace = resolve_port_transport(
            ExtensionPortKind::Workspace,
            manifest.spec_for(ExtensionPortKind::Workspace),
            manifest_dir.as_deref().or(extensions_dir),
            extensions_dir,
            sibling_dirs,
        );

        let vanguard_tx = resolved_vanguard.as_ref().map(|(t, _, _)| Arc::clone(t));
        let store_tx = resolved_store.as_ref().map(|(t, _, _)| Arc::clone(t));
        let updater_tx = resolved_updater.as_ref().map(|(t, _, _)| Arc::clone(t));
        let pilot_tx = resolved_pilot.as_ref().map(|(t, _, _)| Arc::clone(t));
        let audio_tx = resolved_audio.as_ref().map(|(t, _, _)| Arc::clone(t));
        let local_ai_tx = resolved_local_ai.as_ref().map(|(t, _, _)| Arc::clone(t));
        let media_tx = resolved_media.as_ref().map(|(t, _, _)| Arc::clone(t));
        let workspace_tx = resolved_workspace.as_ref().map(|(t, _, _)| Arc::clone(t));

        let (vanguard, vanguard_status): (Arc<dyn VanguardPredictorPort>, ExtensionPortStatus) =
            match resolved_vanguard {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyVanguard::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Vanguard),
                ),
            };

        let (store, store_status): (Arc<dyn StoreBrokerPort>, ExtensionPortStatus) =
            match resolved_store {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyStoreBroker::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Store),
                ),
            };

        let (updater, updater_status): (Arc<dyn UpdaterServicePort>, ExtensionPortStatus) =
            match resolved_updater {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyUpdaterService::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Updater),
                ),
            };

        let (pilot, pilot_status): (Arc<dyn PilotKernelPort>, ExtensionPortStatus) =
            match resolved_pilot {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyPilotKernel::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Pilot),
                ),
            };

        let (audio, audio_status): (Arc<dyn AudioCapabilitiesPort>, ExtensionPortStatus) =
            match resolved_audio {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyAudioCapabilities::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Audio),
                ),
            };

        let (local_ai, local_ai_status): (Arc<dyn LocalAiHubPort>, ExtensionPortStatus) =
            match resolved_local_ai {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyLocalAiHub::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::LocalAi),
                ),
            };

        let (media, media_status): (Arc<dyn MediaCastPort>, ExtensionPortStatus) =
            match resolved_media {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyMediaCast::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Media),
                ),
            };

        let (workspace, workspace_status): (Arc<dyn WorkspaceHubPort>, ExtensionPortStatus) =
            match resolved_workspace {
                Some((transport, id, version)) => {
                    let proxy = ProcessProxyWorkspaceHub::new(transport, id, version);
                    let st = proxy.channel.status.clone();
                    (Arc::new(proxy), st)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Workspace),
                ),
            };

        let any_installed = vanguard_status.installed
            || store_status.installed
            || updater_status.installed
            || pilot_status.installed
            || audio_status.installed
            || local_ai_status.installed
            || media_status.installed
            || workspace_status.installed;

        let status = ExtensionRegistryStatus {
            bundle_mode: if any_installed {
                "process_proxy".to_owned()
            } else {
                "null".to_owned()
            },
            extension_pack_installed: any_installed,
            manifest_path: reported_manifest_path.map(|p| p.to_string_lossy().into_owned()),
            manifest_present,
            vanguard: vanguard_status,
            store: store_status,
            updater: updater_status,
            pilot: pilot_status,
            audio: audio_status,
            local_ai: local_ai_status,
            media: media_status,
            workspace: workspace_status,
        };

        Self {
            vanguard,
            store,
            updater,
            pilot,
            audio,
            local_ai,
            media,
            workspace,
            transports: [
                vanguard_tx,
                store_tx,
                updater_tx,
                pilot_tx,
                audio_tx,
                local_ai_tx,
                media_tx,
                workspace_tx,
            ],
            status,
        }
    }

    /// Construct a `ProcessProxyExtensionBundle` with explicit transport strategies
    /// (used for testing RPC encoding/dispatch without spawning external binaries).
    pub fn from_transports(
        vanguard: Option<Arc<dyn ExtensionIpcTransport>>,
        store: Option<Arc<dyn ExtensionIpcTransport>>,
        updater: Option<Arc<dyn ExtensionIpcTransport>>,
        pilot: Option<Arc<dyn ExtensionIpcTransport>>,
    ) -> Self {
        Self::from_transports_with_audio(vanguard, store, updater, pilot, None)
    }

    /// Construct a `ProcessProxyExtensionBundle` with explicit transport strategies
    /// across five extension ports including `audio`.
    pub fn from_transports_with_audio(
        vanguard: Option<Arc<dyn ExtensionIpcTransport>>,
        store: Option<Arc<dyn ExtensionIpcTransport>>,
        updater: Option<Arc<dyn ExtensionIpcTransport>>,
        pilot: Option<Arc<dyn ExtensionIpcTransport>>,
        audio: Option<Arc<dyn ExtensionIpcTransport>>,
    ) -> Self {
        Self::from_all_transports(
            vanguard,
            store,
            updater,
            pilot,
            audio,
            None,
            None,
            None,
        )
    }

    /// Construct a `ProcessProxyExtensionBundle` with explicit transport strategies
    /// across all eight extension ports.
    #[allow(clippy::too_many_arguments)]
    pub fn from_all_transports(
        vanguard: Option<Arc<dyn ExtensionIpcTransport>>,
        store: Option<Arc<dyn ExtensionIpcTransport>>,
        updater: Option<Arc<dyn ExtensionIpcTransport>>,
        pilot: Option<Arc<dyn ExtensionIpcTransport>>,
        audio: Option<Arc<dyn ExtensionIpcTransport>>,
        local_ai: Option<Arc<dyn ExtensionIpcTransport>>,
        media: Option<Arc<dyn ExtensionIpcTransport>>,
        workspace: Option<Arc<dyn ExtensionIpcTransport>>,
    ) -> Self {
        let vanguard_tx = vanguard.clone();
        let store_tx = store.clone();
        let updater_tx = updater.clone();
        let pilot_tx = pilot.clone();
        let audio_tx = audio.clone();
        let local_ai_tx = local_ai.clone();
        let media_tx = media.clone();
        let workspace_tx = workspace.clone();

        let (vanguard_port, vanguard_status): (
            Arc<dyn VanguardPredictorPort>,
            ExtensionPortStatus,
        ) = match vanguard {
            Some(t) => {
                let p = ProcessProxyVanguard::new(t, "test-predictor".to_owned(), None);
                let s = p.channel.status.clone();
                (Arc::new(p), s)
            }
            None => (
                Arc::new(NullExtensionBundle),
                ExtensionPortStatus::null_status(ExtensionPortKind::Vanguard),
            ),
        };

        let (store_port, store_status): (Arc<dyn StoreBrokerPort>, ExtensionPortStatus) =
            match store {
                Some(t) => {
                    let p = ProcessProxyStoreBroker::new(t, "test-store".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Store),
                ),
            };

        let (updater_port, updater_status): (Arc<dyn UpdaterServicePort>, ExtensionPortStatus) =
            match updater {
                Some(t) => {
                    let p = ProcessProxyUpdaterService::new(t, "test-updater".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Updater),
                ),
            };

        let (pilot_port, pilot_status): (Arc<dyn PilotKernelPort>, ExtensionPortStatus) =
            match pilot {
                Some(t) => {
                    let p = ProcessProxyPilotKernel::new(t, "test-pilot".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Pilot),
                ),
            };

        let (audio_port, audio_status): (Arc<dyn AudioCapabilitiesPort>, ExtensionPortStatus) =
            match audio {
                Some(t) => {
                    let p = ProcessProxyAudioCapabilities::new(t, "test-audio".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Audio),
                ),
            };

        let (local_ai_port, local_ai_status): (Arc<dyn LocalAiHubPort>, ExtensionPortStatus) =
            match local_ai {
                Some(t) => {
                    let p = ProcessProxyLocalAiHub::new(t, "test-local-ai".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::LocalAi),
                ),
            };

        let (media_port, media_status): (Arc<dyn MediaCastPort>, ExtensionPortStatus) =
            match media {
                Some(t) => {
                    let p = ProcessProxyMediaCast::new(t, "test-media".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Media),
                ),
            };

        let (workspace_port, workspace_status): (Arc<dyn WorkspaceHubPort>, ExtensionPortStatus) =
            match workspace {
                Some(t) => {
                    let p = ProcessProxyWorkspaceHub::new(t, "test-workspace".to_owned(), None);
                    let s = p.channel.status.clone();
                    (Arc::new(p), s)
                }
                None => (
                    Arc::new(NullExtensionBundle),
                    ExtensionPortStatus::null_status(ExtensionPortKind::Workspace),
                ),
            };

        let any_installed = vanguard_status.installed
            || store_status.installed
            || updater_status.installed
            || pilot_status.installed
            || audio_status.installed
            || local_ai_status.installed
            || media_status.installed
            || workspace_status.installed;

        Self {
            vanguard: vanguard_port,
            store: store_port,
            updater: updater_port,
            pilot: pilot_port,
            audio: audio_port,
            local_ai: local_ai_port,
            media: media_port,
            workspace: workspace_port,
            transports: [
                vanguard_tx,
                store_tx,
                updater_tx,
                pilot_tx,
                audio_tx,
                local_ai_tx,
                media_tx,
                workspace_tx,
            ],
            status: ExtensionRegistryStatus {
                bundle_mode: if any_installed {
                    "process_proxy".to_owned()
                } else {
                    "null".to_owned()
                },
                extension_pack_installed: any_installed,
                manifest_path: None,
                manifest_present: false,
                vanguard: vanguard_status,
                store: store_status,
                updater: updater_status,
                pilot: pilot_status,
                audio: audio_status,
                local_ai: local_ai_status,
                media: media_status,
                workspace: workspace_status,
            },
        }
    }
}

impl ExtensionBundleFactory for ProcessProxyExtensionBundle {
    fn bundle_kind(&self) -> &'static str {
        if self.status.extension_pack_installed {
            "process_proxy"
        } else {
            "null"
        }
    }

    fn create_vanguard_predictor(&self) -> Arc<dyn VanguardPredictorPort> {
        Arc::clone(&self.vanguard)
    }

    fn create_store_broker(&self) -> Arc<dyn StoreBrokerPort> {
        Arc::clone(&self.store)
    }

    fn create_updater_service(&self) -> Arc<dyn UpdaterServicePort> {
        Arc::clone(&self.updater)
    }

    fn create_pilot_kernel(&self) -> Arc<dyn PilotKernelPort> {
        Arc::clone(&self.pilot)
    }

    fn create_audio_capabilities(&self) -> Arc<dyn AudioCapabilitiesPort> {
        Arc::clone(&self.audio)
    }

    fn create_local_ai_hub(&self) -> Arc<dyn LocalAiHubPort> {
        Arc::clone(&self.local_ai)
    }

    fn create_media_cast(&self) -> Arc<dyn MediaCastPort> {
        Arc::clone(&self.media)
    }

    fn create_workspace_hub(&self) -> Arc<dyn WorkspaceHubPort> {
        Arc::clone(&self.workspace)
    }

    fn describe_status(&self) -> ExtensionRegistryStatus {
        self.status.clone()
    }

    fn raw_transport(&self, kind: ExtensionPortKind) -> Option<Arc<dyn ExtensionIpcTransport>> {
        self.transports[kind.slot_index()].clone()
    }
}

// ---------------------------------------------------------------------------
// Registry Singleton (`NaiExtensionRegistry`)
// ---------------------------------------------------------------------------

/// Runtime GoF Extension Registry holding active `nai-desk-abi` extension ports.
///
/// Defaults to auto-discovery (`ProcessProxyExtensionBundle::discover_default()`),
/// seamlessly falling back to `NullExtensionBundle` when no external pack is
/// installed. Supports explicit factory injection and hot-reload.
pub struct NaiExtensionRegistry {
    vanguard: RwLock<Arc<dyn VanguardPredictorPort>>,
    store: RwLock<Arc<dyn StoreBrokerPort>>,
    updater: RwLock<Arc<dyn UpdaterServicePort>>,
    pilot: RwLock<Arc<dyn PilotKernelPort>>,
    audio: RwLock<Arc<dyn AudioCapabilitiesPort>>,
    local_ai: RwLock<Arc<dyn LocalAiHubPort>>,
    media: RwLock<Arc<dyn MediaCastPort>>,
    workspace: RwLock<Arc<dyn WorkspaceHubPort>>,
    transports: RwLock<[Option<Arc<dyn ExtensionIpcTransport>>; 8]>,
    status: RwLock<ExtensionRegistryStatus>,
    custom_bundle: RwLock<Option<Arc<dyn ExtensionBundleFactory>>>,
    event_sink: RwLock<Option<ExtensionEventSink>>,
}

impl NaiExtensionRegistry {
    /// Process-wide singleton instance.
    pub fn instance() -> &'static Self {
        static REGISTRY: LazyLock<NaiExtensionRegistry> =
            LazyLock::new(NaiExtensionRegistry::discover_default);
        &REGISTRY
    }

    /// Build a registry from an Abstract Factory (`NullExtensionBundle` or
    /// `ProcessProxyExtensionBundle`).
    pub fn from_factory(factory: &dyn ExtensionBundleFactory) -> Self {
        Self {
            vanguard: RwLock::new(factory.create_vanguard_predictor()),
            store: RwLock::new(factory.create_store_broker()),
            updater: RwLock::new(factory.create_updater_service()),
            pilot: RwLock::new(factory.create_pilot_kernel()),
            audio: RwLock::new(factory.create_audio_capabilities()),
            local_ai: RwLock::new(factory.create_local_ai_hub()),
            media: RwLock::new(factory.create_media_cast()),
            workspace: RwLock::new(factory.create_workspace_hub()),
            transports: RwLock::new([
                factory.raw_transport(ExtensionPortKind::Vanguard),
                factory.raw_transport(ExtensionPortKind::Store),
                factory.raw_transport(ExtensionPortKind::Updater),
                factory.raw_transport(ExtensionPortKind::Pilot),
                factory.raw_transport(ExtensionPortKind::Audio),
                factory.raw_transport(ExtensionPortKind::LocalAi),
                factory.raw_transport(ExtensionPortKind::Media),
                factory.raw_transport(ExtensionPortKind::Workspace),
            ]),
            status: RwLock::new(factory.describe_status()),
            custom_bundle: RwLock::new(None),
            event_sink: RwLock::new(None),
        }
    }

    /// Construct a registry using default `%APPDATA%` + sibling discovery.
    pub fn discover_default() -> Self {
        let bundle = ProcessProxyExtensionBundle::discover_default();
        if bundle.status.extension_pack_installed || bundle.status.manifest_present {
            Self::from_factory(&bundle)
        } else {
            let mut status = NullExtensionBundle.describe_status();
            status.manifest_path = bundle.status.manifest_path;
            let mut reg = Self::from_factory(&NullExtensionBundle);
            *reg.status.get_mut() = status;
            reg
        }
    }

    /// Register or clear the process-wide event sink used by persistent extension
    /// workers to push real-time notifications back to the host.
    pub fn set_event_sink(&self, sink: Option<ExtensionEventSink>) {
        *self.event_sink.write() = sink.clone();
        let transports = self.transports.read();
        for tx in transports.iter().flatten() {
            tx.set_event_sink(sink.clone());
        }
    }

    /// Swap active extension ports using a supplied Abstract Factory.
    pub fn apply_factory(&self, factory: &dyn ExtensionBundleFactory) {
        let next_transports = [
            factory.raw_transport(ExtensionPortKind::Vanguard),
            factory.raw_transport(ExtensionPortKind::Store),
            factory.raw_transport(ExtensionPortKind::Updater),
            factory.raw_transport(ExtensionPortKind::Pilot),
            factory.raw_transport(ExtensionPortKind::Audio),
            factory.raw_transport(ExtensionPortKind::LocalAi),
            factory.raw_transport(ExtensionPortKind::Media),
            factory.raw_transport(ExtensionPortKind::Workspace),
        ];
        let sink = self.event_sink.read().clone();
        if sink.is_some() {
            for tx in next_transports.iter().flatten() {
                tx.set_event_sink(sink.clone());
            }
        }
        *self.vanguard.write() = factory.create_vanguard_predictor();
        *self.store.write() = factory.create_store_broker();
        *self.updater.write() = factory.create_updater_service();
        *self.pilot.write() = factory.create_pilot_kernel();
        *self.audio.write() = factory.create_audio_capabilities();
        *self.local_ai.write() = factory.create_local_ai_hub();
        *self.media.write() = factory.create_media_cast();
        *self.workspace.write() = factory.create_workspace_hub();
        *self.transports.write() = next_transports;
        *self.status.write() = factory.describe_status();
    }

    /// Dynamically register an in-process or out-of-process custom
    /// `ExtensionBundleFactory`, enabling features or OS bundles to move
    /// cleanly between in-process and external extension bundles at runtime.
    pub fn register_custom_bundle(&self, factory: Arc<dyn ExtensionBundleFactory>) {
        self.apply_factory(factory.as_ref());
        *self.custom_bundle.write() = Some(factory);
    }

    /// Clear any dynamically registered custom bundle and restore the
    /// auto-discovered `%APPDATA%` / sibling extension state (or `NullExtensionBundle`).
    pub fn reset_to_discovered(&self) -> ExtensionRegistryStatus {
        *self.custom_bundle.write() = None;
        self.reload()
    }

    /// Whether a custom `ExtensionBundleFactory` is currently registered.
    pub fn has_custom_bundle(&self) -> bool {
        self.custom_bundle.read().is_some()
    }

    /// Re-run discovery and refresh active ports atomically.
    pub fn reload(&self) -> ExtensionRegistryStatus {
        *self.custom_bundle.write() = None;
        let bundle = ProcessProxyExtensionBundle::discover_default();
        if bundle.status.extension_pack_installed || bundle.status.manifest_present {
            self.apply_factory(&bundle);
        } else {
            let mut status = NullExtensionBundle.describe_status();
            status.manifest_path = bundle.status.manifest_path;
            self.apply_factory(&NullExtensionBundle);
            *self.status.write() = status;
        }
        self.status()
    }

    pub fn vanguard(&self) -> Arc<dyn VanguardPredictorPort> {
        Arc::clone(&self.vanguard.read())
    }

    pub fn store(&self) -> Arc<dyn StoreBrokerPort> {
        Arc::clone(&self.store.read())
    }

    pub fn updater(&self) -> Arc<dyn UpdaterServicePort> {
        Arc::clone(&self.updater.read())
    }

    pub fn pilot(&self) -> Arc<dyn PilotKernelPort> {
        Arc::clone(&self.pilot.read())
    }

    pub fn audio(&self) -> Arc<dyn AudioCapabilitiesPort> {
        Arc::clone(&self.audio.read())
    }

    pub fn local_ai(&self) -> Arc<dyn LocalAiHubPort> {
        Arc::clone(&self.local_ai.read())
    }

    pub fn media(&self) -> Arc<dyn MediaCastPort> {
        Arc::clone(&self.media.read())
    }

    pub fn workspace(&self) -> Arc<dyn WorkspaceHubPort> {
        Arc::clone(&self.workspace.read())
    }

    /// Forward a raw JSON-RPC call to an active extension port when a raw
    /// transport is bound (returns `UnsupportedCapability` under `NullExtensionBundle`).
    pub fn call_port_raw(
        &self,
        kind: ExtensionPortKind,
        method: &str,
        params: Value,
    ) -> AbiResult<Value> {
        let tx = self.transports.read()[kind.slot_index()].clone();
        match tx {
            Some(transport) => transport.call(method, params),
            None => Err(ProtocolError::UnsupportedCapability {
                node_id: "local".to_owned(),
                capability: kind.capability_name().to_owned(),
            }),
        }
    }

    pub fn status(&self) -> ExtensionRegistryStatus {
        self.status.read().clone()
    }

    pub fn ingest_focus_event(&self, event: &FocusTelemetryEvent) -> AbiResult<()> {
        self.vanguard().ingest_focus_event(event)
    }

    pub fn predict_next(&self, limit: usize) -> AbiResult<PredictionBatch> {
        self.vanguard().predict_next(limit)
    }

    pub fn search_store_catalog(&self, query: &str, limit: usize) -> AbiResult<Vec<StoreAppEntry>> {
        self.store().search_catalog(query, limit)
    }
}

// ---------------------------------------------------------------------------
// Discovery & Time Helpers
// ---------------------------------------------------------------------------

pub fn default_extensions_dir() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("NAI_EXTENSIONS_DIR")
        && !override_dir.is_empty()
    {
        return Some(PathBuf::from(override_dir));
    }
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(|appdata| {
            PathBuf::from(appdata)
                .join(EXTENSION_APP_DIR_NAME)
                .join("extensions")
        })
}

fn find_manifest_path(extensions_dir: Option<&Path>, sibling_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(ext_dir) = extensions_dir {
        let candidate = ext_dir.join("extensions.json");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for dir in sibling_dirs {
        let direct = dir.join("extensions.json");
        if direct.is_file() {
            return Some(direct);
        }
        if let Some(parent) = dir.parent() {
            let parent_candidate = parent.join("extensions.json");
            if parent_candidate.is_file() {
                return Some(parent_candidate);
            }
        }
    }
    None
}

fn resolve_port_transport(
    kind: ExtensionPortKind,
    manifest_spec: Option<&ExtensionServiceSpec>,
    manifest_dir: Option<&Path>,
    extensions_dir: Option<&Path>,
    sibling_dirs: &[PathBuf],
) -> Option<(Arc<dyn ExtensionIpcTransport>, String, Option<String>)> {
    let working_dir = manifest_dir
        .map(Path::to_path_buf)
        .or_else(|| extensions_dir.map(Path::to_path_buf))
        .or_else(|| sibling_dirs.first().cloned());

    if let Some(spec) = manifest_spec {
        if !spec.enabled {
            return None;
        }
        if let Some(pipe) = spec
            .pipe
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            if is_valid_pipe_name(pipe) {
                return Some((
                    Arc::new(NamedPipeJsonLineTransport::new(pipe)),
                    spec.id.clone(),
                    spec.version.clone(),
                ));
            }
            log::warn!("Ignoring invalid extension pipe `{pipe}` for {:?}", kind);
        }
        if let Some(exe) = spec.executable.as_ref() {
            if let Some(resolved) =
                resolve_executable_path(exe, manifest_dir, extensions_dir, sibling_dirs)
            {
                let resolved_args =
                    resolve_arg_paths(&spec.args, manifest_dir, extensions_dir, sibling_dirs);
                return Some((
                    Arc::new(
                        ManagedWorkerJsonLineTransport::new(
                            resolved,
                            resolved_args,
                            spec.effective_timeout(),
                        )
                        .with_working_dir(working_dir),
                    ),
                    spec.id.clone(),
                    spec.version.clone(),
                ));
            }
        }
        return None;
    }

    // Sibling executable discovery when no explicit manifest entry exists.
    let sibling_name = kind.sibling_executable_name();
    for dir in sibling_dirs {
        let candidate = dir.join(sibling_name);
        if candidate.is_file() {
            return Some((
                Arc::new(
                    ManagedWorkerJsonLineTransport::new(
                        candidate,
                        Vec::new(),
                        Duration::from_millis(DEFAULT_IPC_TIMEOUT_MS),
                    )
                    .with_working_dir(working_dir.clone()),
                ),
                sibling_name.trim_end_matches(".exe").to_owned(),
                None,
            ));
        }
    }

    None
}

pub(super) fn is_valid_pipe_name(pipe: &str) -> bool {
    !pipe.contains('\0')
        && (pipe.starts_with(r"\\.\pipe\") || pipe.starts_with(r"\\?\pipe\"))
}

fn is_bare_program_name(raw: &Path) -> bool {
    let mut components = raw.components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn resolve_executable_path(
    raw: &Path,
    manifest_dir: Option<&Path>,
    extensions_dir: Option<&Path>,
    sibling_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if raw.as_os_str().is_empty() {
        return None;
    }
    if raw.is_absolute() {
        return raw.is_file().then(|| raw.to_path_buf());
    }
    for base in manifest_dir.into_iter().chain(extensions_dir) {
        let candidate = base.join(raw);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for dir in sibling_dirs {
        let candidate = dir.join(raw);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if is_bare_program_name(raw)
        && let Some(path_var) = std::env::var_os("PATH")
    {
        for dir in std::env::split_paths(&path_var) {
            let direct = dir.join(raw);
            if direct.is_file() {
                return Some(direct);
            }
            #[cfg(windows)]
            if raw.extension().is_none() {
                let with_exe = dir.join(raw.with_extension("exe"));
                if with_exe.is_file() {
                    return Some(with_exe);
                }
            }
        }
    }
    None
}

fn resolve_arg_paths(
    args: &[String],
    manifest_dir: Option<&Path>,
    extensions_dir: Option<&Path>,
    sibling_dirs: &[PathBuf],
) -> Vec<String> {
    args.iter()
        .map(|arg| {
            let trimmed = arg.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.starts_with('/') {
                return arg.clone();
            }
            let p = Path::new(trimmed);
            if p.is_absolute() {
                return arg.clone();
            }
            for base in manifest_dir
                .into_iter()
                .chain(extensions_dir)
                .chain(sibling_dirs.iter().map(PathBuf::as_path))
            {
                let candidate = base.join(p);
                if candidate.exists() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
            arg.clone()
        })
        .collect()
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[allow(dead_code)]
fn _abi_error_anchor(_err: AbiError) {}

#[cfg(test)]
mod tests {
    use super::*;
    use nai_desk_abi::desk::SurfaceId;
    use nai_desk_abi::services::PredictedSurface;
    use std::sync::Mutex;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let unique = format!(
            "nai-ext-test-{tag}-{}-{}",
            std::process::id(),
            now_unix_ms()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn null_extension_bundle_provides_clean_open_desktop_fallbacks() {
        let registry = NaiExtensionRegistry::from_factory(&NullExtensionBundle);
        let status = registry.status();
        assert_eq!(status.bundle_mode, "null");
        assert!(!status.extension_pack_installed);
        assert!(!status.vanguard.installed);
        assert!(!status.store.installed);
        assert!(!status.updater.installed);
        assert!(!status.pilot.installed);
        assert!(!status.audio.installed);
        assert!(!status.local_ai.installed);
        assert!(!status.media.installed);
        assert!(!status.workspace.installed);

        let local_ai_err = registry
            .local_ai()
            .invoke("local_ai.models", json!({}))
            .expect_err("NullObject local_ai fails cleanly with UnsupportedCapability");
        assert!(matches!(
            local_ai_err,
            ProtocolError::UnsupportedCapability { .. }
        ));
        let media_err = registry
            .media()
            .invoke("media.cast_status", json!({}))
            .expect_err("NullObject media fails cleanly with UnsupportedCapability");
        assert!(matches!(
            media_err,
            ProtocolError::UnsupportedCapability { .. }
        ));
        let workspace_err = registry
            .workspace()
            .invoke("workspace.activities", json!({}))
            .expect_err("NullObject workspace fails cleanly with UnsupportedCapability");
        assert!(matches!(
            workspace_err,
            ProtocolError::UnsupportedCapability { .. }
        ));

        let focus = FocusTelemetryEvent {
            node_id: NodeId::local(),
            surface_id: SurfaceId::new("0x1234"),
            app_id: "code.exe".to_owned(),
            title: "Editor".to_owned(),
            workspace_id: None,
            monitor_id: None,
            hlc: HlcStamp::new(1000, 0, "local"),
        };
        registry
            .vanguard()
            .ingest_focus_event(&focus)
            .expect("NullObject ingest_focus_event is a clean no-op");

        let batch = registry
            .predict_next(5)
            .expect("NullObject predict_next returns empty batch");
        assert!(batch.predictions.is_empty());
        assert_eq!(batch.model_version, "none");

        let catalog = registry
            .search_store_catalog("freecad", 10)
            .expect("NullObject search_catalog returns empty list");
        assert!(catalog.is_empty());

        let install = registry
            .store()
            .install_app("freecad", None)
            .expect("NullObject install_app returns structured not-installed result");
        assert!(!install.installed);
        assert!(install.message.is_some());

        let updates = registry
            .updater()
            .check_updates(None)
            .expect("NullObject check_updates returns empty list");
        assert!(updates.is_empty());

        let apply_err = registry
            .updater()
            .apply_update("dock", None)
            .expect_err("NullObject apply_update fails cleanly with UnsupportedCapability");
        assert!(matches!(
            apply_err,
            ProtocolError::UnsupportedCapability { .. }
        ));

        let pilot_err = registry
            .pilot()
            .run_turn(PilotTurnRequest {
                thread_id: "t-1".to_owned(),
                prompt: "hello".to_owned(),
                active_node: None,
                active_surface: None,
                context: None,
            })
            .expect_err("NullObject pilot.run_turn fails cleanly with UnsupportedCapability");
        assert!(matches!(
            pilot_err,
            ProtocolError::UnsupportedCapability { .. }
        ));
        assert!(!registry.pilot().cancel_run("run-1").unwrap());
    }

    #[test]
    fn manifest_discovery_loads_pipe_and_sibling_executables_and_falls_back_per_port() {
        let root = temp_test_dir("manifest");
        let sibling = root.join("siblings");
        fs::create_dir_all(&sibling).expect("create siblings dir");

        // Create dummy sibling binaries for store, local_ai, media, and workspace + explicit binary for updater.
        let store_exe = sibling.join(SIBLING_STORE_BROKER_EXE);
        fs::write(&store_exe, b"stub").expect("write store sibling exe");
        let local_ai_exe = sibling.join(SIBLING_LOCAL_AI_EXE);
        fs::write(&local_ai_exe, b"stub").expect("write local_ai sibling exe");
        let media_exe = sibling.join(SIBLING_MEDIA_EXE);
        fs::write(&media_exe, b"stub").expect("write media sibling exe");
        let workspace_exe = sibling.join(SIBLING_WORKSPACE_EXE);
        fs::write(&workspace_exe, b"stub").expect("write workspace sibling exe");
        let updater_exe = root.join("custom-updater.exe");
        fs::write(&updater_exe, b"stub").expect("write custom updater exe");

        // Manifest configures predictor via named pipe, disables pilot explicitly,
        // configures updater via relative exe path, and leaves store/local_ai/media/workspace
        // omitted so sibling discovery picks up their executables.
        let manifest = ExtensionManifest {
            schema: EXTENSION_MANIFEST_SCHEMA.to_owned(),
            vanguard: Some(ExtensionServiceSpec {
                id: "focus-predictor".to_owned(),
                version: Some("2.9.0".to_owned()),
                enabled: true,
                pipe: Some(r"\\.\pipe\nai-predictor-daemon".to_owned()),
                executable: None,
                args: vec![],
                timeout_ms: Some(1500),
            }),
            store: None,
            updater: Some(ExtensionServiceSpec {
                id: "fastcdc-updater".to_owned(),
                version: Some("1.4.2".to_owned()),
                enabled: true,
                pipe: None,
                executable: Some(PathBuf::from("custom-updater.exe")),
                args: vec!["--quiet".to_owned()],
                timeout_ms: Some(2500),
            }),
            pilot: Some(ExtensionServiceSpec {
                id: "npilot-kernel".to_owned(),
                version: Some("3.0.0".to_owned()),
                enabled: false,
                pipe: Some(r"\\.\pipe\nai-pilot-kernel".to_owned()),
                executable: None,
                args: vec![],
                timeout_ms: None,
            }),
            audio: None,
            local_ai: None,
            media: None,
            workspace: None,
        };

        let manifest_path = root.join("extensions.json");
        fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
        )
        .expect("write extensions.json");

        let bundle = ProcessProxyExtensionBundle::discover(Some(&root), std::slice::from_ref(&sibling));
        let registry = NaiExtensionRegistry::from_factory(&bundle);
        let status = registry.status();

        assert_eq!(status.bundle_mode, "process_proxy");
        assert!(status.extension_pack_installed);
        assert!(status.manifest_present);

        assert!(status.vanguard.installed);
        assert_eq!(status.vanguard.transport.as_deref(), Some("named_pipe"));
        assert_eq!(
            status.vanguard.target.as_deref(),
            Some(r"\\.\pipe\nai-predictor-daemon")
        );
        assert_eq!(status.vanguard.version.as_deref(), Some("2.9.0"));

        assert!(status.store.installed);
        assert_eq!(status.store.transport.as_deref(), Some("managed_worker"));
        assert_eq!(status.store.id.as_deref(), Some("nai-store-broker"));

        assert!(status.updater.installed);
        assert_eq!(status.updater.transport.as_deref(), Some("managed_worker"));
        assert_eq!(status.updater.id.as_deref(), Some("fastcdc-updater"));

        assert!(status.local_ai.installed);
        assert_eq!(status.local_ai.transport.as_deref(), Some("managed_worker"));
        assert_eq!(status.local_ai.id.as_deref(), Some("nai-local-ai"));

        assert!(status.media.installed);
        assert_eq!(status.media.transport.as_deref(), Some("managed_worker"));
        assert_eq!(status.media.id.as_deref(), Some("nai-media-service"));

        assert!(status.workspace.installed);
        assert_eq!(status.workspace.transport.as_deref(), Some("managed_worker"));
        assert_eq!(status.workspace.id.as_deref(), Some("nai-workspace-service"));

        // Disabled in manifest -> must fall back to Null Object cleanly.
        assert!(!status.pilot.installed);
        assert_eq!(status.pilot.mode, "null");

        // Verify ExtensionPortKind serde tags for the three added ports.
        assert_eq!(
            serde_json::to_value(ExtensionPortKind::LocalAi).unwrap(),
            "local_ai"
        );
        assert_eq!(
            serde_json::to_value(ExtensionPortKind::Media).unwrap(),
            "media"
        );
        assert_eq!(
            serde_json::to_value(ExtensionPortKind::Workspace).unwrap(),
            "workspace"
        );

        let _ = fs::remove_dir_all(&root);
    }

    struct MockRpcTransport {
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl MockRpcTransport {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl ExtensionIpcTransport for MockRpcTransport {
        fn transport_kind(&self) -> &'static str {
            "mock_jsonl"
        }

        fn target_label(&self) -> String {
            "mock://extension".to_owned()
        }

        fn call(&self, method: &str, params: Value) -> AbiResult<Value> {
            self.calls
                .lock()
                .expect("lock calls")
                .push((method.to_owned(), params.clone()));

            let response = match method {
                "vanguard.ingest_focus_event" => json!({ "ok": true }),
                "vanguard.predict_next" => serde_json::to_value(PredictionBatch {
                    predictions: vec![PredictedSurface {
                        surface_id: SurfaceId::new("0xabcd"),
                        node_id: NodeId::local(),
                        app_id: "kiro.exe".to_owned(),
                        score: 0.94,
                        rank: 1,
                        reason: "predictor-v2".to_owned(),
                    }],
                    hlc: HlcStamp::new(2_000, 1, "local"),
                    model_version: "predictor-v2".to_owned(),
                })
                .unwrap(),
                "store.search_catalog" => serde_json::to_value(vec![StoreAppEntry {
                    id: "openscad-agentic".to_owned(),
                    name: "OpenSCAD".to_owned(),
                    version: "2026.1".to_owned(),
                    category: "cad".to_owned(),
                    agentic: true,
                    installed: false,
                }])
                .unwrap(),
                "store.install_app" => serde_json::to_value(StoreInstallResult {
                    app_id: params["app_id"].as_str().unwrap_or("").to_owned(),
                    version: "2026.1".to_owned(),
                    installed: true,
                    message: Some("installed".to_owned()),
                })
                .unwrap(),
                "updater.check_updates" => serde_json::to_value(vec![PackageUpdateInfo {
                    package_id: "apps-launcher".to_owned(),
                    current_version: "2.8.260".to_owned(),
                    available_version: "2.8.261".to_owned(),
                    delta_bytes: Some(4096),
                    sha256: "abc123".to_owned(),
                }])
                .unwrap(),
                "updater.apply_update" => serde_json::to_value(UpdateApplyReceipt {
                    package_id: params["package_id"].as_str().unwrap_or("").to_owned(),
                    installed_version: "2.8.261".to_owned(),
                    hot_reloaded: true,
                })
                .unwrap(),
                "pilot.run_turn" => serde_json::to_value(PilotTurnResponse {
                    thread_id: params["thread_id"].as_str().unwrap_or("").to_owned(),
                    run_id: "run-42".to_owned(),
                    reply: "ready".to_owned(),
                    invoked_tools: vec!["desk_nodes".to_owned()],
                })
                .unwrap(),
                "pilot.cancel_run" => Value::Bool(true),
                "audio.list_profiles" => json!([{ "id": "rme-ucx2", "name": "Fireface UCX II" }]),
                "local_ai.models" => json!({ "models": ["aion-local"] }),
                "media.cast_status" => json!({ "casting": false, "experimental_cast": false }),
                "workspace.activities" => json!([{ "id": "act-1", "name": "Default" }]),
                other => {
                    return Err(ProtocolError::Transport {
                        message: format!("unexpected method: {other}"),
                    });
                }
            };
            Ok(response)
        }
    }

    #[test]
    fn process_proxy_dispatches_all_five_ports_and_supports_hot_swap() {
        let vanguard_tx = Arc::new(MockRpcTransport::new());
        let store_tx = Arc::new(MockRpcTransport::new());
        let updater_tx = Arc::new(MockRpcTransport::new());
        let pilot_tx = Arc::new(MockRpcTransport::new());
        let audio_tx = Arc::new(MockRpcTransport::new());

        let bundle = ProcessProxyExtensionBundle::from_transports_with_audio(
            Some(vanguard_tx.clone()),
            Some(store_tx.clone()),
            Some(updater_tx.clone()),
            Some(pilot_tx.clone()),
            Some(audio_tx.clone()),
        );

        let registry = NaiExtensionRegistry::from_factory(&NullExtensionBundle);
        assert!(!registry.status().extension_pack_installed);

        // Hot-swap to ProcessProxyExtensionBundle via Abstract Factory.
        registry.apply_factory(&bundle);
        assert!(registry.status().extension_pack_installed);
        assert_eq!(registry.status().bundle_mode, "process_proxy");

        let predictions = registry.predict_next(3).expect("predict_next succeeds");
        assert_eq!(predictions.model_version, "predictor-v2");
        assert_eq!(predictions.predictions.len(), 1);
        assert_eq!(predictions.predictions[0].app_id, "kiro.exe");

        let entries = registry
            .search_store_catalog("openscad", 5)
            .expect("search_store_catalog succeeds");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "openscad-agentic");
        assert!(entries[0].agentic);

        let install = registry
            .store()
            .install_app("openscad-agentic", None)
            .expect("install_app succeeds");
        assert!(install.installed);

        let updates = registry
            .updater()
            .check_updates(None)
            .expect("check_updates succeeds");
        assert_eq!(updates[0].package_id, "apps-launcher");

        let receipt = registry
            .updater()
            .apply_update("apps-launcher", Some("2.8.261"))
            .expect("apply_update succeeds");
        assert!(receipt.hot_reloaded);

        let turn = registry
            .pilot()
            .run_turn(PilotTurnRequest {
                thread_id: "thr-9".to_owned(),
                prompt: "status".to_owned(),
                active_node: None,
                active_surface: None,
                context: None,
            })
            .expect("pilot.run_turn succeeds");
        assert_eq!(turn.run_id, "run-42");
        assert!(registry.pilot().cancel_run("run-42").unwrap());

        let audio_profiles = registry
            .audio()
            .list_profiles()
            .expect("audio.list_profiles succeeds");
        assert_eq!(audio_profiles[0]["id"], "rme-ucx2");

        assert_eq!(vanguard_tx.calls.lock().unwrap().len(), 1);
        assert_eq!(store_tx.calls.lock().unwrap().len(), 2);
        assert_eq!(updater_tx.calls.lock().unwrap().len(), 2);
        assert_eq!(pilot_tx.calls.lock().unwrap().len(), 2);
        assert_eq!(audio_tx.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn process_proxy_dispatches_all_eight_ports() {
        let vanguard_tx = Arc::new(MockRpcTransport::new());
        let store_tx = Arc::new(MockRpcTransport::new());
        let updater_tx = Arc::new(MockRpcTransport::new());
        let pilot_tx = Arc::new(MockRpcTransport::new());
        let audio_tx = Arc::new(MockRpcTransport::new());
        let local_ai_tx = Arc::new(MockRpcTransport::new());
        let media_tx = Arc::new(MockRpcTransport::new());
        let workspace_tx = Arc::new(MockRpcTransport::new());

        let bundle = ProcessProxyExtensionBundle::from_all_transports(
            Some(vanguard_tx.clone()),
            Some(store_tx.clone()),
            Some(updater_tx.clone()),
            Some(pilot_tx.clone()),
            Some(audio_tx.clone()),
            Some(local_ai_tx.clone()),
            Some(media_tx.clone()),
            Some(workspace_tx.clone()),
        );
        let registry = NaiExtensionRegistry::from_factory(&bundle);
        let status = registry.status();
        assert!(status.local_ai.installed);
        assert!(status.media.installed);
        assert!(status.workspace.installed);

        let local_ai_res = registry
            .local_ai()
            .invoke("local_ai.models", json!({}))
            .expect("local_ai.models succeeds");
        assert_eq!(local_ai_res["models"][0], "aion-local");

        let media_res = registry
            .call_port_raw(ExtensionPortKind::Media, "media.cast_status", json!({}))
            .expect("media.cast_status via call_port_raw succeeds");
        assert_eq!(media_res["casting"], false);

        let workspace_res = registry
            .workspace()
            .invoke("workspace.activities", json!({}))
            .expect("workspace.activities succeeds");
        assert_eq!(workspace_res[0]["id"], "act-1");

        assert_eq!(local_ai_tx.calls.lock().unwrap().len(), 1);
        assert_eq!(media_tx.calls.lock().unwrap().len(), 1);
        assert_eq!(workspace_tx.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn jsonrpc_envelope_roundtrip_and_error_handling() {
        let (_id, encoded) = encode_jsonrpc_line("store.search_catalog", json!({"query": "ai"}))
            .expect("encode jsonrpc line");
        let parsed: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed["jsonrpc"], "2.0");
        assert_eq!(parsed["method"], "store.search_catalog");

        let ok = decode_jsonrpc_line(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#, "test")
            .expect("decode ok");
        assert_eq!(ok["ok"], true);

        let err = decode_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"boom"}}"#,
            "test",
        )
        .expect_err("decode error");
        assert!(matches!(err, ProtocolError::Transport { .. }));
    }

    #[test]
    fn register_custom_bundle_and_reset_to_discovered_swaps_cleanly() {
        let registry = NaiExtensionRegistry::from_factory(&NullExtensionBundle);
        assert!(!registry.has_custom_bundle());
        assert!(!registry.status().extension_pack_installed);

        let store_tx = Arc::new(MockRpcTransport::new());
        let custom_bundle = Arc::new(ProcessProxyExtensionBundle::from_transports(
            None,
            Some(store_tx.clone()),
            None,
            None,
        ));
        registry.register_custom_bundle(custom_bundle);
        assert!(registry.has_custom_bundle());
        assert_eq!(registry.status().bundle_mode, "process_proxy");
        assert!(registry.status().store.installed);

        let entries = registry
            .search_store_catalog("openscad", 5)
            .expect("custom bundle store query succeeds");
        assert_eq!(entries.len(), 1);
        assert_eq!(store_tx.calls.lock().unwrap().len(), 1);

        let _reset_status = registry.reset_to_discovered();
        assert!(!registry.has_custom_bundle());
    }

    #[test]
    fn managed_worker_jsonline_transport_executes_real_worker_roundtrip() {
        let root = temp_test_dir("managed-worker");
        let script = root.join("echo-rpc.cmd");
        fs::write(
            &script,
            "@echo off\r\necho {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"pong\":true,\"worker\":\"cmd\"}}\r\n",
        )
        .expect("write worker cmd script");

        let transport = ManagedWorkerJsonLineTransport::new(
            PathBuf::from("cmd"),
            vec!["/c".to_owned(), script.to_string_lossy().into_owned()],
            Duration::from_secs(5),
        );
        let result = transport
            .call("desk.ping", json!({ "node": "local" }))
            .expect("managed worker RPC succeeds");
        assert_eq!(result["pong"], true);
        assert_eq!(result["worker"], "cmd");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn persistent_stdio_worker_reuses_process_pushes_events_and_restarts_on_crash() {
        let root = temp_test_dir("persistent-worker");
        let script = root.join("persistent-worker.mjs");
        fs::write(
            &script,
            r#"import readline from "node:readline";
let count = 0;
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === "test.emit") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      method: "event",
      params: { name: "nai::npilot-delta", payload: { text: "hello", seq: ++count } }
    }) + "\n");
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: req.id,
      result: { pid: process.pid, count, hasStdioFlag: process.argv.includes("--rpc-stdio") }
    }) + "\n");
  } else if (req.method === "test.ping") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: req.id,
      result: { pid: process.pid, count: ++count }
    }) + "\n");
  } else if (req.method === "test.exit") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: req.id,
      result: { exiting: true, pid: process.pid }
    }) + "\n");
    process.exit(0);
  }
});
"#,
        )
        .expect("write persistent worker script");

        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let events_clone = Arc::clone(&events);

        let transport = Arc::new(ManagedWorkerJsonLineTransport::new(
            PathBuf::from("node"),
            vec![script.to_string_lossy().into_owned()],
            Duration::from_secs(5),
        ));
        transport.set_event_sink(Some(Arc::new(move |name, payload| {
            events_clone.lock().unwrap().push((name.to_owned(), payload));
        })));

        let r1 = transport.call("test.emit", json!({})).expect("first call succeeds");
        let r2 = transport.call("test.ping", json!({})).expect("second call succeeds");

        assert_eq!(r1["hasStdioFlag"], true);
        assert_eq!(r1["count"], 1);
        assert_eq!(r2["count"], 2);
        assert_eq!(r1["pid"], r2["pid"], "persistent worker must reuse the same PID");

        let pushed = events.lock().unwrap().clone();
        assert_eq!(pushed.len(), 1);
        assert_eq!(pushed[0].0, "nai::npilot-delta");
        assert_eq!(pushed[0].1["text"], "hello");

        let exited = transport.call("test.exit", json!({})).expect("exit ack");
        assert_eq!(exited["exiting"], true);
        let old_pid = exited["pid"].as_u64().unwrap();

        // Give the child a moment to terminate so alive=false / broken pipe triggers restart.
        std::thread::sleep(Duration::from_millis(80));
        let r3 = transport
            .call("test.ping", json!({}))
            .expect("auto-restarted worker handles next call");
        assert_ne!(r3["pid"].as_u64().unwrap(), old_pid);
        assert_eq!(r3["count"], 1);

        drop(transport);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_checks_parent_dir_and_resolves_relative_args_and_bare_program() {
        let root = temp_test_dir("parent-discover");
        let bin_dir = root.join("bin");
        let runtime_dir = root.join("runtime").join("npilot-kernel");
        fs::create_dir_all(&bin_dir).expect("create bin dir");
        fs::create_dir_all(&runtime_dir).expect("create runtime dir");

        let sidecar = runtime_dir.join("sidecar-main.mjs");
        fs::write(&sidecar, "// stub").expect("write sidecar stub");
        let store_exe = bin_dir.join(SIBLING_STORE_BROKER_EXE);
        fs::write(&store_exe, b"stub").expect("write store stub");

        let manifest = json!({
            "schema": EXTENSION_MANIFEST_SCHEMA,
            "store": {
                "id": "nai-store-broker",
                "version": "2.8.261",
                "enabled": true,
                "executable": "nai-store-broker.exe",
                "args": []
            },
            "pilot": {
                "id": "npilot-kernel",
                "version": "2.8.261",
                "enabled": true,
                "executable": "node",
                "args": ["runtime/npilot-kernel/sidecar-main.mjs"]
            }
        });
        fs::write(
            root.join("extensions.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .expect("write parent extensions.json");

        let bundle = ProcessProxyExtensionBundle::discover(None, std::slice::from_ref(&bin_dir));
        let status = bundle.describe_status();
        assert!(status.manifest_present);
        assert!(status.store.installed);
        assert!(status.pilot.installed);
        assert_eq!(status.pilot.transport.as_deref(), Some("managed_worker"));

        let _ = fs::remove_dir_all(&root);
    }
}
