//! Linux XFCE / X11 (`Tauri feat/cef`) Workstation ABI host scaffold (`UnixDeskHost`).
//!
//! Provides platform-neutral EWMH/X11 property parsing, dock strut
//! computation (`_NET_WM_STRUT_PARTIAL`), and a complete `nai-desk-abi`
//! implementation (`WorkstationPlane`, `FdcBusPort`, `StreamSeatPort`,
//! `ComputePoolPort`) with zero `Command::new` subprocess spawns.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use nai_desk_abi::compute::{
    AcceleratorKind, ComputeAccelerator, ComputeDispatchRequest, ComputeInventory,
    ComputePoolPort, ComputeRouteDecision,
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
use nai_desk_abi::{AbiResult, ProtocolError};
use parking_lot::RwLock;

use super::seelen_win32_bridge::{DEFAULT_FDC_CHANNEL, SeatDriverRegistry, route_over_inventories};

const DEFAULT_HUMAN_PREEMPT_MS: u64 = 1500;
const MAX_FOCUS_HISTORY: usize = 64;
const MAX_INTENT_HISTORY: usize = 128;
const MAX_ACTIVE_STREAMS: usize = 64;

/// Parsed EWMH `_NET_WM_STATE` flags for an X11 window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EwmhWindowState {
    pub hidden: bool,
    pub maximized_vert: bool,
    pub maximized_horz: bool,
    pub fullscreen: bool,
    pub above: bool,
    pub below: bool,
    pub sticky: bool,
    pub skip_taskbar: bool,
    pub skip_pager: bool,
    pub focused: bool,
    pub demands_attention: bool,
}

impl EwmhWindowState {
    /// Map EWMH `_NET_WM_STATE_*` atom names into structured flags.
    #[must_use]
    pub fn from_atoms<S: AsRef<str>>(atoms: &[S]) -> Self {
        let mut state = Self::default();
        for atom in atoms {
            match atom.as_ref().trim() {
                "_NET_WM_STATE_HIDDEN" => state.hidden = true,
                "_NET_WM_STATE_MAXIMIZED_VERT" => state.maximized_vert = true,
                "_NET_WM_STATE_MAXIMIZED_HORZ" => state.maximized_horz = true,
                "_NET_WM_STATE_FULLSCREEN" => state.fullscreen = true,
                "_NET_WM_STATE_ABOVE" => state.above = true,
                "_NET_WM_STATE_BELOW" => state.below = true,
                "_NET_WM_STATE_STICKY" => state.sticky = true,
                "_NET_WM_STATE_SKIP_TASKBAR" => state.skip_taskbar = true,
                "_NET_WM_STATE_SKIP_PAGER" => state.skip_pager = true,
                "_NET_WM_STATE_FOCUSED" => state.focused = true,
                "_NET_WM_STATE_DEMANDS_ATTENTION" => state.demands_attention = true,
                _ => {}
            }
        }
        state
    }
}

/// EWMH `_NET_WM_WINDOW_TYPE` classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EwmhWindowType {
    Normal,
    Dock,
    Desktop,
    Toolbar,
    Menu,
    Utility,
    Splash,
    Dialog,
    Other,
}

impl EwmhWindowType {
    #[must_use]
    pub fn from_atom(atom: &str) -> Self {
        match atom.trim() {
            "_NET_WM_WINDOW_TYPE_NORMAL" => Self::Normal,
            "_NET_WM_WINDOW_TYPE_DOCK" => Self::Dock,
            "_NET_WM_WINDOW_TYPE_DESKTOP" => Self::Desktop,
            "_NET_WM_WINDOW_TYPE_TOOLBAR" => Self::Toolbar,
            "_NET_WM_WINDOW_TYPE_MENU" => Self::Menu,
            "_NET_WM_WINDOW_TYPE_UTILITY" => Self::Utility,
            "_NET_WM_WINDOW_TYPE_SPLASH" => Self::Splash,
            "_NET_WM_WINDOW_TYPE_DIALOG" => Self::Dialog,
            _ => Self::Other,
        }
    }
}

/// Cached X11/EWMH metadata for one XID window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EwmhWindowMetadata {
    pub xid: u32,
    pub title: String,
    pub wm_class: Option<(String, String)>,
    pub pid: u32,
    pub bounds: Rect2D,
    pub state_atoms: Vec<String>,
    pub window_type: Option<String>,
    pub monitor_id: Option<String>,
}

/// Dock edge used when computing X11 `_NET_WM_STRUT_PARTIAL` reservations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockEdge {
    Left,
    Right,
    Top,
    Bottom,
}

/// Decode a raw little-endian X11 `_NET_CLIENT_LIST` (`WINDOW[]` / `CARDINAL[]`) byte slice.
pub fn decode_ewmh_xid_array(raw_le_bytes: &[u8]) -> AbiResult<Vec<u32>> {
    if !raw_le_bytes.len().is_multiple_of(4) {
        return Err(ProtocolError::InvalidArgument {
            field: "_NET_CLIENT_LIST".to_owned(),
            reason: format!(
                "XID array length {} is not a multiple of 4 bytes",
                raw_le_bytes.len()
            ),
        });
    }
    Ok(raw_le_bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .filter(|&xid| xid != 0)
        .collect())
}

/// Parse an X11 `WM_CLASS` property (`instance\0class\0`) into `(instance, class)`.
#[must_use]
pub fn parse_wm_class_property(raw: &[u8]) -> Option<(String, String)> {
    let mut parts = raw
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned());
    let instance = parts.next()?;
    let class = parts.next().unwrap_or_else(|| instance.clone());
    Some((instance, class))
}

/// Parse an X11/XFCE EWMH `_NET_CLIENT_LIST` into canonical [`SurfaceDescriptor`] entries.
///
/// Filters out `_NET_WM_WINDOW_TYPE_DOCK`, `_NET_WM_WINDOW_TYPE_DESKTOP`, and
/// `_NET_WM_STATE_SKIP_TASKBAR` surfaces so XFCE panels/wallpapers stay excluded.
#[must_use]
pub fn parse_ewmh_window_list(
    node_id: &NodeId,
    client_xids: &[u32],
    active_xid: Option<u32>,
    metadata: &BTreeMap<u32, EwmhWindowMetadata>,
) -> Vec<SurfaceDescriptor> {
    let mut out = Vec::with_capacity(client_xids.len());
    for &xid in client_xids {
        let Some(meta) = metadata.get(&xid) else {
            continue;
        };
        if let Some(ref wtype) = meta.window_type {
            match EwmhWindowType::from_atom(wtype) {
                EwmhWindowType::Dock | EwmhWindowType::Desktop => continue,
                _ => {}
            }
        }
        let state = EwmhWindowState::from_atoms(&meta.state_atoms);
        if state.skip_taskbar {
            continue;
        }
        let app_id = meta
            .wm_class
            .as_ref()
            .and_then(|(inst, cls)| {
                let c = cls.trim();
                let i = inst.trim();
                if !c.is_empty() {
                    Some(c.to_owned())
                } else if !i.is_empty() {
                    Some(i.to_owned())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| "x11-window".to_owned());

        out.push(SurfaceDescriptor {
            id: SurfaceId::new(format!("xid-0x{xid:x}")),
            node_id: node_id.clone(),
            title: meta.title.clone(),
            app_id,
            pid: meta.pid,
            bounds: meta.bounds,
            focused: active_xid == Some(xid) || state.focused,
            minimized: state.hidden,
            monitor_id: meta.monitor_id.clone(),
        });
    }
    out
}

/// Compute the 12-cardinal EWMH `_NET_WM_STRUT_PARTIAL` reservation array for a dock/panel
/// positioned along `edge` of `monitor_bounds`.
///
/// Layout: `[left, right, top, bottom, left_start_y, left_end_y, right_start_y, right_end_y, top_start_x, top_end_x, bottom_start_x, bottom_end_x]`.
#[must_use]
pub fn ewmh_strut_for_dock(edge: DockEdge, dock_bounds: Rect2D, monitor_bounds: Rect2D) -> [u32; 12] {
    let mut strut = [0u32; 12];
    if dock_bounds.is_empty() || monitor_bounds.is_empty() {
        return strut;
    }

    let mon_left = monitor_bounds.x;
    let mon_top = monitor_bounds.y;
    let mon_right = mon_left.saturating_add_unsigned(monitor_bounds.width);
    let mon_bottom = mon_top.saturating_add_unsigned(monitor_bounds.height);

    let dock_left = dock_bounds.x.clamp(mon_left, mon_right);
    let dock_top = dock_bounds.y.clamp(mon_top, mon_bottom);
    let dock_right = dock_bounds
        .x
        .saturating_add_unsigned(dock_bounds.width)
        .clamp(dock_left, mon_right);
    let dock_bottom = dock_bounds
        .y
        .saturating_add_unsigned(dock_bounds.height)
        .clamp(dock_top, mon_bottom);

    let span_x_start = dock_left.max(0) as u32;
    let span_x_end = dock_right.saturating_sub(1).max(dock_left).max(0) as u32;
    let span_y_start = dock_top.max(0) as u32;
    let span_y_end = dock_bottom.saturating_sub(1).max(dock_top).max(0) as u32;

    match edge {
        DockEdge::Left => {
            strut[0] = dock_bounds.width;
            strut[4] = span_y_start;
            strut[5] = span_y_end;
        }
        DockEdge::Right => {
            strut[1] = dock_bounds.width;
            strut[6] = span_y_start;
            strut[7] = span_y_end;
        }
        DockEdge::Top => {
            strut[2] = dock_bounds.height;
            strut[8] = span_x_start;
            strut[9] = span_x_end;
        }
        DockEdge::Bottom => {
            strut[3] = dock_bounds.height;
            strut[10] = span_x_start;
            strut[11] = span_x_end;
        }
    }

    strut
}

#[derive(Debug, Default)]
struct ChannelState {
    contexts: HashMap<String, ContextWithMetadata>,
    latest_type: Option<String>,
}

/// Linux XFCE / X11 (`Tauri feat/cef`) Workstation ABI host implementing
/// `WorkstationPlane`, `FdcBusPort`, `StreamSeatPort`, and `ComputePoolPort`.
pub struct UnixDeskHost {
    local_node_id: NodeId,
    hostname: String,
    arch: String,
    hlc: Mutex<HlcStamp>,
    peers: RwLock<BTreeMap<String, NodeDescriptor>>,
    seat_registry: SeatDriverRegistry,
    monitors: RwLock<Vec<MonitorRef>>,
    ewmh_client_list: RwLock<Vec<u32>>,
    ewmh_active_xid: RwLock<Option<u32>>,
    ewmh_windows: RwLock<BTreeMap<u32, EwmhWindowMetadata>>,
    focus_history: Mutex<VecDeque<FocusTelemetryEvent>>,
    active_fdc_channel: Mutex<String>,
    fdc_channels: Mutex<HashMap<String, ChannelState>>,
    fdc_intent_history: Mutex<VecDeque<IntentResolution>>,
    streams: Mutex<HashMap<String, StreamHandle>>,
    leases: Mutex<HashMap<(String, String), SeatInputLease>>,
    active_compute_jobs: AtomicU32,
    human_preempt_ms: u64,
}

impl Default for UnixDeskHost {
    fn default() -> Self {
        Self::new()
    }
}

impl UnixDeskHost {
    /// Process-wide singleton instance.
    pub fn instance() -> &'static Self {
        static HOST: LazyLock<UnixDeskHost> = LazyLock::new(UnixDeskHost::new);
        &HOST
    }

    /// Construct a fresh `UnixDeskHost` instance.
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
            monitors: RwLock::new(Vec::new()),
            ewmh_client_list: RwLock::new(Vec::new()),
            ewmh_active_xid: RwLock::new(None),
            ewmh_windows: RwLock::new(BTreeMap::new()),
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

    pub fn tick_hlc(&self, remote: Option<&HlcStamp>) -> HlcStamp {
        let mut guard = self.hlc.lock().unwrap_or_else(|e| e.into_inner());
        guard.tick(now_unix_ms(), remote)
    }

    pub fn current_hlc(&self) -> HlcStamp {
        self.hlc.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Update the cached XRandR monitor layout.
    pub fn set_monitors(&self, monitors: Vec<MonitorRef>) {
        *self.monitors.write() = monitors;
    }

    /// Update the cached EWMH `_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`, and per-XID metadata.
    pub fn set_ewmh_snapshot(
        &self,
        client_list: Vec<u32>,
        active_xid: Option<u32>,
        windows: BTreeMap<u32, EwmhWindowMetadata>,
    ) {
        *self.ewmh_client_list.write() = client_list;
        *self.ewmh_active_xid.write() = active_xid;
        *self.ewmh_windows.write() = windows;
    }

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

    pub fn remove_peer_node(&self, node_id: &NodeId) -> AbiResult<bool> {
        if node_id.is_local() {
            return Err(ProtocolError::InvalidArgument {
                field: "node_id".to_owned(),
                reason: "cannot remove local node".to_owned(),
            });
        }
        Ok(self.peers.write().remove(node_id.as_str()).is_some())
    }

    pub fn register_seat(
        &self,
        node_id: NodeId,
        driver: Arc<dyn WorkstationPlane>,
    ) -> AbiResult<()> {
        self.seat_registry.register(node_id, driver)
    }

    pub fn unregister_seat(&self, node_id: &NodeId) -> AbiResult<bool> {
        self.seat_registry.unregister(node_id)
    }

    pub fn recent_focus_events(&self) -> Vec<FocusTelemetryEvent> {
        self.focus_history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub fn active_channel(&self) -> String {
        self.active_fdc_channel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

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

        let delivered = normalize_metadata(metadata, "nai.os.xfce_host");
        let _ = self.tick_hlc(None);

        let mut channels = self.fdc_channels.lock().unwrap_or_else(|e| e.into_inner());
        let entry = channels.entry(channel.to_owned()).or_default();
        entry.latest_type = Some(ct.to_owned());
        entry.contexts.insert(
            ct.to_owned(),
            ContextWithMetadata {
                context,
                metadata: Some(delivered.clone()),
            },
        );
        Ok(delivered)
    }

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

    pub fn intent_history(&self) -> Vec<IntentResolution> {
        self.fdc_intent_history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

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

    pub fn list_streams(&self) -> Vec<StreamHandle> {
        self.streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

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
}

impl WorkstationPlane for UnixDeskHost {
    fn node_descriptor(&self) -> AbiResult<NodeDescriptor> {
        let stamp = self.current_hlc();
        Ok(NodeDescriptor {
            id: self.local_node_id.clone(),
            hostname: self.hostname.clone(),
            os_family: OsFamily::LinuxXfce,
            arch: self.arch.clone(),
            role: NodeRole::OperatorConsole,
            capabilities: vec![
                "desk.windows".to_owned(),
                "desk.monitors".to_owned(),
                "fdc.3.0".to_owned(),
                "surface.xcomposite".to_owned(),
                "compute.lusi".to_owned(),
                "mcp.server".to_owned(),
            ],
            online: true,
            hlc_ms: stamp.wall_ms,
        })
    }

    fn list_nodes(&self) -> AbiResult<Vec<NodeDescriptor>> {
        let mut nodes = vec![self.node_descriptor()?];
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
        Ok(self.monitors.read().clone())
    }

    fn list_surfaces(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<SurfaceDescriptor>> {
        if let Some(nid) = node_id
            && let Some(driver) = self.resolve_external_seat(nid)?
        {
            return driver.list_surfaces(Some(nid));
        }
        self.ensure_local_target(node_id, "desk.windows")?;
        let client_xids = self.ewmh_client_list.read();
        let active_xid = *self.ewmh_active_xid.read();
        let windows = self.ewmh_windows.read();
        Ok(parse_ewmh_window_list(
            &self.local_node_id,
            &client_xids,
            active_xid,
            &windows,
        ))
    }

    fn focus_surface(&self, node_id: &NodeId, surface_id: &SurfaceId) -> AbiResult<()> {
        let raw = surface_id.as_str().trim();
        if raw.is_empty() {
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

        let xid = parse_xid_surface_id(raw).ok_or_else(|| ProtocolError::SurfaceNotFound {
            surface_id: raw.to_owned(),
        })?;
        if !self.ewmh_windows.read().contains_key(&xid) {
            return Err(ProtocolError::SurfaceNotFound {
                surface_id: raw.to_owned(),
            });
        }
        *self.ewmh_active_xid.write() = Some(xid);
        let _ = self.tick_hlc(None);
        Ok(())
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
        Err(ProtocolError::UnsupportedCapability {
            node_id: self.local_node_id.0.clone(),
            capability: "desk.app.launch".to_owned(),
        })
    }

    fn record_focus_event(&self, mut event: FocusTelemetryEvent) -> AbiResult<()> {
        let stamp = self.tick_hlc(Some(&event.hlc));
        event.hlc = stamp;
        let mut history = self.focus_history.lock().unwrap_or_else(|e| e.into_inner());
        if history.len() >= MAX_FOCUS_HISTORY {
            history.pop_front();
        }
        history.push_back(event);
        Ok(())
    }
}

impl FdcBusPort for UnixDeskHost {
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

        let delivered_meta = normalize_metadata(request.metadata.clone(), "nai.os.xfce_host");
        let resolved_source = request.target.clone().unwrap_or_else(|| AppIdentifier {
            app_id: "nai.os.interop".to_owned(),
            instance_id: None,
            node_id: Some(self.local_node_id.clone()),
        });

        let resolution = IntentResolution {
            source: resolved_source,
            intent: intent.to_owned(),
            version: Some("3.0".to_owned()),
            result_context: Some(request.context),
            metadata: Some(delivered_meta),
        };

        let _ = self.tick_hlc(None);
        let mut history = self
            .fdc_intent_history
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if history.len() >= MAX_INTENT_HISTORY {
            history.pop_front();
        }
        history.push_back(resolution.clone());
        Ok(resolution)
    }

    fn get_current_context(&self, context_type: &str) -> AbiResult<Option<ContextWithMetadata>> {
        let channel = self.active_channel();
        self.get_current_context_on_channel(&channel, context_type)
    }
}

impl StreamSeatPort for UnixDeskHost {
    fn open_stream(&self, config: StreamSeatConfig) -> AbiResult<StreamHandle> {
        self.ensure_local_target(Some(&config.node_id), "surface.xcomposite")?;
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
        let (width, height) = self.resolve_surface_dimensions(&config.surface_id);
        let stride = width.saturating_mul(pixel_format.bytes_per_pixel().unwrap_or(4) as u32);
        let shm_lease = if encoding == StreamEncoding::ShmLease {
            Some(ShmLeaseRef {
                segment_id: format!("xshm-{}", config.surface_id.as_str()),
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

        let stream_id = format!("xstream-{}", uuid::Uuid::new_v4());
        let handle = StreamHandle {
            stream_id: stream_id.clone(),
            surface_id: config.surface_id,
            node_id: config.node_id,
            encoding,
            pixel_format,
            shm_lease,
        };

        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        if streams.len() >= MAX_ACTIVE_STREAMS
            && let Some(evict_id) = streams.keys().next().cloned()
        {
            streams.remove(&evict_id);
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
        self.streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(trimmed);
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

impl ComputePoolPort for UnixDeskHost {
    fn inventory(&self, node_id: Option<&NodeId>) -> AbiResult<Vec<ComputeInventory>> {
        if let Some(nid) = node_id
            && !self.ensure_node_exists_and_online(nid)?
        {
            return Err(ProtocolError::UnsupportedCapability {
                node_id: nid.0.clone(),
                capability: "compute.inventory".to_owned(),
            });
        }
        let inv = self.build_compute_inventory_from_sources(
            Vec::new(),
            Vec::new(),
            probe_free_ram_mb(),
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
        self.active_compute_jobs.fetch_sub(1, Ordering::Relaxed);
        Ok(serde_json::json!({
            "accepted": true,
            "decision": decision,
            "hlc": stamp,
        }))
    }
}

impl UnixDeskHost {
    fn resolve_surface_dimensions(&self, surface_id: &SurfaceId) -> (u32, u32) {
        if let Some(xid) = parse_xid_surface_id(surface_id.as_str())
            && let Some(meta) = self.ewmh_windows.read().get(&xid)
            && !meta.bounds.is_empty()
        {
            return (meta.bounds.width, meta.bounds.height);
        }
        (1280, 720)
    }
}

fn parse_xid_surface_id(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("xid-0x")
        .or_else(|| trimmed.strip_prefix("xid-"))
        .or_else(|| trimmed.strip_prefix("0x"))
        .unwrap_or(trimmed);
    u32::from_str_radix(hex, 16).ok()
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
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "xfce-console".to_owned())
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
    ComputeAccelerator {
        id: "cpu0".to_owned(),
        kind: AcceleratorKind::Cpu,
        name: format!("{brand} ({cores}c)"),
        vram_total_mb: 0,
        vram_free_mb: 0,
        int8_tops: None,
        available: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ewmh_window_list_filters_docks_and_maps_surfaces() {
        let mut raw_xids = Vec::new();
        raw_xids.extend_from_slice(&0x0400_0001u32.to_le_bytes());
        raw_xids.extend_from_slice(&0x0400_0002u32.to_le_bytes());
        raw_xids.extend_from_slice(&0x0400_0003u32.to_le_bytes());
        let xids = decode_ewmh_xid_array(&raw_xids).expect("decode_ewmh_xid_array");
        assert_eq!(xids, vec![0x0400_0001, 0x0400_0002, 0x0400_0003]);

        let mut meta = BTreeMap::new();
        meta.insert(
            0x0400_0001,
            EwmhWindowMetadata {
                xid: 0x0400_0001,
                title: "xfce4-panel".to_owned(),
                wm_class: parse_wm_class_property(b"xfce4-panel\0Xfce4-panel\0"),
                pid: 1001,
                bounds: Rect2D::new(0, 0, 1920, 32),
                state_atoms: vec!["_NET_WM_STATE_SKIP_TASKBAR".to_owned()],
                window_type: Some("_NET_WM_WINDOW_TYPE_DOCK".to_owned()),
                monitor_id: Some("DP-1".to_owned()),
            },
        );
        meta.insert(
            0x0400_0002,
            EwmhWindowMetadata {
                xid: 0x0400_0002,
                title: "Terminal - xfce4-terminal".to_owned(),
                wm_class: parse_wm_class_property(b"xfce4-terminal\0Xfce4-terminal\0"),
                pid: 2048,
                bounds: Rect2D::new(100, 100, 1024, 640),
                state_atoms: vec!["_NET_WM_STATE_FOCUSED".to_owned()],
                window_type: Some("_NET_WM_WINDOW_TYPE_NORMAL".to_owned()),
                monitor_id: Some("DP-1".to_owned()),
            },
        );
        meta.insert(
            0x0400_0003,
            EwmhWindowMetadata {
                xid: 0x0400_0003,
                title: "Thunar".to_owned(),
                wm_class: parse_wm_class_property(b"thunar\0Thunar\0"),
                pid: 3096,
                bounds: Rect2D::new(200, 140, 900, 600),
                state_atoms: vec!["_NET_WM_STATE_HIDDEN".to_owned()],
                window_type: Some("_NET_WM_WINDOW_TYPE_NORMAL".to_owned()),
                monitor_id: Some("DP-1".to_owned()),
            },
        );

        let surfaces = parse_ewmh_window_list(&NodeId::local(), &xids, Some(0x0400_0002), &meta);
        assert_eq!(surfaces.len(), 2);
        assert_eq!(surfaces[0].id, SurfaceId::new("xid-0x4000002"));
        assert_eq!(surfaces[0].app_id, "Xfce4-terminal");
        assert!(surfaces[0].focused);
        assert!(!surfaces[0].minimized);
        assert_eq!(surfaces[1].id, SurfaceId::new("xid-0x4000003"));
        assert!(!surfaces[1].focused);
        assert!(surfaces[1].minimized);
    }

    #[test]
    fn ewmh_strut_for_dock_computes_partial_reservations() {
        let mon = Rect2D::new(0, 0, 3840, 2160);
        let bottom_dock = Rect2D::new(960, 2096, 1920, 64);
        let strut = ewmh_strut_for_dock(DockEdge::Bottom, bottom_dock, mon);
        assert_eq!(strut, [0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 960, 2879]);

        let left_dock = Rect2D::new(0, 48, 56, 1000);
        let left_strut = ewmh_strut_for_dock(DockEdge::Left, left_dock, mon);
        assert_eq!(left_strut, [56, 0, 0, 0, 48, 1047, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn unix_desk_host_implements_all_workstation_ports() {
        let host = UnixDeskHost::new();
        let desc = host.node_descriptor().expect("node_descriptor");
        assert_eq!(desc.os_family, OsFamily::LinuxXfce);
        assert_eq!(desc.role, NodeRole::OperatorConsole);
        assert!(desc.capabilities.contains(&"surface.xcomposite".to_owned()));
        assert!(desc.capabilities.contains(&"fdc.3.0".to_owned()));

        let stream = host
            .open_stream(StreamSeatConfig {
                surface_id: SurfaceId::new("xid-0x4000002"),
                node_id: NodeId::local(),
                target_fps: 60,
                preferred_encodings: vec![StreamEncoding::ShmLease],
                lossless_ui_text: true,
            })
            .expect("open_stream");
        assert_eq!(stream.encoding, StreamEncoding::ShmLease);
        assert_eq!(host.list_streams().len(), 1);
        host.close_stream(&stream.stream_id).expect("close_stream");
        assert!(host.list_streams().is_empty());
    }
}
