//! Windows Desktop Host -> Workstation ABI bridge (`SeelenWin32Bridge`).
//!
//! Implements the canonical `nai-desk-abi` ports (`WorkstationPlane`,
//! `FdcBusPort`, `StreamSeatPort`, `ComputePoolPort`) over real NAI OS
//! native subsystems (`MonitorManager`, `weg_core`, `lattice_obs`, `sysinfo`,
//! DXGI) with zero fake data, zero `Command::new`, and zero blocking I/O on OS
//! callback paths.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::extension_registry::{
    DEFAULT_IPC_TIMEOUT_MS, ExtensionIpcTransport, ManagedWorkerJsonLineTransport,
    NamedPipeJsonLineTransport, default_extensions_dir, is_valid_pipe_name,
};
use serde::{Deserialize, Serialize};

use nai_desk_abi::compute::{
    AcceleratorKind, ComputeAccelerator, ComputeDispatchRequest, ComputeInventory,
    ComputePoolPort, ComputeRouteDecision, ComputeTaskKind,
};
use nai_desk_abi::desk::{
    AppLaunchReceipt, AppLaunchRequest, FocusTelemetryEvent, MonitorRef, Rect2D,
    SurfaceDescriptor, SurfaceId, WorkstationPlane,
};
use nai_desk_abi::fdc::{
    AppIdentifier, ContextMetadata, ContextWithMetadata, DeskContext, FdcBusPort,
    IntentRequest, IntentResolution,
};
use nai_desk_abi::node::{HlcStamp, NodeDescriptor, NodeId, NodeRole, OsFamily};
use nai_desk_abi::stream::{
    PixelFormat, SeatInputLease, ShmLeaseRef, StreamEncoding, StreamHandle, StreamSeatConfig,
    StreamSeatPort,
};
use nai_desk_abi::{AbiError, AbiResult, ProtocolError};
use parking_lot::RwLock;

pub const DEFAULT_FDC_CHANNEL: &str = "nai.lattice";
const DEFAULT_HUMAN_PREEMPT_MS: u64 = 1500;
const MAX_FOCUS_HISTORY: usize = 64;
const MAX_INTENT_HISTORY: usize = 128;
const MAX_ACTIVE_STREAMS: usize = 64;

#[derive(Debug, Default)]
struct ChannelState {
    contexts: HashMap<String, ContextWithMetadata>,
    latest_type: Option<String>,
}

/// GoF Registry / Composite holding in-process or out-of-process
/// `WorkstationPlane` seat drivers keyed by `NodeId` (`XFCE`, `WinXP`,
/// `HP-UX`, `IBM AIX`, `Sun Solaris`, or custom OS nodes).
#[derive(Default)]
pub struct SeatDriverRegistry {
    drivers: RwLock<BTreeMap<String, Arc<dyn WorkstationPlane>>>,
}

impl SeatDriverRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        node_id: NodeId,
        driver: Arc<dyn WorkstationPlane>,
    ) -> AbiResult<()> {
        let id = node_id.as_str().trim().to_owned();
        if id.is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "node_id".to_owned(),
                reason: "seat node_id cannot be empty".to_owned(),
            });
        }
        if NodeId::new(&id).is_local() {
            return Err(ProtocolError::InvalidArgument {
                field: "node_id".to_owned(),
                reason: "cannot register an external seat with reserved local node id".to_owned(),
            });
        }
        self.drivers.write().insert(id, driver);
        Ok(())
    }

    pub fn unregister(&self, node_id: &NodeId) -> AbiResult<bool> {
        if node_id.is_local() {
            return Err(ProtocolError::InvalidArgument {
                field: "node_id".to_owned(),
                reason: "cannot unregister local node".to_owned(),
            });
        }
        Ok(self.drivers.write().remove(node_id.as_str()).is_some())
    }

    pub fn get(&self, node_id: &NodeId) -> Option<Arc<dyn WorkstationPlane>> {
        self.drivers.read().get(node_id.as_str()).cloned()
    }

    pub fn snapshot(&self) -> Vec<(NodeId, Arc<dyn WorkstationPlane>)> {
        self.drivers
            .read()
            .iter()
            .map(|(k, v)| (NodeId::new(k.clone()), Arc::clone(v)))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatTransportKind {
    #[serde(alias = "namedPipe")]
    NamedPipe,
    #[serde(alias = "managedWorker")]
    ManagedWorker,
}

fn default_seat_enabled() -> bool {
    true
}

/// External workstation seat manifest entry loaded from
/// `%APPDATA%\com.naios.nai-os\extensions\seats.json` or the optional
/// `"seats"` array inside `extensions.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatManifestEntry {
    #[serde(alias = "nodeId")]
    pub node_id: String,
    #[serde(alias = "osFamily")]
    pub os_family: OsFamily,
    pub transport: SeatTransportKind,
    pub target: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_seat_enabled")]
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SeatsManifestDocument {
    Array(Vec<SeatManifestEntry>),
    Object {
        #[serde(default)]
        seats: Vec<SeatManifestEntry>,
    },
}

fn default_arch_for_os(os: &OsFamily) -> &'static str {
    match os {
        OsFamily::HpUx => "pa-risc",
        OsFamily::IbmAix => "powerpc",
        OsFamily::SunSolaris => "sparc64",
        OsFamily::LinuxXfce | OsFamily::Wsl2 => "x86_64",
        OsFamily::WindowsXp
        | OsFamily::Windows2000
        | OsFamily::Windows98
        | OsFamily::LinuxSuse62
        | OsFamily::Os2Warp
        | OsFamily::FreeDos => "x86",
        OsFamily::Windows11 | OsFamily::Windows10 | OsFamily::Custom { .. } => {
            std::env::consts::ARCH
        }
    }
}

fn resolve_seat_worker_path(target: &str, manifest_dir: Option<&Path>) -> PathBuf {
    let raw = PathBuf::from(target);
    if raw.is_absolute() {
        return raw;
    }
    if let Some(dir) = manifest_dir {
        let candidate = dir.join(&raw);
        if candidate.is_file() {
            return candidate;
        }
        let bin_candidate = dir.join("bin").join(&raw);
        if bin_candidate.is_file() {
            return bin_candidate;
        }
    }
    raw
}

/// Out-of-process GoF Proxy implementing `WorkstationPlane` over
/// `ExtensionIpcTransport` using canonical `desk.*` JSON-RPC methods so
/// external/remote OS seat drivers (`HP-UX`, `IBM AIX`, `Sun Solaris`, etc.)
/// interoperate 1:1 across process boundaries.
pub struct ProcessProxySeatDriver {
    node_id: NodeId,
    transport: Arc<dyn ExtensionIpcTransport>,
}

impl ProcessProxySeatDriver {
    pub fn new(node_id: NodeId, transport: Arc<dyn ExtensionIpcTransport>) -> Self {
        Self { node_id, transport }
    }

    pub fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    pub fn transport(&self) -> &Arc<dyn ExtensionIpcTransport> {
        &self.transport
    }

    fn call_typed<R: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> AbiResult<R> {
        let result = self.transport.call(method, params)?;
        serde_json::from_value(result).map_err(|e| ProtocolError::Transport {
            message: format!("invalid seat RPC response for {method}: {e}"),
        })
    }
}

impl WorkstationPlane for ProcessProxySeatDriver {
    fn node_descriptor(&self) -> AbiResult<NodeDescriptor> {
        self.call_typed(
            "desk.node_descriptor",
            serde_json::json!({ "node_id": self.node_id }),
        )
    }

    fn list_nodes(&self) -> AbiResult<Vec<NodeDescriptor>> {
        Ok(vec![self.node_descriptor()?])
    }

    fn list_monitors(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<MonitorRef>> {
        let target = node_id.unwrap_or(&self.node_id);
        self.call_typed(
            "desk.list_monitors",
            serde_json::json!({ "node_id": target }),
        )
    }

    fn list_surfaces(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<SurfaceDescriptor>> {
        let target = node_id.unwrap_or(&self.node_id);
        self.call_typed(
            "desk.list_surfaces",
            serde_json::json!({ "node_id": target }),
        )
    }

    fn focus_surface(&self, node_id: &NodeId, surface_id: &SurfaceId) -> AbiResult<()> {
        let _: serde_json::Value = self.transport.call(
            "desk.focus_surface",
            serde_json::json!({
                "node_id": node_id,
                "surface_id": surface_id,
            }),
        )?;
        Ok(())
    }

    fn launch_app(&self, mut request: AppLaunchRequest) -> AbiResult<AppLaunchReceipt> {
        if request.node_id.is_none() {
            request.node_id = Some(self.node_id.clone());
        }
        let params = serde_json::to_value(&request).map_err(|e| ProtocolError::Internal {
            message: format!("failed to serialize AppLaunchRequest: {e}"),
        })?;
        self.call_typed("desk.launch_app", params)
    }

    fn record_focus_event(&self, _event: FocusTelemetryEvent) -> AbiResult<()> {
        Ok(())
    }
}

/// Windows Desktop Host -> Workstation ABI bridge unifying NAI OS native state behind
/// `nai-desk-abi` workstation ports.
pub struct SeelenWin32Bridge {
    local_node_id: NodeId,
    hostname: String,
    arch: String,
    hlc: Mutex<HlcStamp>,
    peers: RwLock<BTreeMap<String, NodeDescriptor>>,
    seat_registry: SeatDriverRegistry,
    focus_history: Mutex<VecDeque<FocusTelemetryEvent>>,
    active_fdc_channel: Mutex<String>,
    fdc_channels: Mutex<HashMap<String, ChannelState>>,
    fdc_intent_history: Mutex<VecDeque<IntentResolution>>,
    streams: Mutex<HashMap<String, StreamHandle>>,
    leases: Mutex<HashMap<(String, String), SeatInputLease>>,
    active_compute_jobs: AtomicU32,
    human_preempt_ms: u64,
}

impl Default for SeelenWin32Bridge {
    fn default() -> Self {
        Self::new()
    }
}

impl SeelenWin32Bridge {
    /// Process-wide singleton instance.
    pub fn instance() -> &'static Self {
        static BRIDGE: LazyLock<SeelenWin32Bridge> = LazyLock::new(|| {
            let bridge = SeelenWin32Bridge::new();
            if let Err(err) = bridge.discover_external_seats() {
                log::warn!("External seat manifest discovery failed: {err}");
            }
            bridge
        });
        &BRIDGE
    }

    /// Construct a fresh bridge instance (used by `instance()` and unit tests).
    pub fn new() -> Self {
        let hostname = detect_hostname();
        let arch = std::env::consts::ARCH.to_owned();
        let now = now_unix_ms();
        let mut channels = HashMap::new();
        channels.insert(DEFAULT_FDC_CHANNEL.to_owned(), ChannelState::default());

        Self {
            local_node_id: NodeId::local(),
            hostname,
            arch,
            hlc: Mutex::new(HlcStamp::new(now, 0, "local")),
            peers: RwLock::new(BTreeMap::new()),
            seat_registry: SeatDriverRegistry::new(),
            focus_history: Mutex::new(VecDeque::with_capacity(MAX_FOCUS_HISTORY)),
            active_fdc_channel: Mutex::new(DEFAULT_FDC_CHANNEL.to_owned()),
            fdc_channels: Mutex::new(channels),
            fdc_intent_history: Mutex::new(VecDeque::with_capacity(MAX_INTENT_HISTORY)),
            streams: Mutex::new(HashMap::new()),
            leases: Mutex::new(HashMap::new()),
            active_compute_jobs: AtomicU32::new(0),
            human_preempt_ms: DEFAULT_HUMAN_PREEMPT_MS,
        }
    }

    /// Advances the bridge's monotonic `HlcStamp` and returns the new stamp.
    pub fn tick_hlc(&self, remote: Option<&HlcStamp>) -> HlcStamp {
        let mut guard = self.hlc.lock().unwrap_or_else(|e| e.into_inner());
        guard.tick(now_unix_ms(), remote)
    }

    /// Reads the current `HlcStamp` without advancing logical counter unless needed.
    pub fn current_hlc(&self) -> HlcStamp {
        self.hlc.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Register or update a federated `NAI-Lattice` / peer node (XFCE, WSL2, Retro LAN).
    pub fn register_peer_node(&self, mut descriptor: NodeDescriptor) -> AbiResult<()> {
        let id = descriptor.id.as_str().trim().to_owned();
        if id.is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "id".to_owned(),
                reason: "peer node id cannot be empty".to_owned(),
            });
        }
        if NodeId::new(&id).is_local() {
            return Err(ProtocolError::InvalidArgument {
                field: "id".to_owned(),
                reason: "cannot register a peer with reserved local node id".to_owned(),
            });
        }
        descriptor.id = NodeId::new(id.clone());
        self.peers.write().insert(id, descriptor);
        Ok(())
    }

    /// Remove a previously registered peer node.
    pub fn remove_peer_node(&self, node_id: &NodeId) -> AbiResult<bool> {
        if node_id.is_local() {
            return Err(ProtocolError::InvalidArgument {
                field: "node_id".to_owned(),
                reason: "cannot remove local node".to_owned(),
            });
        }
        Ok(self.peers.write().remove(node_id.as_str()).is_some())
    }

    /// Register an in-process or out-of-process `WorkstationPlane` seat driver
    /// (`XFCE`, `WinXP`, `HP-UX`, `IBM AIX`, `Sun Solaris`, etc.).
    pub fn register_seat(
        &self,
        node_id: NodeId,
        driver: Arc<dyn WorkstationPlane>,
    ) -> AbiResult<()> {
        self.seat_registry.register(node_id, driver)
    }

    /// Unregister a previously registered external `WorkstationPlane` seat driver.
    pub fn unregister_seat(&self, node_id: &NodeId) -> AbiResult<bool> {
        self.seat_registry.unregister(node_id)
    }

    /// Inspect a registered external seat driver by `NodeId`.
    pub fn seat_driver(&self, node_id: &NodeId) -> Option<Arc<dyn WorkstationPlane>> {
        self.seat_registry.get(node_id)
    }

    /// Load external seat entries from a `seats.json` array or an object
    /// containing a `"seats"` array (e.g. `extensions.json`) and register a
    /// `ProcessProxySeatDriver` for every enabled entry.
    pub fn load_seats_from_manifest(&self, path: &Path) -> AbiResult<usize> {
        let raw = std::fs::read_to_string(path).map_err(|e| ProtocolError::Internal {
            message: format!("failed to read seat manifest {}: {e}", path.display()),
        })?;
        let parsed: SeatsManifestDocument =
            serde_json::from_str(&raw).map_err(|e| ProtocolError::InvalidArgument {
                field: "seats".to_owned(),
                reason: format!("invalid seat manifest {}: {e}", path.display()),
            })?;
        let entries = match parsed {
            SeatsManifestDocument::Array(list) => list,
            SeatsManifestDocument::Object { seats } => seats,
        };
        let manifest_dir = path.parent();
        let mut registered = 0usize;

        for entry in entries {
            if !entry.enabled {
                continue;
            }
            let id_trimmed = entry.node_id.trim();
            if id_trimmed.is_empty() || NodeId::new(id_trimmed).is_local() {
                return Err(ProtocolError::InvalidArgument {
                    field: "node_id".to_owned(),
                    reason: format!("invalid external seat node_id `{}`", entry.node_id),
                });
            }
            let target_trimmed = entry.target.trim();
            if target_trimmed.is_empty() {
                return Err(ProtocolError::InvalidArgument {
                    field: "target".to_owned(),
                    reason: format!("seat `{id_trimmed}` target cannot be empty"),
                });
            }

            let transport: Arc<dyn ExtensionIpcTransport> = match entry.transport {
                SeatTransportKind::NamedPipe => {
                    if !is_valid_pipe_name(target_trimmed) {
                        return Err(ProtocolError::InvalidArgument {
                            field: "target".to_owned(),
                            reason: format!(
                                "invalid named_pipe target `{target_trimmed}` for seat `{id_trimmed}`"
                            ),
                        });
                    }
                    Arc::new(NamedPipeJsonLineTransport::new(target_trimmed))
                }
                SeatTransportKind::ManagedWorker => {
                    let exe_path = resolve_seat_worker_path(target_trimmed, manifest_dir);
                    Arc::new(ManagedWorkerJsonLineTransport::new(
                        exe_path,
                        entry.args.clone(),
                        Duration::from_millis(DEFAULT_IPC_TIMEOUT_MS),
                    ))
                }
            };

            let node_id = NodeId::new(id_trimmed);
            let driver = Arc::new(ProcessProxySeatDriver::new(node_id.clone(), transport));
            self.register_seat(node_id.clone(), driver)?;

            let role = if entry.os_family.is_retro() {
                NodeRole::RetroNode
            } else {
                NodeRole::SeatHost
            };
            self.register_peer_node(NodeDescriptor {
                id: node_id,
                hostname: id_trimmed.to_owned(),
                os_family: entry.os_family.clone(),
                arch: default_arch_for_os(&entry.os_family).to_owned(),
                role,
                capabilities: vec![
                    "desk.windows".to_owned(),
                    "desk.monitors".to_owned(),
                    "desk.app.launch".to_owned(),
                ],
                online: true,
                hlc_ms: now_unix_ms(),
            })?;

            registered += 1;
        }

        Ok(registered)
    }

    /// Auto-discover external seats from `%APPDATA%\com.naios.nai-os\extensions\`:
    /// reads optional `"seats"` array inside `extensions.json` and then `seats.json`.
    pub fn discover_external_seats(&self) -> AbiResult<usize> {
        let Some(ext_dir) = default_extensions_dir() else {
            return Ok(0);
        };
        self.discover_external_seats_in(&ext_dir)
    }

    /// Auto-discover external seats from an explicit extensions directory.
    pub fn discover_external_seats_in(&self, ext_dir: &Path) -> AbiResult<usize> {
        let mut total = 0usize;
        let extensions_json = ext_dir.join("extensions.json");
        if extensions_json.is_file() {
            match self.load_seats_from_manifest(&extensions_json) {
                Ok(n) => total += n,
                Err(err) => {
                    log::warn!(
                        "Failed to load seats from {}: {err}",
                        extensions_json.display()
                    );
                }
            }
        }
        let seats_json = ext_dir.join("seats.json");
        if seats_json.is_file() {
            total += self.load_seats_from_manifest(&seats_json)?;
        }
        Ok(total)
    }

    fn resolve_external_seat(&self, node_id: &NodeId) -> AbiResult<Option<Arc<dyn WorkstationPlane>>> {
        if node_id.is_local() {
            return Ok(None);
        }
        let Some(driver) = self.seat_registry.get(node_id) else {
            return Ok(None);
        };
        if let Some(peer) = self.peers.read().get(node_id.as_str())
            && !peer.online
        {
            return Err(ProtocolError::NodeOffline {
                node_id: node_id.0.clone(),
            });
        }
        Ok(Some(driver))
    }

    fn ensure_node_exists_and_online(&self, node_id: &NodeId) -> AbiResult<bool> {
        if node_id.is_local() {
            return Ok(true);
        }
        let peers = self.peers.read();
        let Some(peer) = peers.get(node_id.as_str()) else {
            return Err(ProtocolError::NodeNotFound {
                node_id: node_id.0.clone(),
            });
        };
        if !peer.online {
            return Err(ProtocolError::NodeOffline {
                node_id: node_id.0.clone(),
            });
        }
        Ok(false)
    }

    fn ensure_local_target(&self, node_id: Option<&NodeId>, capability: &str) -> AbiResult<()> {
        let Some(nid) = node_id else {
            return Ok(());
        };
        if self.ensure_node_exists_and_online(nid)? {
            return Ok(());
        }
        Err(ProtocolError::UnsupportedCapability {
            node_id: nid.0.clone(),
            capability: capability.to_owned(),
        })
    }

    /// Recent focus telemetry recorded by the bridge.
    pub fn recent_focus_events(&self) -> Vec<FocusTelemetryEvent> {
        self.focus_history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Active FDC3 user channel id (defaults to `"nai.lattice"`).
    pub fn active_channel(&self) -> String {
        self.active_fdc_channel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Switch the active FDC3 user channel.
    pub fn join_channel(&self, channel_id: &str) -> AbiResult<String> {
        let trimmed = channel_id.trim();
        if trimmed.is_empty() || trimmed.len() > 200 {
            return Err(ProtocolError::InvalidArgument {
                field: "channelId".to_owned(),
                reason: "channelId must be 1..=200 non-empty characters".to_owned(),
            });
        }
        let mut active = self
            .active_fdc_channel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *active = trimmed.to_owned();
        let mut channels = self.fdc_channels.lock().unwrap_or_else(|e| e.into_inner());
        channels.entry(trimmed.to_owned()).or_default();
        Ok(trimmed.to_owned())
    }

    /// Broadcast an FDC3 `DeskContext` on a specific channel.
    pub fn broadcast_on_channel(
        &self,
        channel_id: &str,
        context: DeskContext,
        metadata: Option<ContextMetadata>,
    ) -> AbiResult<ContextMetadata> {
        let ct = context.context_type.trim();
        if ct.is_empty() || ct.len() > 120 {
            return Err(ProtocolError::InvalidArgument {
                field: "context.type".to_owned(),
                reason: "context type must be 1..=120 characters".to_owned(),
            });
        }
        let channel = channel_id.trim();
        if channel.is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "channelId".to_owned(),
                reason: "channelId cannot be empty".to_owned(),
            });
        }

        let delivered = normalize_metadata(metadata, "nai.os.bridge");
        let _stamp = self.tick_hlc(None);

        {
            let mut channels = self.fdc_channels.lock().unwrap_or_else(|e| e.into_inner());
            let entry = channels.entry(channel.to_owned()).or_default();
            entry.latest_type = Some(ct.to_owned());
            entry.contexts.insert(
                ct.to_owned(),
                ContextWithMetadata {
                    context: context.clone(),
                    metadata: Some(delivered.clone()),
                },
            );
        }

        crate::obs::lattice_obs::emit_event(crate::obs::lattice_obs::event_record(
            "fdc.broadcast",
            lattice_observability::Level::Info,
            "bridge",
            format!("fdc.broadcast channel={channel} type={ct}"),
            delivered.trace_id.clone(),
            serde_json::json!({
                "channelId": channel,
                "context": context,
                "metadata": delivered,
            }),
        ));

        Ok(delivered)
    }

    /// Read current FDC3 context from a specific channel. Passing an empty
    /// `context_type` returns the most recently broadcast context on that channel.
    pub fn get_current_context_on_channel(
        &self,
        channel_id: &str,
        context_type: &str,
    ) -> AbiResult<Option<ContextWithMetadata>> {
        let channels = self.fdc_channels.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = channels.get(channel_id.trim()) else {
            return Ok(None);
        };
        let key = context_type.trim();
        if key.is_empty() || key == "*" {
            if let Some(ref latest) = state.latest_type {
                return Ok(state.contexts.get(latest).cloned());
            }
            return Ok(None);
        }
        Ok(state.contexts.get(key).cloned())
    }

    /// Clear a single context type or all contexts on a channel.
    pub fn clear_context_on_channel(
        &self,
        channel_id: &str,
        context_type: Option<&str>,
    ) -> AbiResult<()> {
        let mut channels = self.fdc_channels.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = channels.get_mut(channel_id.trim()) {
            match context_type.map(str::trim).filter(|s| !s.is_empty()) {
                Some(ct) => {
                    state.contexts.remove(ct);
                    if state.latest_type.as_deref() == Some(ct) {
                        state.latest_type = state.contexts.keys().next().cloned();
                    }
                }
                None => {
                    state.contexts.clear();
                    state.latest_type = None;
                }
            }
        }
        Ok(())
    }

    /// Bounded FDC3 intent history (newest last).
    pub fn intent_history(&self) -> Vec<IntentResolution> {
        self.fdc_intent_history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Check whether an AI actor currently holds a valid, un-preempted lease
    /// for `(node_id, surface_id)`. Fails closed on `OperatorOverride`, expiry,
    /// or inside the operator cooldown window.
    pub fn validate_ai_input(&self, node_id: &NodeId, surface_id: &SurfaceId) -> AbiResult<()> {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        let key = (node_id.0.clone(), surface_id.0.clone());
        let Some(lease) = leases.get(&key) else {
            return Err(ProtocolError::LeasePreempted {
                remaining_ms: self.human_preempt_ms,
            });
        };
        lease.request_ai_action(now_unix_ms())
    }

    /// Immediately preempt all active seat leases when the human operator
    /// focuses a window or sends direct input.
    pub fn preempt_operator_on_focus(&self) {
        let now = now_unix_ms();
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        for lease in leases.values_mut() {
            lease.preempt_by_operator(now);
        }
    }

    /// List active `StreamSeat` sessions.
    pub fn list_streams(&self) -> Vec<StreamHandle> {
        self.streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Construct a `ComputeInventory` from supplied accelerators, loaded models,
    /// and free RAM. Separated from OS probing so routing/inventory logic is
    /// directly unit-testable without mocking global processes.
    pub fn build_compute_inventory_from_sources(
        &self,
        mut accelerators: Vec<ComputeAccelerator>,
        loaded_models: Vec<String>,
        system_ram_free_mb: u64,
    ) -> ComputeInventory {
        if !accelerators.iter().any(|a| a.kind == AcceleratorKind::Cpu) {
            accelerators.push(detect_cpu_accelerator());
        }

        ComputeInventory {
            node_id: self.local_node_id.clone(),
            accelerators,
            loaded_models,
            system_ram_free_mb,
            queue_depth: self.active_compute_jobs.load(Ordering::Relaxed),
            hlc: self.current_hlc(),
        }
    }
}

impl WorkstationPlane for SeelenWin32Bridge {
    fn node_descriptor(&self) -> AbiResult<NodeDescriptor> {
        let stamp = self.current_hlc();
        Ok(NodeDescriptor {
            id: self.local_node_id.clone(),
            hostname: self.hostname.clone(),
            os_family: OsFamily::Windows11,
            arch: self.arch.clone(),
            role: NodeRole::OperatorConsole,
            capabilities: vec![
                "desk.windows".to_owned(),
                "desk.monitors".to_owned(),
                "fdc.3.0".to_owned(),
                "surface.dxgi".to_owned(),
                "compute.lusi".to_owned(),
                "mcp.server".to_owned(),
            ],
            online: true,
            hlc_ms: stamp.wall_ms,
        })
    }

    fn list_nodes(&self) -> AbiResult<Vec<NodeDescriptor>> {
        let mut nodes = Vec::new();
        nodes.push(self.node_descriptor()?);
        let mut external: BTreeMap<String, NodeDescriptor> = self.peers.read().clone();
        for (nid, driver) in self.seat_registry.snapshot() {
            match driver.node_descriptor() {
                Ok(mut desc) => {
                    desc.id = nid.clone();
                    external.insert(nid.0, desc);
                }
                Err(err) => {
                    log::warn!(
                        "Seat driver {} failed node_descriptor(): {err}",
                        nid.as_str()
                    );
                    if let Some(fallback) = external.get_mut(nid.as_str()) {
                        fallback.online = false;
                    }
                }
            }
        }
        nodes.extend(external.into_values());
        Ok(nodes)
    }

    fn list_monitors(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<MonitorRef>> {
        if let Some(nid) = node_id
            && let Some(driver) = self.resolve_external_seat(nid)?
        {
            return driver.list_monitors(Some(nid));
        }
        self.ensure_local_target(node_id, "desk.monitors")?;
        let physical = crate::modules::monitors::MonitorManager::instance().get_cached_data();
        Ok(physical
            .into_iter()
            .map(|m| MonitorRef {
                id: m.id.0,
                name: m.name,
                bounds: Rect2D::new(
                    m.rect.left,
                    m.rect.top,
                    m.rect.width().max(0) as u32,
                    m.rect.height().max(0) as u32,
                ),
                scale_factor: m.scale_factor,
                is_primary: m.is_primary,
            })
            .collect())
    }

    fn list_surfaces(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<SurfaceDescriptor>> {
        if let Some(nid) = node_id
            && let Some(driver) = self.resolve_external_seat(nid)?
        {
            return driver.list_surfaces(Some(nid));
        }
        self.ensure_local_target(node_id, "desk.windows")?;
        let entries = crate::modules::weg_core::application::window_entries();
        Ok(entries
            .into_iter()
            .map(|entry| {
                let win = crate::windows_api::window::Window::from(entry.hwnd);
                let pid = win.process().id();
                let bounds = win
                    .inner_rect()
                    .map(|r| {
                        Rect2D::new(
                            r.left,
                            r.top,
                            r.width().max(0) as u32,
                            r.height().max(0) as u32,
                        )
                    })
                    .unwrap_or_default();
                let title = if entry.display_title.is_empty() {
                    entry.title
                } else {
                    entry.display_title
                };
                SurfaceDescriptor {
                    id: SurfaceId::new(entry.runtime_window_id),
                    node_id: self.local_node_id.clone(),
                    title,
                    app_id: entry.application,
                    pid,
                    bounds,
                    focused: entry.is_focused,
                    minimized: entry.state
                        == seelen_core::system_state::RuntimeWindowState::Minimized,
                    monitor_id: Some(entry.monitor.0),
                }
            })
            .collect())
    }

    fn focus_surface(&self, node_id: &NodeId, surface_id: &SurfaceId) -> AbiResult<()> {
        if surface_id.as_str().trim().is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "surface_id".to_owned(),
                reason: "surface_id cannot be empty".to_owned(),
            });
        }
        if let Some(driver) = self.resolve_external_seat(node_id)? {
            driver.focus_surface(node_id, surface_id)?;
            let _ = self.tick_hlc(None);
            return Ok(());
        }
        self.ensure_local_target(Some(node_id), "desk.windows")?;
        match crate::modules::weg_core::application::focus_window(surface_id.as_str(), "bridge") {
            Ok(res) if res.success => {
                let _ = self.tick_hlc(None);
                Ok(())
            }
            Ok(_) => Err(ProtocolError::Internal {
                message: format!("focus_window returned success=false for {}", surface_id.0),
            }),
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("Window not found") {
                    Err(ProtocolError::SurfaceNotFound {
                        surface_id: surface_id.0.clone(),
                    })
                } else {
                    Err(ProtocolError::Internal { message: msg })
                }
            }
        }
    }

    fn launch_app(&self, request: AppLaunchRequest) -> AbiResult<AppLaunchReceipt> {
        if let Some(ref nid) = request.node_id
            && let Some(driver) = self.resolve_external_seat(nid)?
        {
            let receipt = driver.launch_app(request)?;
            let _ = self.tick_hlc(None);
            return Ok(receipt);
        }
        self.ensure_local_target(request.node_id.as_ref(), "desk.app.launch")?;
        let app_id = request.app_id.trim();
        if app_id.is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "app_id".to_owned(),
                reason: "app_id cannot be empty".to_owned(),
            });
        }

        // Launch an explicit executable path or AUMID via the typed GUI contract
        // (`ShellExecuteExW`, never bare `Command::new`).
        let path = PathBuf::from(app_id);
        let launch_target = if path.is_file() {
            Some(app_id.to_owned())
        } else if app_id.contains('!') {
            Some(format!("shell:AppsFolder\\{app_id}"))
        } else {
            None
        };
        if let Some(target) = launch_target {
            let args = (!request.args.is_empty()).then(|| request.args.join(" "));
            let working_dir = request.working_dir.as_deref().map(PathBuf::from);
            let pid = crate::utils::process::launch_gui_application_tracked(
                target,
                args,
                working_dir,
            )
            .map_err(|e| ProtocolError::Internal {
                message: e.to_string(),
            })?;
            let _ = self.tick_hlc(None);
            return Ok(AppLaunchReceipt {
                node_id: self.local_node_id.clone(),
                app_id: app_id.to_owned(),
                pid: (pid != 0).then_some(pid),
                surface_id: None,
            });
        }

        Err(ProtocolError::InvalidArgument {
            field: "app_id".to_owned(),
            reason: format!("unknown or unlaunchable app_id: {app_id}"),
        })
    }

    fn record_focus_event(&self, mut event: FocusTelemetryEvent) -> AbiResult<()> {
        let stamp = self.tick_hlc(Some(&event.hlc));
        event.hlc = stamp;

        {
            let mut history = self
                .focus_history
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if history.len() >= MAX_FOCUS_HISTORY {
                history.pop_front();
            }
            history.push_back(event.clone());
        }

        let payload = serde_json::to_value(&event).unwrap_or_default();
        crate::obs::lattice_obs::emit_event(crate::obs::lattice_obs::event_record(
            "desk.focus.changed",
            lattice_observability::Level::Info,
            "bridge",
            format!(
                "desk.focus.changed surface={} app={}",
                event.surface_id.as_str(),
                event.app_id
            ),
            None,
            payload,
        ));
        Ok(())
    }
}

impl FdcBusPort for SeelenWin32Bridge {
    fn broadcast(
        &self,
        context: DeskContext,
        metadata: Option<ContextMetadata>,
    ) -> AbiResult<ContextMetadata> {
        let channel = self.active_channel();
        self.broadcast_on_channel(&channel, context, metadata)
    }

    fn raise_intent(&self, request: IntentRequest) -> AbiResult<IntentResolution> {
        let intent = request.intent.trim();
        if intent.is_empty() || intent.len() > 80 {
            return Err(ProtocolError::InvalidArgument {
                field: "intent".to_owned(),
                reason: "intent must be 1..=80 characters".to_owned(),
            });
        }
        let ct = request.context.context_type.trim();
        if ct.is_empty() || ct.len() > 120 {
            return Err(ProtocolError::InvalidArgument {
                field: "context.type".to_owned(),
                reason: "context.type must be 1..=120 characters".to_owned(),
            });
        }

        if let Some(ref target) = request.target
            && let Some(ref nid) = target.node_id
        {
            let _ = self.ensure_node_exists_and_online(nid)?;
        }

        let delivered_meta = normalize_metadata(request.metadata.clone(), "nai.os.bridge");
        let resolved_source = request.target.clone().unwrap_or_else(|| AppIdentifier {
            app_id: "nai.os.interop".to_owned(),
            instance_id: None,
            node_id: Some(self.local_node_id.clone()),
        });

        let resolution = IntentResolution {
            source: resolved_source,
            intent: intent.to_owned(),
            version: Some("3.0".to_owned()),
            result_context: Some(request.context.clone()),
            metadata: Some(delivered_meta.clone()),
        };

        let _ = self.tick_hlc(None);
        {
            let mut history = self
                .fdc_intent_history
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if history.len() >= MAX_INTENT_HISTORY {
                history.pop_front();
            }
            history.push_back(resolution.clone());
        }

        crate::obs::lattice_obs::emit_event(crate::obs::lattice_obs::event_record(
            "fdc.raise_intent",
            lattice_observability::Level::Info,
            "bridge",
            format!("fdc.raise_intent intent={intent}"),
            delivered_meta.trace_id.clone(),
            serde_json::json!({
                "intent": intent,
                "context": request.context,
                "resolution": resolution,
            }),
        ));

        Ok(resolution)
    }

    fn get_current_context(&self, context_type: &str) -> AbiResult<Option<ContextWithMetadata>> {
        let channel = self.active_channel();
        self.get_current_context_on_channel(&channel, context_type)
    }
}

impl StreamSeatPort for SeelenWin32Bridge {
    fn open_stream(&self, config: StreamSeatConfig) -> AbiResult<StreamHandle> {
        self.ensure_local_target(Some(&config.node_id), "surface.stream")?;
        if config.surface_id.as_str().trim().is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "surface_id".to_owned(),
                reason: "surface_id cannot be empty".to_owned(),
            });
        }

        let encoding = config
            .preferred_encodings
            .iter()
            .copied()
            .find(|enc| {
                matches!(
                    enc,
                    StreamEncoding::ShmLease
                        | StreamEncoding::CopyRect
                        | StreamEncoding::XorLz4
                        | StreamEncoding::Zrle
                        | StreamEncoding::WebRtc
                )
            })
            .unwrap_or(StreamEncoding::ShmLease);

        let pixel_format = PixelFormat::Bgra32;
        let (width, height) = resolve_surface_dimensions(&config.surface_id);
        let stride = width.saturating_mul(pixel_format.bytes_per_pixel().unwrap_or(4) as u32);
        let shm_lease = if encoding == StreamEncoding::ShmLease {
            Some(ShmLeaseRef {
                segment_id: format!("nai-shm-{}", config.surface_id.as_str()),
                offset: 0,
                length: (stride as u64).saturating_mul(height as u64),
                fence: 1,
                width,
                height,
                stride,
                pixel_format,
            })
        } else {
            None
        };

        let stream_id = format!("stream-{}", uuid::Uuid::new_v4());
        let handle = StreamHandle {
            stream_id: stream_id.clone(),
            surface_id: config.surface_id,
            node_id: config.node_id,
            encoding,
            pixel_format,
            shm_lease,
        };

        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        if streams.len() >= MAX_ACTIVE_STREAMS {
            if let Some(evict_id) = streams.keys().next().cloned() {
                streams.remove(&evict_id);
            }
        }
        streams.insert(stream_id, handle.clone());
        Ok(handle)
    }

    fn close_stream(&self, stream_id: &str) -> AbiResult<()> {
        let trimmed = stream_id.trim();
        if trimmed.is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "stream_id".to_owned(),
                reason: "stream_id cannot be empty".to_owned(),
            });
        }
        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        streams.remove(trimmed);
        Ok(())
    }

    fn acquire_input_lease(
        &self,
        node_id: &NodeId,
        surface_id: &SurfaceId,
        holder: &str,
        ttl_ms: u64,
    ) -> AbiResult<SeatInputLease> {
        self.ensure_local_target(Some(node_id), "surface.input.lease")?;
        let holder_trimmed = holder.trim();
        if holder_trimmed.is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "holder".to_owned(),
                reason: "holder cannot be empty".to_owned(),
            });
        }
        if ttl_ms == 0 {
            return Err(ProtocolError::InvalidArgument {
                field: "ttl_ms".to_owned(),
                reason: "ttl_ms must be greater than zero".to_owned(),
            });
        }

        let key = (node_id.0.clone(), surface_id.0.clone());
        let now = now_unix_ms();
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        let lease = leases.entry(key).or_insert_with(|| {
            SeatInputLease::new(node_id.clone(), surface_id.clone(), self.human_preempt_ms)
        });
        lease.acquire_ai_lease(holder_trimmed, now, ttl_ms)?;
        Ok(lease.clone())
    }

    fn preempt_by_operator(
        &self,
        node_id: &NodeId,
        surface_id: &SurfaceId,
    ) -> AbiResult<SeatInputLease> {
        self.ensure_local_target(Some(node_id), "surface.input.preempt")?;
        let key = (node_id.0.clone(), surface_id.0.clone());
        let now = now_unix_ms();
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        let lease = leases.entry(key).or_insert_with(|| {
            SeatInputLease::new(node_id.clone(), surface_id.clone(), self.human_preempt_ms)
        });
        lease.preempt_by_operator(now);
        Ok(lease.clone())
    }
}

impl ComputePoolPort for SeelenWin32Bridge {
    fn inventory(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<ComputeInventory>> {
        if let Some(nid) = node_id {
            if !self.ensure_node_exists_and_online(nid)? {
                return Err(ProtocolError::UnsupportedCapability {
                    node_id: nid.0.clone(),
                    capability: "compute.inventory".to_owned(),
                });
            }
        }

        let dxgi_gpus = probe_dxgi_accelerators();
        let ram_free_mb = probe_free_ram_mb();
        let inv = self.build_compute_inventory_from_sources(
            dxgi_gpus,
            Vec::new(),
            ram_free_mb,
        );
        Ok(vec![inv])
    }

    fn route(&self, request: &ComputeDispatchRequest) -> AbiResult<ComputeRouteDecision> {
        if request.request_id.trim().is_empty() {
            return Err(ProtocolError::InvalidArgument {
                field: "request_id".to_owned(),
                reason: "request_id cannot be empty".to_owned(),
            });
        }
        let inventories = self.inventory(request.preferred_node.as_ref())?;
        route_over_inventories(&inventories, request)
    }

    fn dispatch(&self, request: ComputeDispatchRequest) -> AbiResult<serde_json::Value> {
        let decision = self.route(&request)?;
        self.active_compute_jobs.fetch_add(1, Ordering::Relaxed);
        let stamp = self.tick_hlc(None);

        crate::obs::lattice_obs::emit_event(crate::obs::lattice_obs::event_record(
            "compute.dispatch",
            lattice_observability::Level::Info,
            "bridge",
            format!(
                "compute.dispatch request={} accelerator={}",
                decision.request_id, decision.accelerator_id
            ),
            None,
            serde_json::json!({
                "request": request,
                "decision": decision,
            }),
        ));

        self.active_compute_jobs.fetch_sub(1, Ordering::Relaxed);

        Ok(serde_json::json!({
            "accepted": true,
            "decision": decision,
            "hlc": stamp,
        }))
    }
}

/// Deterministic placement router over one or more `ComputeInventory` snapshots.
pub fn route_over_inventories(
    inventories: &[ComputeInventory],
    request: &ComputeDispatchRequest,
) -> AbiResult<ComputeRouteDecision> {
    let mut best: Option<(i64, u64, String, ComputeRouteDecision)> = None;

    for inv in inventories {
        if let Some(ref pref_node) = request.preferred_node
            && &inv.node_id != pref_node
        {
            continue;
        }
        for accel in &inv.accelerators {
            if !accel.available {
                continue;
            }
            if let Some(min_vram) = request.min_vram_mb {
                let effective_mem = if accel.kind == AcceleratorKind::Cpu {
                    inv.system_ram_free_mb
                } else if accel.kind == AcceleratorKind::OpenVinoNpu && accel.vram_total_mb == 0 {
                    inv.system_ram_free_mb
                } else {
                    accel.vram_free_mb
                };
                if effective_mem < min_vram {
                    continue;
                }
            }

            let preferred_hit = request.preferred_accelerator == Some(accel.kind);
            let mut score: i64 = if preferred_hit { 1000 } else { 0 };
            score += task_affinity_score(request.task_kind, accel.kind);
            if inv.node_id == request.origin_node {
                score += 20;
            }
            score -= (inv.queue_depth as i64) * 10;

            let reason = if preferred_hit {
                format!("preferred-accelerator:{:?}", accel.kind)
            } else {
                format!("affinity:{:?}->{:?}", request.task_kind, accel.kind)
            };

            let model_id = request
                .model_id
                .clone()
                .filter(|m| !m.trim().is_empty())
                .or_else(|| pick_model_for_task(request.task_kind, &inv.loaded_models))
                .unwrap_or_else(|| default_model_for_task(request.task_kind).to_owned());

            let est_queue_ms = (inv.queue_depth as u64).saturating_mul(25)
                + match accel.kind {
                    AcceleratorKind::OpenVinoNpu => 8,
                    AcceleratorKind::Cuda => 10,
                    AcceleratorKind::OpenVinoGpu | AcceleratorKind::Vulkan => 16,
                    AcceleratorKind::DirectMl => 20,
                    AcceleratorKind::Cpu | AcceleratorKind::MmxSse => 35,
                };

            let candidate = ComputeRouteDecision {
                request_id: request.request_id.clone(),
                target_node: inv.node_id.clone(),
                accelerator_id: accel.id.clone(),
                accelerator_kind: accel.kind,
                model_id,
                estimated_queue_ms: est_queue_ms,
                reason,
            };

            let replace = match &best {
                None => true,
                Some((best_score, best_vram, best_id, _)) => {
                    (score, accel.vram_free_mb, std::cmp::Reverse(accel.id.clone()))
                        > (*best_score, *best_vram, std::cmp::Reverse(best_id.clone()))
                }
            };
            if replace {
                best = Some((score, accel.vram_free_mb, accel.id.clone(), candidate));
            }
        }
    }

    best.map(|(_, _, _, d)| d).ok_or_else(|| {
        AbiError::UnsupportedCapability {
            node_id: request
                .preferred_node
                .clone()
                .unwrap_or_else(NodeId::local)
                .0,
            capability: format!("compute.task.{:?}", request.task_kind),
        }
    })
}

fn task_affinity_score(task: ComputeTaskKind, kind: AcceleratorKind) -> i64 {
    match task {
        ComputeTaskKind::SpeechStt
        | ComputeTaskKind::SpeechTts
        | ComputeTaskKind::Embedding
        | ComputeTaskKind::FocusPredict
        | ComputeTaskKind::TileClassifier => match kind {
            AcceleratorKind::OpenVinoNpu => 300,
            AcceleratorKind::Cuda => 220,
            AcceleratorKind::OpenVinoGpu => 180,
            AcceleratorKind::Vulkan | AcceleratorKind::DirectMl => 150,
            AcceleratorKind::Cpu => 60,
            AcceleratorKind::MmxSse => 30,
        },
        ComputeTaskKind::ChatLlm | ComputeTaskKind::VisionOcr | ComputeTaskKind::Custom => {
            match kind {
                AcceleratorKind::Cuda => 300,
                AcceleratorKind::OpenVinoNpu => 250,
                AcceleratorKind::OpenVinoGpu => 210,
                AcceleratorKind::Vulkan | AcceleratorKind::DirectMl => 180,
                AcceleratorKind::Cpu => 60,
                AcceleratorKind::MmxSse => 20,
            }
        }
    }
}

fn pick_model_for_task(task: ComputeTaskKind, loaded: &[String]) -> Option<String> {
    let needle = match task {
        ComputeTaskKind::Embedding => "embed",
        ComputeTaskKind::SpeechStt => "whisper",
        ComputeTaskKind::SpeechTts => "tts",
        ComputeTaskKind::VisionOcr => "vl",
        ComputeTaskKind::ChatLlm
        | ComputeTaskKind::FocusPredict
        | ComputeTaskKind::TileClassifier
        | ComputeTaskKind::Custom => "",
    };
    if !needle.is_empty()
        && let Some(hit) = loaded
            .iter()
            .find(|m| m.to_ascii_lowercase().contains(needle))
    {
        return Some(hit.clone());
    }
    loaded.first().cloned()
}

fn default_model_for_task(task: ComputeTaskKind) -> &'static str {
    match task {
        ComputeTaskKind::ChatLlm => "aion-local",
        ComputeTaskKind::Embedding => "qwen3-embedding",
        ComputeTaskKind::VisionOcr => "florence-2",
        ComputeTaskKind::SpeechStt => "whisper-large-v3-turbo",
        ComputeTaskKind::SpeechTts => "supertonic-3",
        ComputeTaskKind::FocusPredict => "predictor-v2",
        ComputeTaskKind::TileClassifier => "tile-classifier-v1",
        ComputeTaskKind::Custom => "default",
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn iso8601_now_utc() -> String {
    seelen_core::chrono::Utc::now().to_rfc3339()
}

fn detect_hostname() -> String {
    sysinfo::System::host_name()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "win11-console".to_owned())
}

fn normalize_metadata(
    provided: Option<ContextMetadata>,
    default_app_id: &str,
) -> ContextMetadata {
    let mut meta = provided.unwrap_or_default();
    if meta.source.is_none() {
        meta.source = Some(AppIdentifier {
            app_id: default_app_id.to_owned(),
            instance_id: None,
            node_id: Some(NodeId::local()),
        });
    }
    if meta
        .timestamp
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .is_empty()
    {
        meta.timestamp = Some(iso8601_now_utc());
    }
    if meta
        .trace_id
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .is_empty()
    {
        meta.trace_id = Some(uuid::Uuid::new_v4().to_string());
    }
    meta
}

fn resolve_surface_dimensions(surface_id: &SurfaceId) -> (u32, u32) {
    if let Ok(hwnd) = isize::from_str_radix(surface_id.as_str().trim(), 16) {
        let win = crate::windows_api::window::Window::from(hwnd);
        if win.is_window()
            && let Ok(r) = win.inner_rect()
        {
            let w = r.width().max(1) as u32;
            let h = r.height().max(1) as u32;
            return (w, h);
        }
    }
    (1280, 720)
}

fn probe_free_ram_mb() -> u64 {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.free_memory() / (1024 * 1024)
}

fn detect_cpu_accelerator() -> ComputeAccelerator {
    let mut sys = sysinfo::System::new();
    sys.refresh_cpu_all();
    let cores = sys.cpus().len().max(1);
    let brand = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_owned())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| format!("{} CPU", std::env::consts::ARCH));
    let simd = detect_simd_label();
    ComputeAccelerator {
        id: "cpu0".to_owned(),
        kind: AcceleratorKind::Cpu,
        name: format!("{brand} ({cores}c, {simd})"),
        vram_total_mb: 0,
        vram_free_mb: 0,
        int8_tops: None,
        available: true,
    }
}

fn detect_simd_label() -> &'static str {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::arch::is_x86_feature_detected!("avx512f") {
            return "AVX-512";
        }
        if std::arch::is_x86_feature_detected!("avx2") {
            return "AVX2";
        }
        if std::arch::is_x86_feature_detected!("sse4.2") {
            return "SSE4.2";
        }
        "SSE2"
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        std::env::consts::ARCH
    }
}

fn trim_wide(raw: &[u16]) -> String {
    let end = raw.iter().position(|c| *c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DxgiAdapterKey {
    luid_high: i32,
    luid_low: u32,
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    dedicated_video_memory: u64,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn dedupe_dxgi_adapters(
    entries: impl IntoIterator<Item = (DxgiAdapterKey, ComputeAccelerator)>,
) -> Vec<ComputeAccelerator> {
    let mut seen_luids: HashSet<(i32, u32)> = HashSet::new();
    let mut seen_devices: HashSet<(u32, u32, u32, u64)> = HashSet::new();
    let mut out = Vec::new();

    for (key, accel) in entries {
        let luid_key = (key.luid_high, key.luid_low);
        let device_key = (
            key.vendor_id,
            key.device_id,
            key.sub_sys_id,
            key.dedicated_video_memory,
        );
        if seen_luids.contains(&luid_key) || seen_devices.contains(&device_key) {
            continue;
        }
        seen_luids.insert(luid_key);
        seen_devices.insert(device_key);
        out.push(accel);
    }
    out
}

#[cfg(windows)]
fn probe_dxgi_accelerators() -> Vec<ComputeAccelerator> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
        IDXGIFactory1,
    };
    use windows_core::Interface;

    let mut entries = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };

    let mut index = 0u32;
    loop {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        let current_idx = index;
        index += 1;

        let Ok(desc): std::result::Result<DXGI_ADAPTER_DESC1, _> = (unsafe { adapter.GetDesc1() })
        else {
            continue;
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 || desc.VendorId == 0x1414 {
            continue;
        }

        let name = trim_wide(&desc.Description);
        let lower = name.to_ascii_lowercase();
        let kind = if lower.contains("npu") || lower.contains("ai boost") || lower.contains("neural")
        {
            AcceleratorKind::OpenVinoNpu
        } else {
            match desc.VendorId {
                0x10DE => AcceleratorKind::Cuda,
                0x8086 => AcceleratorKind::OpenVinoGpu,
                0x1002 => AcceleratorKind::Vulkan,
                _ => AcceleratorKind::DirectMl,
            }
        };

        let vram_total_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
        let vram_free_mb = if let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if unsafe {
                adapter3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
            }
            .is_ok()
            {
                info.Budget.saturating_sub(info.CurrentUsage) / (1024 * 1024)
            } else {
                vram_total_mb
            }
        } else {
            vram_total_mb
        };

        let key = DxgiAdapterKey {
            luid_high: desc.AdapterLuid.HighPart,
            luid_low: desc.AdapterLuid.LowPart,
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            sub_sys_id: desc.SubSysId,
            dedicated_video_memory: desc.DedicatedVideoMemory as u64,
        };

        entries.push((
            key,
            ComputeAccelerator {
                id: format!("dxgi-{current_idx}"),
                kind,
                name,
                vram_total_mb,
                vram_free_mb,
                int8_tops: None,
                available: true,
            },
        ));
    }
    dedupe_dxgi_adapters(entries)
}

#[cfg(not(windows))]
fn probe_dxgi_accelerators() -> Vec<ComputeAccelerator> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nai_desk_abi::stream::SeatLeaseMode;

    #[test]
    fn hlc_stamp_remains_strictly_monotonic_with_retro_and_drifted_clocks() {
        let bridge = SeelenWin32Bridge::new();
        let t0 = bridge.current_hlc();

        // Simulate a retro node with a dead CMOS battery (epoch 0)
        let dead_retro = HlcStamp::new(0, 99, "win98-retro");
        let t1 = bridge.tick_hlc(Some(&dead_retro));
        assert!(t1 > t0);
        assert!(t1 > dead_retro);

        // Simulate a node ahead in wall clock
        let future_remote = HlcStamp::new(t1.wall_ms.saturating_add(50_000), 4, "xfce-peer");
        let t2 = bridge.tick_hlc(Some(&future_remote));
        assert!(t2 > future_remote);
        assert!(t2 > t1);
        assert_eq!(t2.wall_ms, future_remote.wall_ms);
        assert_eq!(t2.logical, 5);
    }

    #[test]
    fn fdc3_context_broadcast_and_intent_metadata_roundtrip() {
        let bridge = SeelenWin32Bridge::new();
        let mut ctx = DeskContext::new("fdc3.instrument");
        ctx.id = Some(serde_json::json!({ "ticker": "NVDA" }));
        ctx.name = Some("NVIDIA Corporation".to_owned());
        ctx.payload
            .insert("exchange".to_owned(), serde_json::json!("NASDAQ"));

        let meta = ContextMetadata {
            source: Some(AppIdentifier {
                app_id: "command-deck".to_owned(),
                instance_id: Some("deck-1".to_owned()),
                node_id: Some(NodeId::local()),
            }),
            timestamp: Some("2026-12-10T15:30:00Z".to_owned()),
            trace_id: Some("trace-fdc3-roundtrip".to_owned()),
        };

        let delivered = bridge
            .broadcast(ctx.clone(), Some(meta.clone()))
            .expect("broadcast succeeds");
        assert_eq!(delivered.trace_id.as_deref(), Some("trace-fdc3-roundtrip"));

        let fetched = bridge
            .get_current_context("fdc3.instrument")
            .expect("get_current_context succeeds")
            .expect("context present on default nai.lattice channel");
        assert_eq!(fetched.context, ctx);
        assert_eq!(fetched.metadata, Some(delivered));

        let resolution = bridge
            .raise_intent(IntentRequest {
                intent: "ViewChart".to_owned(),
                context: ctx.clone(),
                target: Some(AppIdentifier {
                    app_id: "nai-signal".to_owned(),
                    instance_id: None,
                    node_id: Some(NodeId::local()),
                }),
                metadata: Some(meta),
            })
            .expect("raise_intent succeeds");
        assert_eq!(resolution.intent, "ViewChart");
        assert_eq!(resolution.source.app_id, "nai-signal");
        assert_eq!(resolution.version.as_deref(), Some("3.0"));
        assert_eq!(resolution.result_context, Some(ctx));
        assert_eq!(bridge.intent_history().len(), 1);
    }

    #[test]
    fn seat_input_lease_enforces_operator_override_preemption() {
        let bridge = SeelenWin32Bridge::new();
        let node = NodeId::local();
        let surface = SurfaceId::new("0xbeef");

        // Starts ungranted -> fail closed
        assert!(matches!(
            bridge.validate_ai_input(&node, &surface),
            Err(ProtocolError::LeasePreempted { .. })
        ));

        // Grant AI lease when no operator preemption happened yet
        let lease = bridge
            .acquire_input_lease(&node, &surface, "npilot-automation", 5_000)
            .expect("AI lease granted");
        assert_eq!(lease.mode, SeatLeaseMode::AiAutonomous);
        bridge
            .validate_ai_input(&node, &surface)
            .expect("AI input permitted under active lease");

        // Operator preempts -> immediate OperatorOverride, AI fails closed inside cooldown
        let preempted = bridge
            .preempt_by_operator(&node, &surface)
            .expect("operator preemption succeeds");
        assert_eq!(preempted.mode, SeatLeaseMode::OperatorOverride);
        assert!(matches!(
            bridge.validate_ai_input(&node, &surface),
            Err(ProtocolError::LeasePreempted { .. })
        ));
        assert!(matches!(
            bridge.acquire_input_lease(&node, &surface, "npilot-automation", 5_000),
            Err(ProtocolError::LeasePreempted { remaining_ms }) if remaining_ms > 0
        ));
    }

    #[test]
    fn compute_pool_routing_respects_task_affinity_and_vram_constraints() {
        let bridge = SeelenWin32Bridge::new();
        let accelerators = vec![
            ComputeAccelerator {
                id: "npu-0".to_owned(),
                kind: AcceleratorKind::OpenVinoNpu,
                name: "OpenVINO NPU".to_owned(),
                vram_total_mb: 0,
                vram_free_mb: 0,
                int8_tops: None,
                available: true,
            },
            ComputeAccelerator {
                id: "dxgi-0".to_owned(),
                kind: AcceleratorKind::Cuda,
                name: "NVIDIA GeForce RTX 4090".to_owned(),
                vram_total_mb: 24_576,
                vram_free_mb: 20_000,
                int8_tops: None,
                available: true,
            },
        ];
        let loaded_models = vec![
            "aion-npu-q4".to_owned(),
            "whisper-large-v3-turbo".to_owned(),
        ];
        let inv = bridge.build_compute_inventory_from_sources(accelerators, loaded_models, 32_768);
        assert!(inv.accelerators.iter().any(|a| a.kind == AcceleratorKind::OpenVinoNpu));
        assert!(inv.accelerators.iter().any(|a| a.kind == AcceleratorKind::Cuda));
        assert!(inv.accelerators.iter().any(|a| a.kind == AcceleratorKind::Cpu));

        // STT prefers OpenVINO NPU
        let stt_decision = route_over_inventories(
            &[inv.clone()],
            &ComputeDispatchRequest {
                request_id: "req-stt".to_owned(),
                origin_node: NodeId::local(),
                task_kind: ComputeTaskKind::SpeechStt,
                model_id: None,
                preferred_node: None,
                preferred_accelerator: None,
                min_vram_mb: None,
                payload: serde_json::json!({}),
                deadline_ms: None,
            },
        )
        .expect("STT routed");
        assert_eq!(stt_decision.accelerator_kind, AcceleratorKind::OpenVinoNpu);
        assert_eq!(stt_decision.model_id, "whisper-large-v3-turbo");

        // Chat LLM with 16 GB VRAM requirement routes to CUDA GPU
        let chat_decision = route_over_inventories(
            &[inv],
            &ComputeDispatchRequest {
                request_id: "req-chat".to_owned(),
                origin_node: NodeId::local(),
                task_kind: ComputeTaskKind::ChatLlm,
                model_id: Some("qwen3-32b".to_owned()),
                preferred_node: None,
                preferred_accelerator: None,
                min_vram_mb: Some(16_384),
                payload: serde_json::json!({}),
                deadline_ms: None,
            },
        )
        .expect("Chat routed");
        assert_eq!(chat_decision.accelerator_kind, AcceleratorKind::Cuda);
        assert_eq!(chat_decision.accelerator_id, "dxgi-0");
    }

    struct MockExternalSeat {
        node_id: NodeId,
        os_family: OsFamily,
        focused_surfaces: Mutex<Vec<SurfaceId>>,
    }

    impl WorkstationPlane for MockExternalSeat {
        fn node_descriptor(&self) -> AbiResult<NodeDescriptor> {
            Ok(NodeDescriptor {
                id: self.node_id.clone(),
                hostname: format!("host-{}", self.node_id.as_str()),
                os_family: self.os_family.clone(),
                arch: "pa-risc".to_owned(),
                role: NodeRole::SeatHost,
                capabilities: vec![
                    "desk.windows".to_owned(),
                    "desk.monitors".to_owned(),
                    "desk.app.launch".to_owned(),
                ],
                online: true,
                hlc_ms: 1_796_918_400_500,
            })
        }

        fn list_nodes(&self) -> AbiResult<Vec<NodeDescriptor>> {
            Ok(vec![self.node_descriptor()?])
        }

        fn list_monitors(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<MonitorRef>> {
            Ok(vec![MonitorRef {
                id: "x11-screen-0".to_owned(),
                name: "CDE Display :0".to_owned(),
                bounds: Rect2D::new(0, 0, 1280, 1024),
                scale_factor: 1.0,
                is_primary: true,
            }])
        }

        fn list_surfaces(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<SurfaceDescriptor>> {
            Ok(vec![SurfaceDescriptor {
                id: SurfaceId::new("xid-0x40001"),
                node_id: self.node_id.clone(),
                title: "dtterm - HP-UX".to_owned(),
                app_id: "dtterm".to_owned(),
                pid: 1024,
                bounds: Rect2D::new(50, 50, 800, 600),
                focused: true,
                minimized: false,
                monitor_id: Some("x11-screen-0".to_owned()),
            }])
        }

        fn focus_surface(&self, node_id: &NodeId, surface_id: &SurfaceId) -> AbiResult<()> {
            assert_eq!(node_id, &self.node_id);
            self.focused_surfaces
                .lock()
                .expect("lock focused_surfaces")
                .push(surface_id.clone());
            Ok(())
        }

        fn launch_app(&self, request: AppLaunchRequest) -> AbiResult<AppLaunchReceipt> {
            Ok(AppLaunchReceipt {
                node_id: self.node_id.clone(),
                app_id: request.app_id,
                pid: Some(4096),
                surface_id: Some(SurfaceId::new("xid-0x40002")),
            })
        }

        fn record_focus_event(&self, _event: FocusTelemetryEvent) -> AbiResult<()> {
            Ok(())
        }
    }

    struct MockSeatRpcTransport {
        node_id: NodeId,
        os_family: OsFamily,
        calls: Mutex<Vec<(String, serde_json::Value)>>,
    }

    impl ExtensionIpcTransport for MockSeatRpcTransport {
        fn transport_kind(&self) -> &'static str {
            "mock_seat_rpc"
        }

        fn target_label(&self) -> String {
            format!("mock://{}", self.node_id.as_str())
        }

        fn call(&self, method: &str, params: serde_json::Value) -> AbiResult<serde_json::Value> {
            self.calls
                .lock()
                .expect("lock calls")
                .push((method.to_owned(), params));

            match method {
                "desk.node_descriptor" => Ok(serde_json::to_value(NodeDescriptor {
                    id: self.node_id.clone(),
                    hostname: "sparc-enterprise-t5240".to_owned(),
                    os_family: self.os_family.clone(),
                    arch: "sparc64".to_owned(),
                    role: NodeRole::SeatHost,
                    capabilities: vec!["desk.windows".to_owned(), "desk.monitors".to_owned()],
                    online: true,
                    hlc_ms: 1_796_918_400_800,
                })
                .unwrap()),
                "desk.list_monitors" => Ok(serde_json::to_value(vec![MonitorRef {
                    id: "solaris-fb0".to_owned(),
                    name: "Sun XVR-1000".to_owned(),
                    bounds: Rect2D::new(0, 0, 1920, 1200),
                    scale_factor: 1.0,
                    is_primary: true,
                }])
                .unwrap()),
                "desk.list_surfaces" => Ok(serde_json::to_value(vec![SurfaceDescriptor {
                    id: SurfaceId::new("xid-0x80005"),
                    node_id: self.node_id.clone(),
                    title: "OpenWindows cmdtool".to_owned(),
                    app_id: "cmdtool".to_owned(),
                    pid: 5150,
                    bounds: Rect2D::new(0, 0, 1024, 768),
                    focused: false,
                    minimized: false,
                    monitor_id: Some("solaris-fb0".to_owned()),
                }])
                .unwrap()),
                "desk.focus_surface" => Ok(serde_json::json!({ "focused": true })),
                "desk.launch_app" => Ok(serde_json::to_value(AppLaunchReceipt {
                    node_id: self.node_id.clone(),
                    app_id: "dtfile".to_owned(),
                    pid: Some(6120),
                    surface_id: Some(SurfaceId::new("xid-0x80006")),
                })
                .unwrap()),
                other => Err(ProtocolError::Transport {
                    message: format!("unexpected seat method: {other}"),
                }),
            }
        }
    }

    #[test]
    fn seat_driver_registry_routes_in_process_and_proxy_unix_seats_cleanly() {
        let bridge = SeelenWin32Bridge::new();

        // Register an in-process HP-UX seat driver
        let hpux_id = NodeId::new("hpux-rp3440");
        let hpux_seat = Arc::new(MockExternalSeat {
            node_id: hpux_id.clone(),
            os_family: OsFamily::HpUx,
            focused_surfaces: Mutex::new(Vec::new()),
        });
        bridge
            .register_seat(hpux_id.clone(), hpux_seat.clone())
            .expect("register HP-UX seat");

        // Register an out-of-process ProcessProxySeatDriver for Sun Solaris
        let solaris_id = NodeId::new("solaris-sparc-01");
        let solaris_tx = Arc::new(MockSeatRpcTransport {
            node_id: solaris_id.clone(),
            os_family: OsFamily::SunSolaris,
            calls: Mutex::new(Vec::new()),
        });
        let solaris_proxy = Arc::new(ProcessProxySeatDriver::new(
            solaris_id.clone(),
            solaris_tx.clone(),
        ));
        bridge
            .register_seat(solaris_id.clone(), solaris_proxy)
            .expect("register Sun Solaris proxy seat");

        // list_nodes() returns local + HP-UX + Sun Solaris seats
        let nodes = bridge.list_nodes().expect("list_nodes succeeds");
        assert!(nodes.iter().any(|n| n.id.is_local() && n.os_family == OsFamily::Windows11));
        assert!(nodes.iter().any(|n| n.id == hpux_id && n.os_family == OsFamily::HpUx));
        assert!(
            nodes
                .iter()
                .any(|n| n.id == solaris_id && n.os_family == OsFamily::SunSolaris)
        );

        // Route list_monitors / list_surfaces / focus_surface / launch_app to HP-UX seat
        let hpux_monitors = bridge
            .list_monitors(Some(&hpux_id))
            .expect("list_monitors routes to HP-UX");
        assert_eq!(hpux_monitors[0].id, "x11-screen-0");

        let hpux_surfaces = bridge
            .list_surfaces(Some(&hpux_id))
            .expect("list_surfaces routes to HP-UX");
        assert_eq!(hpux_surfaces[0].id, SurfaceId::new("xid-0x40001"));

        bridge
            .focus_surface(&hpux_id, &SurfaceId::new("xid-0x40001"))
            .expect("focus_surface routes to HP-UX");
        assert_eq!(
            hpux_seat.focused_surfaces.lock().unwrap().as_slice(),
            &[SurfaceId::new("xid-0x40001")]
        );

        // Route list_surfaces / focus_surface / launch_app through ProcessProxySeatDriver (Solaris)
        let solaris_surfaces = bridge
            .list_surfaces(Some(&solaris_id))
            .expect("list_surfaces routes through ProcessProxySeatDriver");
        assert_eq!(solaris_surfaces[0].id, SurfaceId::new("xid-0x80005"));

        bridge
            .focus_surface(&solaris_id, &SurfaceId::new("xid-0x80005"))
            .expect("focus_surface routes through ProcessProxySeatDriver");

        let launched = bridge
            .launch_app(AppLaunchRequest {
                node_id: Some(solaris_id.clone()),
                app_id: "dtfile".to_owned(),
                args: vec![],
                working_dir: None,
            })
            .expect("launch_app routes through ProcessProxySeatDriver");
        assert_eq!(launched.node_id, solaris_id);
        assert_eq!(launched.pid, Some(6120));

        let recorded_methods: Vec<String> = solaris_tx
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
            .collect();
        assert!(recorded_methods.contains(&"desk.node_descriptor".to_owned()));
        assert!(recorded_methods.contains(&"desk.list_surfaces".to_owned()));
        assert!(recorded_methods.contains(&"desk.focus_surface".to_owned()));
        assert!(recorded_methods.contains(&"desk.launch_app".to_owned()));

        // Unregistering removes the seat cleanly
        assert!(bridge.unregister_seat(&hpux_id).expect("unregister HP-UX"));
        assert!(matches!(
            bridge.list_surfaces(Some(&hpux_id)),
            Err(ProtocolError::NodeNotFound { .. })
        ));
    }

    #[test]
    fn load_seats_from_manifest_populates_solaris_and_xfce_nodes() {
        let unique = format!(
            "nai-seats-test-{}-{}",
            std::process::id(),
            now_unix_ms()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let xfce_worker = dir.join("xfce-seat-mock.cmd");
        std::fs::write(
            &xfce_worker,
            "@echo off\r\necho {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"id\":\"xfce-workstation-01\",\"hostname\":\"xfce-box\",\"os_family\":\"linux_xfce\",\"arch\":\"x86_64\",\"role\":\"seat_host\",\"capabilities\":[\"desk.windows\",\"desk.monitors\"],\"online\":true,\"hlc_ms\":1796918400999}}\r\n",
        )
        .expect("write xfce mock worker");

        let seats_path = dir.join("seats.json");
        let manifest_json = serde_json::json!([
            {
                "node_id": "solaris-sparc-prod",
                "os_family": "sun_solaris",
                "transport": "named_pipe",
                "target": r"\\.\pipe\nai-seat-solaris-test",
                "args": [],
                "enabled": true
            },
            {
                "node_id": "xfce-workstation-01",
                "os_family": "linux_xfce",
                "transport": "managed_worker",
                "target": "cmd",
                "args": ["/c", xfce_worker.to_string_lossy().into_owned()],
                "enabled": true
            },
            {
                "node_id": "winxp-disabled",
                "os_family": "windows_xp",
                "transport": "named_pipe",
                "target": r"\\.\pipe\nai-seat-winxp-disabled",
                "args": [],
                "enabled": false
            }
        ]);
        std::fs::write(
            &seats_path,
            serde_json::to_string_pretty(&manifest_json).expect("serialize seats.json"),
        )
        .expect("write seats.json");

        let bridge = SeelenWin32Bridge::new();
        let count = bridge
            .load_seats_from_manifest(&seats_path)
            .expect("load_seats_from_manifest succeeds");
        assert_eq!(count, 2);

        let solaris_id = NodeId::new("solaris-sparc-prod");
        let xfce_id = NodeId::new("xfce-workstation-01");
        let disabled_id = NodeId::new("winxp-disabled");
        assert!(bridge.seat_driver(&solaris_id).is_some());
        assert!(bridge.seat_driver(&xfce_id).is_some());
        assert!(bridge.seat_driver(&disabled_id).is_none());

        let nodes = bridge.list_nodes().expect("list_nodes succeeds");
        let solaris = nodes
            .iter()
            .find(|n| n.id == solaris_id)
            .expect("sun_solaris node populated in list_nodes");
        assert_eq!(solaris.os_family, OsFamily::SunSolaris);
        assert!(!solaris.online);

        let xfce = nodes
            .iter()
            .find(|n| n.id == xfce_id)
            .expect("linux_xfce node populated in list_nodes");
        assert_eq!(xfce.os_family, OsFamily::LinuxXfce);
        assert_eq!(xfce.hostname, "xfce-box");
        assert!(xfce.online);

        assert!(nodes.iter().all(|n| n.id != disabled_id));

        // Also verify optional "seats" array inside extensions.json via discover_external_seats_in
        let ext_dir = dir.join("ext");
        std::fs::create_dir_all(&ext_dir).expect("create ext dir");
        std::fs::write(
            ext_dir.join("extensions.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "schema": "nai.extensions.manifest.v1",
                "seats": [
                    {
                        "node_id": "hpux-rp3440-ext",
                        "os_family": "hp_ux",
                        "transport": "named_pipe",
                        "target": r"\\.\pipe\nai-seat-hpux-test",
                        "args": [],
                        "enabled": true
                    }
                ]
            }))
            .expect("serialize extensions.json"),
        )
        .expect("write extensions.json");

        let bridge2 = SeelenWin32Bridge::new();
        let ext_count = bridge2
            .discover_external_seats_in(&ext_dir)
            .expect("discover_external_seats_in succeeds");
        assert_eq!(ext_count, 1);
        let nodes2 = bridge2.list_nodes().expect("list_nodes succeeds");
        assert!(
            nodes2
                .iter()
                .any(|n| n.id == NodeId::new("hpux-rp3440-ext") && n.os_family == OsFamily::HpUx)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dedupe_dxgi_adapters_collapses_duplicate_rtx_4090_and_keeps_distinct_gpus() {
        let make_accel = |id: &str, kind: AcceleratorKind, name: &str, vram_mb: u64| {
            ComputeAccelerator {
                id: id.to_owned(),
                kind,
                name: name.to_owned(),
                vram_total_mb: vram_mb,
                vram_free_mb: vram_mb.saturating_sub(512),
                int8_tops: None,
                available: true,
            }
        };

        let rtx_device_mem = 24_564u64 * 1024 * 1024;
        let rtx_key_0 = DxgiAdapterKey {
            luid_high: 0,
            luid_low: 0x0001_A2B3,
            vendor_id: 0x10DE,
            device_id: 0x2684,
            sub_sys_id: 0x4090_1458,
            dedicated_video_memory: rtx_device_mem,
        };
        // Same LUID + same device (virtual/VR display adapter duplicate)
        let rtx_key_1 = rtx_key_0;
        // Distinct LUID, identical physical device signature (VendorId, DeviceId, SubSysId, DedicatedVideoMemory)
        let rtx_key_2 = DxgiAdapterKey {
            luid_high: 0,
            luid_low: 0x0001_FFFF,
            ..rtx_key_0
        };
        // Distinct physical GPU (Intel UHD / Arc)
        let intel_key = DxgiAdapterKey {
            luid_high: 0,
            luid_low: 0x0002_C4D5,
            vendor_id: 0x8086,
            device_id: 0xA780,
            sub_sys_id: 0x8888_1043,
            dedicated_video_memory: 128 * 1024 * 1024,
        };

        let deduped = dedupe_dxgi_adapters(vec![
            (
                rtx_key_0,
                make_accel("dxgi-0", AcceleratorKind::Cuda, "NVIDIA GeForce RTX 4090", 24_564),
            ),
            (
                rtx_key_1,
                make_accel("dxgi-1", AcceleratorKind::Cuda, "NVIDIA GeForce RTX 4090", 24_564),
            ),
            (
                rtx_key_2,
                make_accel("dxgi-2", AcceleratorKind::Cuda, "NVIDIA GeForce RTX 4090", 24_564),
            ),
            (
                intel_key,
                make_accel("dxgi-3", AcceleratorKind::OpenVinoGpu, "Intel(R) UHD Graphics 770", 128),
            ),
        ]);

        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].id, "dxgi-0");
        assert_eq!(deduped[0].name, "NVIDIA GeForce RTX 4090");
        assert_eq!(deduped[1].id, "dxgi-3");
        assert_eq!(deduped[1].name, "Intel(R) UHD Graphics 770");
    }
}
