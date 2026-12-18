//! Canonical permissive Workstation ABI (`MIT OR Apache-2.0`) for NAI OS.
//!
//! This crate intentionally carries zero dependencies on `seelen-core`, `tauri`,
//! `windows`, `salvo`, or any OS-specific library so both open desktop host
//! bridges and external extension engines can interoperate cleanly across `NAF/1`.

pub mod automation;
pub mod compute;
pub mod desk;
pub mod fdc;
pub mod node;
pub mod services;
pub mod stream;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Canonical wire/contract ABI version exported by `nai-desk-abi`.
pub const ABI_VERSION: u32 = 1;

/// Canonical ABI and protocol error shared across all `nai-desk-abi` ports.
/// Uses struct variants exclusively to satisfy serde tagged-enum rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ProtocolError {
    #[error("unsupported ABI version {found}; expected {expected}")]
    UnsupportedVersion { expected: u32, found: u32 },

    #[error("node not found: {node_id}")]
    NodeNotFound { node_id: String },

    #[error("node offline: {node_id}")]
    NodeOffline { node_id: String },

    #[error("surface not found: {surface_id}")]
    SurfaceNotFound { surface_id: String },

    #[error("invalid argument `{field}`: {reason}")]
    InvalidArgument { field: String, reason: String },

    #[error("capability unsupported on node {node_id}: {capability}")]
    UnsupportedCapability { node_id: String, capability: String },

    #[error("input lease preempted by operator (remaining_ms={remaining_ms})")]
    LeasePreempted { remaining_ms: u64 },

    #[error("intent resolution failed for `{intent}`: {reason}")]
    IntentFailed { intent: String, reason: String },

    #[error("timeout after {elapsed_ms} ms: {operation}")]
    Timeout { operation: String, elapsed_ms: u64 },

    #[error("unauthorized operation: {reason}")]
    Unauthorized { reason: String },

    #[error("transport error: {message}")]
    Transport { message: String },

    #[error("internal error: {message}")]
    Internal { message: String },
}

pub type AbiError = ProtocolError;
pub type AbiResult<T> = std::result::Result<T, AbiError>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{
        AutomationPort, ExecRequest, ExecResult, MouseButton, UiAction, UiActionRequest,
        UiActionResult, UiElement, UiNodeRole, UiTreeQuery, UiTreeSnapshot,
    };
    use crate::compute::{
        AcceleratorKind, ComputeAccelerator, ComputeDispatchRequest, ComputeInventory,
        ComputePoolPort, ComputeRouteDecision, ComputeTaskKind,
    };
    use crate::desk::{
        AppLaunchReceipt, AppLaunchRequest, FocusTelemetryEvent, MonitorRef, Point2D, Rect2D,
        SurfaceDescriptor, SurfaceId, WorkstationPlane,
    };
    use crate::fdc::{
        AppIdentifier, ContextMetadata, ContextWithMetadata, DeskContext, FdcBusPort,
        IntentRequest, IntentResolution,
    };
    use crate::node::{HlcStamp, NodeDescriptor, NodeId, NodeRole, OsFamily};
    use crate::services::{
        ERR_INTERNAL, ERR_INVALID_PARAMS, ERR_METHOD_NOT_FOUND, ERR_UNSUPPORTED, JsonRpcError,
        JsonRpcRequest, JsonRpcResponse, PackageUpdateInfo, PilotKernelPort, PilotTurnRequest,
        PilotTurnResponse, PredictedSurface, PredictionBatch, StoreAppEntry, StoreBrokerPort,
        StoreInstallResult, UpdateApplyReceipt, UpdaterServicePort, VanguardPredictorPort,
    };
    use crate::stream::{
        COPY_RECT_OP_SIZE, CopyRectOp, DIRTY_RECT_FLAG_XOR_DELTA, DIRTY_RECT_HEADER_SIZE,
        DirtyRectHeader, PixelFormat, STREAM_FRAME_HEADER_SIZE, STREAM_FRAME_MAGIC,
        STREAM_FRAME_VERSION, SeatInputLease, SeatLeaseMode, ShmLeaseRef, StreamEncoding,
        StreamFrameHeader, StreamHandle, StreamSeatConfig, StreamSeatPort, apply_xor_tile,
        xor_tile_diff,
    };
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[test]
    fn abi_version_is_one() {
        assert_eq!(ABI_VERSION, 1);
    }

    #[test]
    fn protocol_error_serializes_with_struct_variant_tag() {
        let err = ProtocolError::LeasePreempted { remaining_ms: 450 };
        let json = serde_json::to_value(&err).expect("serialize ProtocolError");
        assert_eq!(json["code"], "lease_preempted");
        assert_eq!(json["remaining_ms"], 450);

        let decoded: AbiError = serde_json::from_value(json).expect("deserialize AbiError");
        assert_eq!(decoded, err);
    }

    #[test]
    fn node_id_local_helpers() {
        let local = NodeId::local();
        assert!(local.is_local());
        assert_eq!(local.as_str(), "local");

        let localhost = NodeId::new("localhost");
        assert!(localhost.is_local());

        let remote = NodeId::new("win98-retro-01");
        assert!(!remote.is_local());
    }

    #[test]
    fn hlc_stamp_handles_dead_1998_cmos_clocks_monotonically() {
        // Modern hub at 2026-12-10 epoch
        let mut hub = HlcStamp::new(1_796_918_400_000, 0, "win11-hub");
        let t1 = hub.tick(1_796_918_400_000, None);
        assert_eq!(t1.wall_ms, 1_796_918_400_000);
        assert_eq!(t1.logical, 1);

        // Retro Win98 node with dead CMOS battery reporting epoch 0 / 1998
        let mut win98 = HlcStamp::new(883_612_800_000, 7, "win98-voodoo");
        let after_dead_clock = win98.tick(0, None);
        assert!(after_dead_clock > HlcStamp::new(883_612_800_000, 7, "win98-voodoo"));
        assert_eq!(after_dead_clock.wall_ms, 883_612_800_000);
        assert_eq!(after_dead_clock.logical, 8);

        // Receiving a modern remote stamp jumps Win98 ahead of both local and remote
        let synced = win98.tick(0, Some(&t1));
        assert!(synced > t1);
        assert!(synced > after_dead_clock);
        assert_eq!(synced.wall_ms, t1.wall_ms);
        assert_eq!(synced.logical, t1.logical + 1);

        // Saturation guard when logical == u32::MAX
        let mut saturated = HlcStamp::new(5000, u32::MAX, "dos-node");
        let advanced = saturated.tick(100, None);
        assert_eq!(advanced.wall_ms, 5001);
        assert_eq!(advanced.logical, 0);
    }

    #[test]
    fn rect2d_geometry_checks() {
        let r1 = Rect2D::new(100, 200, 800, 600);
        let r2 = Rect2D::new(850, 750, 200, 200);
        let r3 = Rect2D::new(900, 800, 200, 200);
        assert_eq!(r1.area(), 480_000);
        assert!(r1.contains(Point2D { x: 100, y: 200 }));
        assert!(!r1.contains(Point2D { x: 900, y: 800 }));
        assert!(r1.intersects(&r2));
        assert!(!r1.intersects(&r3));
        assert!(Rect2D::default().is_empty());
    }

    #[test]
    fn fdc3_context_and_intent_roundtrip() {
        let mut ctx = DeskContext::new("fdc3.instrument");
        ctx.id = Some(serde_json::json!({ "ticker": "NVDA" }));
        ctx.name = Some("NVIDIA Corp".to_owned());
        ctx.payload
            .insert("exchange".to_owned(), serde_json::json!("NASDAQ"));

        let req = IntentRequest {
            intent: "ViewChart".to_owned(),
            context: ctx,
            target: Some(AppIdentifier {
                app_id: "nai-signal".to_owned(),
                instance_id: Some("inst-1".to_owned()),
                node_id: Some(NodeId::new("xfce-gpu-01")),
            }),
            metadata: Some(ContextMetadata {
                source: Some(AppIdentifier {
                    app_id: "command-deck".to_owned(),
                    instance_id: None,
                    node_id: Some(NodeId::local()),
                }),
                timestamp: Some("2026-12-10T15:00:00Z".to_owned()),
                trace_id: Some("trace-abc-123".to_owned()),
            }),
        };

        let serialized = serde_json::to_value(&req).expect("serialize IntentRequest");
        assert_eq!(serialized["context"]["type"], "fdc3.instrument");
        assert_eq!(serialized["context"]["exchange"], "NASDAQ");
        assert_eq!(serialized["target"]["appId"], "nai-signal");
        assert_eq!(serialized["metadata"]["traceId"], "trace-abc-123");

        let decoded: IntentRequest =
            serde_json::from_value(serialized).expect("deserialize IntentRequest");
        assert_eq!(decoded, req);
    }

    #[test]
    fn seat_input_lease_fails_closed_on_operator_override_and_preempt_window() {
        let mut lease =
            SeatInputLease::new(NodeId::new("winxp-cad"), SurfaceId::new("0x1234"), 1500);
        // Starts in OperatorOverride -> must fail closed.
        let err = lease
            .request_ai_action(10_000)
            .expect_err("OperatorOverride must block AI input");
        assert_eq!(err, AbiError::LeasePreempted { remaining_ms: 1500 });

        // Acquire AI autonomous lease cleanly when no operator activity happened yet.
        lease
            .acquire_ai_lease("npilot-ui-act", 10_000, 5_000)
            .expect("AI lease granted");
        assert_eq!(lease.mode, SeatLeaseMode::AiAutonomous);
        lease
            .request_ai_action(12_000)
            .expect("AI action allowed before expiry");

        // Operator moves mouse / presses key -> immediate preemption.
        lease.preempt_by_operator(12_100);
        assert_eq!(lease.mode, SeatLeaseMode::OperatorOverride);
        assert_eq!(lease.holder, None);

        // Inside 1500ms window -> acquire_ai_lease and request_ai_action both fail closed.
        let preempted = lease
            .acquire_ai_lease("npilot-ui-act", 12_500, 5_000)
            .expect_err("cannot re-acquire inside human_preempt_ms window");
        assert_eq!(preempted, AbiError::LeasePreempted { remaining_ms: 1100 });

        // After window elapses -> AI can re-acquire, and expiry is also enforced.
        lease
            .acquire_ai_lease("npilot-ui-act", 13_600, 1_000)
            .expect("AI lease allowed after cooldown");
        let expired = lease
            .request_ai_action(14_600)
            .expect_err("expired AI lease must fail closed");
        assert_eq!(expired, AbiError::LeasePreempted { remaining_ms: 0 });
    }

    #[test]
    fn automation_ui_action_uses_tagged_struct_variants() {
        let action = UiAction::Click {
            element_id: Some("btn-build".to_owned()),
            point: Some(Point2D { x: 42, y: 84 }),
            button: MouseButton::Left,
        };
        let json = serde_json::to_value(&action).expect("serialize UiAction");
        assert_eq!(json["type"], "click");
        assert_eq!(json["element_id"], "btn-build");
        assert_eq!(json["button"], "left");

        let roundtrip: UiAction = serde_json::from_value(json).expect("deserialize UiAction");
        assert_eq!(roundtrip, action);
    }

    #[test]
    fn node_and_compute_descriptors_roundtrip() {
        let node = NodeDescriptor {
            id: NodeId::new("suse62-build"),
            hostname: "suse62".to_owned(),
            os_family: OsFamily::LinuxSuse62,
            arch: "i586".to_owned(),
            role: NodeRole::RetroNode,
            capabilities: vec!["ui.tree".into(), "exec.run".into(), "surface.stream".into()],
            online: true,
            hlc_ms: 1_796_918_400_123,
        };
        let node_json = serde_json::to_string(&node).expect("serialize NodeDescriptor");
        let decoded_node: NodeDescriptor =
            serde_json::from_str(&node_json).expect("deserialize NodeDescriptor");
        assert_eq!(decoded_node, node);
        assert!(decoded_node.os_family.is_retro());
        assert!(!decoded_node.os_family.supports_full_gui());

        let inv = ComputeInventory {
            node_id: NodeId::new("win11-primary"),
            accelerators: vec![ComputeAccelerator {
                id: "npu0".to_owned(),
                kind: AcceleratorKind::OpenVinoNpu,
                name: "Intel AI Boost".to_owned(),
                vram_total_mb: 0,
                vram_free_mb: 0,
                int8_tops: Some(45),
                available: true,
            }],
            loaded_models: vec!["aion-npu-q4".to_owned()],
            system_ram_free_mb: 32_768,
            queue_depth: 0,
            hlc: HlcStamp::new(1_796_918_400_123, 1, "win11-primary"),
        };
        let inv_json = serde_json::to_string(&inv).expect("serialize ComputeInventory");
        let decoded_inv: ComputeInventory =
            serde_json::from_str(&inv_json).expect("deserialize ComputeInventory");
        assert_eq!(decoded_inv, inv);
        assert_eq!(PixelFormat::Rgb565.bytes_per_pixel(), Some(2));
        assert_eq!(PixelFormat::I420.bytes_per_pixel(), None);
    }

    struct MockFab {
        focus_log: Mutex<Vec<FocusTelemetryEvent>>,
    }

    impl WorkstationPlane for MockFab {
        fn node_descriptor(&self) -> AbiResult<NodeDescriptor> {
            Ok(NodeDescriptor {
                id: NodeId::local(),
                hostname: "console".to_owned(),
                os_family: OsFamily::Windows11,
                arch: "x86_64".to_owned(),
                role: NodeRole::OperatorConsole,
                capabilities: vec!["desk.windows".to_owned()],
                online: true,
                hlc_ms: 100,
            })
        }

        fn list_nodes(&self) -> AbiResult<Vec<NodeDescriptor>> {
            Ok(vec![self.node_descriptor()?])
        }

        fn list_monitors(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<MonitorRef>> {
            Ok(vec![MonitorRef {
                id: "mon-0".to_owned(),
                name: "Primary 4K OLED".to_owned(),
                bounds: Rect2D::new(0, 0, 3840, 2160),
                scale_factor: 1.5,
                is_primary: true,
            }])
        }

        fn list_surfaces(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<SurfaceDescriptor>> {
            Ok(vec![SurfaceDescriptor {
                id: SurfaceId::new("hwnd-1"),
                node_id: NodeId::local(),
                title: "Command Deck".to_owned(),
                app_id: "nai.command-deck".to_owned(),
                pid: 4242,
                bounds: Rect2D::new(0, 0, 1280, 720),
                focused: true,
                minimized: false,
                monitor_id: Some("mon-0".to_owned()),
            }])
        }

        fn focus_surface(&self, _node_id: &NodeId, _surface_id: &SurfaceId) -> AbiResult<()> {
            Ok(())
        }

        fn launch_app(&self, request: AppLaunchRequest) -> AbiResult<AppLaunchReceipt> {
            Ok(AppLaunchReceipt {
                node_id: request.node_id.unwrap_or_else(NodeId::local),
                app_id: request.app_id,
                pid: Some(7777),
                surface_id: Some(SurfaceId::new("hwnd-2")),
            })
        }

        fn record_focus_event(&self, event: FocusTelemetryEvent) -> AbiResult<()> {
            self.focus_log
                .lock()
                .map_err(|_| ProtocolError::Internal {
                    message: "poisoned".to_owned(),
                })?
                .push(event);
            Ok(())
        }
    }

    impl FdcBusPort for MockFab {
        fn broadcast(
            &self,
            _context: DeskContext,
            metadata: Option<ContextMetadata>,
        ) -> AbiResult<ContextMetadata> {
            Ok(metadata.unwrap_or_default())
        }

        fn raise_intent(&self, request: IntentRequest) -> AbiResult<IntentResolution> {
            Ok(IntentResolution {
                source: request.target.unwrap_or(AppIdentifier {
                    app_id: "mock".to_owned(),
                    instance_id: None,
                    node_id: None,
                }),
                intent: request.intent,
                version: Some("3.0".to_owned()),
                result_context: Some(request.context),
                metadata: request.metadata,
            })
        }

        fn get_current_context(
            &self,
            _context_type: &str,
        ) -> AbiResult<Option<ContextWithMetadata>> {
            Ok(None)
        }
    }

    impl StreamSeatPort for MockFab {
        fn open_stream(&self, config: StreamSeatConfig) -> AbiResult<StreamHandle> {
            Ok(StreamHandle {
                stream_id: "stream-1".to_owned(),
                surface_id: config.surface_id,
                node_id: config.node_id,
                encoding: *config
                    .preferred_encodings
                    .first()
                    .unwrap_or(&StreamEncoding::ShmLease),
                pixel_format: PixelFormat::Bgra32,
                shm_lease: Some(ShmLeaseRef {
                    segment_id: "shm-0".to_owned(),
                    offset: 0,
                    length: 1280 * 720 * 4,
                    fence: 1,
                    width: 1280,
                    height: 720,
                    stride: 1280 * 4,
                    pixel_format: PixelFormat::Bgra32,
                }),
            })
        }

        fn close_stream(&self, _stream_id: &str) -> AbiResult<()> {
            Ok(())
        }

        fn acquire_input_lease(
            &self,
            node_id: &NodeId,
            surface_id: &SurfaceId,
            holder: &str,
            ttl_ms: u64,
        ) -> AbiResult<SeatInputLease> {
            let mut lease = SeatInputLease::new(node_id.clone(), surface_id.clone(), 1000);
            lease.acquire_ai_lease(holder, 10_000, ttl_ms)?;
            Ok(lease)
        }

        fn preempt_by_operator(
            &self,
            node_id: &NodeId,
            surface_id: &SurfaceId,
        ) -> AbiResult<SeatInputLease> {
            let mut lease = SeatInputLease::new(node_id.clone(), surface_id.clone(), 1000);
            lease.preempt_by_operator(10_500);
            Ok(lease)
        }
    }

    impl AutomationPort for MockFab {
        fn ui_tree(&self, query: UiTreeQuery) -> AbiResult<UiTreeSnapshot> {
            Ok(UiTreeSnapshot {
                node_id: query.node_id,
                surface_id: query.surface_id,
                root: UiElement {
                    element_id: "root".to_owned(),
                    role: UiNodeRole::Window,
                    name: "Watcom IDE".to_owned(),
                    value: None,
                    bounds: Some(Rect2D::new(0, 0, 800, 600)),
                    enabled: true,
                    focused: true,
                    children: vec![],
                },
                hlc: HlcStamp::new(100, 1, "local"),
            })
        }

        fn ui_act(&self, _request: UiActionRequest) -> AbiResult<UiActionResult> {
            Ok(UiActionResult {
                applied: true,
                hlc: HlcStamp::new(101, 0, "local"),
                detail: None,
            })
        }

        fn exec_run(&self, request: ExecRequest) -> AbiResult<ExecResult> {
            Ok(ExecResult {
                node_id: request.node_id,
                exit_code: 0,
                stdout: "ok".to_owned(),
                stderr: String::new(),
                timed_out: false,
                duration_ms: 12,
                hlc: HlcStamp::new(102, 0, "local"),
            })
        }
    }

    impl ComputePoolPort for MockFab {
        fn inventory(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<ComputeInventory>> {
            Ok(vec![])
        }

        fn route(&self, request: &ComputeDispatchRequest) -> AbiResult<ComputeRouteDecision> {
            Ok(ComputeRouteDecision {
                request_id: request.request_id.clone(),
                target_node: NodeId::local(),
                accelerator_id: "gpu0".to_owned(),
                accelerator_kind: AcceleratorKind::Cuda,
                model_id: request
                    .model_id
                    .clone()
                    .unwrap_or_else(|| "aion".to_owned()),
                estimated_queue_ms: 5,
                reason: "local-cuda".to_owned(),
            })
        }

        fn dispatch(&self, _request: ComputeDispatchRequest) -> AbiResult<serde_json::Value> {
            Ok(serde_json::json!({ "ok": true }))
        }
    }

    impl VanguardPredictorPort for MockFab {
        fn ingest_focus_event(&self, event: &FocusTelemetryEvent) -> AbiResult<()> {
            self.record_focus_event(event.clone())
        }

        fn predict_next(&self, _limit: usize) -> AbiResult<PredictionBatch> {
            Ok(PredictionBatch {
                predictions: vec![PredictedSurface {
                    surface_id: SurfaceId::new("hwnd-1"),
                    node_id: NodeId::local(),
                    app_id: "nai.command-deck".to_owned(),
                    score: 0.95,
                    rank: 0,
                    reason: "mru".to_owned(),
                }],
                hlc: HlcStamp::new(103, 0, "local"),
                model_version: "predictor-v2".to_owned(),
            })
        }
    }

    impl StoreBrokerPort for MockFab {
        fn search_catalog(&self, _query: &str, _limit: usize) -> AbiResult<Vec<StoreAppEntry>> {
            Ok(vec![StoreAppEntry {
                id: "freecad-agentic".to_owned(),
                name: "FreeCAD".to_owned(),
                version: "1.0.0".to_owned(),
                category: "cad".to_owned(),
                agentic: true,
                installed: true,
            }])
        }

        fn install_app(
            &self,
            app_id: &str,
            _target_node: Option<&NodeId>,
        ) -> AbiResult<StoreInstallResult> {
            Ok(StoreInstallResult {
                app_id: app_id.to_owned(),
                version: "1.0.0".to_owned(),
                installed: true,
                message: None,
            })
        }
    }

    impl UpdaterServicePort for MockFab {
        fn check_updates(&self, _node_id: Option<&NodeId>) -> AbiResult<Vec<PackageUpdateInfo>> {
            Ok(vec![PackageUpdateInfo {
                package_id: "dock".to_owned(),
                current_version: "2.8.258".to_owned(),
                available_version: "2.8.259".to_owned(),
                delta_bytes: Some(16_384),
                sha256: "deadbeef".to_owned(),
            }])
        }

        fn apply_update(
            &self,
            package_id: &str,
            target_version: Option<&str>,
        ) -> AbiResult<UpdateApplyReceipt> {
            Ok(UpdateApplyReceipt {
                package_id: package_id.to_owned(),
                installed_version: target_version.unwrap_or("2.8.259").to_owned(),
                hot_reloaded: true,
            })
        }
    }

    impl PilotKernelPort for MockFab {
        fn run_turn(&self, request: PilotTurnRequest) -> AbiResult<PilotTurnResponse> {
            Ok(PilotTurnResponse {
                thread_id: request.thread_id,
                run_id: "run-1".to_owned(),
                reply: "acknowledged".to_owned(),
                invoked_tools: vec!["ui.tree".to_owned()],
            })
        }

        fn cancel_run(&self, _run_id: &str) -> AbiResult<bool> {
            Ok(true)
        }
    }

    #[test]
    fn all_port_traits_are_object_safe_and_operable() {
        let mock = MockFab {
            focus_log: Mutex::new(Vec::new()),
        };

        let desk: &dyn WorkstationPlane = &mock;
        let fdc: &dyn FdcBusPort = &mock;
        let stream: &dyn StreamSeatPort = &mock;
        let auto: &dyn AutomationPort = &mock;
        let compute: &dyn ComputePoolPort = &mock;
        let vanguard: &dyn VanguardPredictorPort = &mock;
        let store: &dyn StoreBrokerPort = &mock;
        let updater: &dyn UpdaterServicePort = &mock;
        let pilot: &dyn PilotKernelPort = &mock;

        assert_eq!(desk.list_monitors(None).unwrap().len(), 1);
        let receipt = desk
            .launch_app(AppLaunchRequest {
                node_id: None,
                app_id: "code".to_owned(),
                args: vec![],
                working_dir: None,
            })
            .unwrap();
        assert_eq!(receipt.pid, Some(7777));

        let res = fdc
            .raise_intent(IntentRequest {
                intent: "ViewChart".to_owned(),
                context: DeskContext::new("fdc3.instrument"),
                target: None,
                metadata: None,
            })
            .unwrap();
        assert_eq!(res.intent, "ViewChart");

        let handle = stream
            .open_stream(StreamSeatConfig {
                surface_id: SurfaceId::new("hwnd-1"),
                node_id: NodeId::local(),
                target_fps: 60,
                preferred_encodings: vec![StreamEncoding::ShmLease],
                lossless_ui_text: true,
            })
            .unwrap();
        assert_eq!(handle.encoding, StreamEncoding::ShmLease);

        let exec = auto
            .exec_run(ExecRequest {
                node_id: NodeId::local(),
                program: "wmake".to_owned(),
                args: vec![],
                working_dir: None,
                env: BTreeMap::new(),
                timeout_ms: Some(1000),
                capture_output: true,
            })
            .unwrap();
        assert_eq!(exec.exit_code, 0);

        let route = compute
            .route(&ComputeDispatchRequest {
                request_id: "req-1".to_owned(),
                origin_node: NodeId::local(),
                task_kind: ComputeTaskKind::FocusPredict,
                model_id: None,
                preferred_node: None,
                preferred_accelerator: None,
                min_vram_mb: None,
                payload: serde_json::json!({}),
                deadline_ms: None,
            })
            .unwrap();
        assert_eq!(route.accelerator_kind, AcceleratorKind::Cuda);

        vanguard
            .ingest_focus_event(&FocusTelemetryEvent {
                node_id: NodeId::local(),
                surface_id: SurfaceId::new("hwnd-1"),
                app_id: "nai.command-deck".to_owned(),
                title: "Command Deck".to_owned(),
                workspace_id: None,
                monitor_id: None,
                hlc: HlcStamp::new(200, 0, "local"),
            })
            .unwrap();
        assert_eq!(vanguard.predict_next(5).unwrap().predictions.len(), 1);
        assert_eq!(store.search_catalog("cad", 10).unwrap().len(), 1);
        assert_eq!(updater.check_updates(None).unwrap().len(), 1);
        let turn = pilot
            .run_turn(PilotTurnRequest {
                thread_id: "thr-1".to_owned(),
                prompt: "status".to_owned(),
                active_node: None,
                active_surface: None,
                context: None,
            })
            .unwrap();
        assert_eq!(turn.run_id, "run-1");
    }

    #[test]
    fn os_family_unix_and_custom_variants_roundtrip() {
        let variants = vec![
            (OsFamily::HpUx, "hp_ux", true),
            (OsFamily::IbmAix, "ibm_aix", true),
            (OsFamily::SunSolaris, "sun_solaris", true),
            (
                OsFamily::Custom {
                    name: "sgi-irix-6.5".to_owned(),
                },
                "custom",
                false,
            ),
        ];

        for (family, expected_tag, expected_commercial_unix) in variants {
            assert_eq!(family.is_commercial_unix(), expected_commercial_unix);
            assert!(!family.is_windows());

            let node = NodeDescriptor {
                id: NodeId::new(format!("node-{expected_tag}")),
                hostname: format!("host-{expected_tag}"),
                os_family: family.clone(),
                arch: "risc".to_owned(),
                role: NodeRole::SeatHost,
                capabilities: vec!["desk.windows".to_owned(), "surface.stream".to_owned()],
                online: true,
                hlc_ms: 1_796_918_400_999,
            };

            let encoded = serde_json::to_value(&node).expect("serialize NodeDescriptor");
            if let OsFamily::Custom { ref name } = family {
                assert_eq!(encoded["os_family"]["custom"]["name"], name.as_str());
            } else {
                assert_eq!(encoded["os_family"], expected_tag);
            }

            let decoded: NodeDescriptor =
                serde_json::from_value(encoded).expect("deserialize NodeDescriptor");
            assert_eq!(decoded, node);
            assert_eq!(decoded.os_family, family);
        }
    }

    #[test]
    fn jsonrpc_request_and_response_roundtrip() {
        let req = JsonRpcRequest::new(
            42,
            "desk.list_surfaces",
            serde_json::json!({ "node_id": "solaris-sparc-01" }),
        );
        assert_eq!(req.jsonrpc, "2.0");
        let req_json = serde_json::to_string(&req).expect("serialize JsonRpcRequest");
        let req_decoded: JsonRpcRequest =
            serde_json::from_str(&req_json).expect("deserialize JsonRpcRequest");
        assert_eq!(req_decoded, req);

        let ok_resp = JsonRpcResponse::ok(42, serde_json::json!({ "surfaces": [] }));
        let ok_val = serde_json::to_value(&ok_resp).expect("serialize ok JsonRpcResponse");
        assert_eq!(ok_val["jsonrpc"], "2.0");
        assert_eq!(ok_val["id"], 42);
        assert_eq!(ok_val["result"]["surfaces"], serde_json::json!([]));
        assert!(ok_val.get("error").is_none());
        let ok_decoded: JsonRpcResponse =
            serde_json::from_value(ok_val).expect("deserialize ok JsonRpcResponse");
        assert_eq!(ok_decoded, ok_resp);

        let err_resp = JsonRpcResponse::err("req-9", ERR_METHOD_NOT_FOUND, "unknown method");
        let err_val = serde_json::to_value(&err_resp).expect("serialize err JsonRpcResponse");
        assert_eq!(err_val["error"]["code"], ERR_METHOD_NOT_FOUND);
        assert_eq!(err_val["error"]["message"], "unknown method");
        assert!(err_val.get("result").is_none());
        let err_decoded: JsonRpcResponse =
            serde_json::from_value(err_val).expect("deserialize err JsonRpcResponse");
        assert_eq!(err_decoded, err_resp);

        let custom_err = JsonRpcError {
            code: ERR_INVALID_PARAMS,
            message: "bad node".to_owned(),
            data: Some(serde_json::json!({ "field": "node_id" })),
        };
        assert_eq!(ERR_INTERNAL, -32603);
        assert_eq!(ERR_UNSUPPORTED, -32001);
        assert_eq!(custom_err.code, ERR_INVALID_PARAMS);
    }

    #[test]
    fn binary_stream_headers_and_xor_tile_codec_roundtrip() {
        let frame = StreamFrameHeader::new(
            PixelFormat::Rgb565,
            StreamEncoding::XorLz4,
            0x0123_4567_89AB_CDEF,
            42,
            1024,
            768,
            2048,
            3,
        );
        let frame_bytes = frame.to_le_bytes();
        assert_eq!(frame_bytes.len(), STREAM_FRAME_HEADER_SIZE);
        assert_eq!(frame.magic, STREAM_FRAME_MAGIC);
        assert_eq!(frame.version, STREAM_FRAME_VERSION);
        let decoded_frame =
            StreamFrameHeader::from_le_bytes(&frame_bytes).expect("decode StreamFrameHeader");
        assert_eq!(decoded_frame, frame);
        assert_eq!(decoded_frame.pixel_format_enum().unwrap(), PixelFormat::Rgb565);
        assert_eq!(decoded_frame.encoding_enum().unwrap(), StreamEncoding::XorLz4);

        let mut bad_magic = frame_bytes;
        bad_magic[0] ^= 0xFF;
        assert!(matches!(
            StreamFrameHeader::from_le_bytes(&bad_magic),
            Err(ProtocolError::InvalidArgument { .. })
        ));

        let rect = DirtyRectHeader {
            x: 64,
            y: 128,
            width: 256,
            height: 128,
            encoding: StreamEncoding::XorLz4.as_u8(),
            flags: DIRTY_RECT_FLAG_XOR_DELTA,
            reserved: 0,
            payload_len: 65_536,
        };
        let rect_bytes = rect.to_le_bytes();
        assert_eq!(rect_bytes.len(), DIRTY_RECT_HEADER_SIZE);
        assert_eq!(
            DirtyRectHeader::from_le_bytes(&rect_bytes).expect("decode DirtyRectHeader"),
            rect
        );

        let copy = CopyRectOp {
            src_x: 0,
            src_y: 32,
            dst_x: 0,
            dst_y: 0,
            width: 800,
            height: 568,
        };
        let copy_bytes = copy.to_le_bytes();
        assert_eq!(copy_bytes.len(), COPY_RECT_OP_SIZE);
        assert_eq!(
            CopyRectOp::from_le_bytes(&copy_bytes).expect("decode CopyRectOp"),
            copy
        );

        let prev = vec![0x10u8, 0x20, 0x30, 0x40];
        let mut delta = Vec::new();
        assert!(!xor_tile_diff(&prev, &prev, &mut delta));
        assert!(delta.is_empty());

        let curr = vec![0x10u8, 0x25, 0x30, 0x4F];
        assert!(xor_tile_diff(&prev, &curr, &mut delta));
        assert_eq!(delta, vec![0x00, 0x05, 0x00, 0x0F]);

        let mut reconstructed = Vec::new();
        apply_xor_tile(&prev, &delta, &mut reconstructed).expect("apply_xor_tile");
        assert_eq!(reconstructed, curr);

        assert!(matches!(
            apply_xor_tile(&prev, &[0x00, 0x01], &mut reconstructed),
            Err(ProtocolError::InvalidArgument { .. })
        ));
    }
}
