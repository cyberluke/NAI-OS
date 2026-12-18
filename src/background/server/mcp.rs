//! Minimal stateless Model Context Protocol server (JSON-RPC 2.0 over HTTP).
//!
//! Every tool dispatches into the same native `weg_core` command core used by
//! the GUI webviews, the REST adapter and the CLI. No UI simulation, no
//! coordinate clicking: resolution happens against the Win32-backed registry.

use serde_json::{Value, json};

use crate::modules::weg_core::application as core;

pub const PROTOCOL_VERSION: &str = "2024-11-05";

fn tool(name: &str, description: &str, input: &str) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": serde_json::from_str::<Value>(input).ok()
            .unwrap_or_else(|| json!({"type": "object"}))
    })
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "list_windows",
            "List all managed windows with runtime ids and logical identities.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "list_applications",
            "List grouped applications with window counts.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "get_window",
            "Resolve one window by runtime id, logical identity, alias or title.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "find_windows",
            "Fuzzy search windows by identity / title / alias.",
            r#"{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}"#,
        ),
        tool(
            "focus_window",
            "Focus a window (atomic native sequence).",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "maximize_window",
            "Maximize a window.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "restore_window",
            "Restore a window from maximized.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "minimize_window",
            "Minimize a window.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "close_window",
            "Close a window.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "focus_and_maximize_window",
            "Focus and maximize in one native sequence; returns structured result.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "move_window_to_monitor",
            "Move a window to the n-th monitor (0 based).",
            r#"{"type":"object","properties":{"identification":{"type":"string"},"monitor":{"type":"integer"}},"required":["identification","monitor"]}"#,
        ),
        tool(
            "get_window_order",
            "Manual order of a group (application key).",
            r#"{"type":"object","properties":{"app":{"type":"string"}},"required":["app"]}"#,
        ),
        tool(
            "set_window_order",
            "Persist manual order for a group.",
            r#"{"type":"object","properties":{"app":{"type":"string"},"identities":{"type":"array","items":{"type":"string"}}},"required":["app","identities"]}"#,
        ),
        tool(
            "move_window_in_group",
            "Move one identity to a position of the manual order.",
            r#"{"type":"object","properties":{"app":{"type":"string"},"identity":{"type":"string"},"to":{"type":"integer"}},"required":["app","identity","to"]}"#,
        ),
        tool(
            "get_taskbar_items",
            "Pinned taskbar item ids in manual order.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "set_taskbar_item_order",
            "Persist taskbar item order (ids).",
            r#"{"type":"object","properties":{"ids":{"type":"array","items":{"type":"string"}}},"required":["ids"]}"#,
        ),
        tool(
            "get_active_window",
            "The currently focused managed window.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "get_recent_windows",
            "Recently focused windows (MRU snapshot).",
            r#"{"type":"object","properties":{"limit":{"type":"integer"}}}"#,
        ),
        tool(
            "get_window_thumbnail",
            "Cached thumbnail for a window handle.",
            r#"{"type":"object","properties":{"hwnd":{"type":"integer"}},"required":["hwnd"]}"#,
        ),
        tool(
            "get_window_identity",
            "Resolved identity fields for one window.",
            r#"{"type":"object","properties":{"identification":{"type":"string"}},"required":["identification"]}"#,
        ),
        tool(
            "set_window_alias",
            "Assign a short persistent alias to a logical identity.",
            r#"{"type":"object","properties":{"alias":{"type":"string"},"identity":{"type":"string"}},"required":["alias","identity"]}"#,
        ),
        // ── system tray ──────────────────────────────────────────────────
        tool(
            "list_tray_icons",
            "List notification-area icons: logical identity, runtime id, tooltip, app metadata, pin/order/online flags.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "list_pinned_tray_icons",
            "List pinned tray icons in persisted order.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "get_tray_pin_state",
            "Persisted pinned tray identity order.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "pin_tray_icon",
            "Pin a tray icon by logical identity key.",
            r#"{"type":"object","properties":{"logicalId":{"type":"string"}},"required":["logicalId"]}"#,
        ),
        tool(
            "unpin_tray_icon",
            "Unpin a tray icon by logical identity key.",
            r#"{"type":"object","properties":{"logicalId":{"type":"string"}},"required":["logicalId"]}"#,
        ),
        tool(
            "set_tray_pin_order",
            "Persist the pinned tray order.",
            r#"{"type":"object","properties":{"order":{"type":"array","items":{"type":"string"}}},"required":["order"]}"#,
        ),
        tool(
            "send_tray_action",
            "Forward a native tray action (LeftClick|RightClick|MiddleClick|LeftDoubleClick|HoverEnter|HoverLeave|HoverMove).",
            r#"{"type":"object","properties":{"logicalId":{"type":"string"},"action":{"type":"string"}},"required":["logicalId","action"]}"#,
        ),
        // ── WorkstationPlane / FDC3 / ComputePool bridge ─────────────────
        tool(
            "desk_nodes",
            "List local and federated NAF/1 workstation nodes with capabilities and HLC timestamp.",
            r#"{"type":"object"}"#,
        ),
        tool(
            "desk_monitors",
            "List connected display outputs (`MonitorRef`) for the local or specified node.",
            r#"{"type":"object","properties":{"nodeId":{"type":"string"}}}"#,
        ),
        tool(
            "desk_surfaces",
            "List managed desktop window surfaces (`SurfaceDescriptor`) via WorkstationPlane.",
            r#"{"type":"object","properties":{"nodeId":{"type":"string"}}}"#,
        ),
        tool(
            "desk_focus_surface",
            "Focus a desktop surface by surfaceId (and optional nodeId) via WorkstationPlane.",
            r#"{"type":"object","properties":{"surfaceId":{"type":"string"},"nodeId":{"type":"string"}},"required":["surfaceId"]}"#,
        ),
        tool(
            "surface_stream_binary_endpoint",
            "Negotiate a binary NAF/1 NSTM StreamSeat TCP endpoint (no Base64 JSON-RPC frames).",
            r#"{"type":"object","properties":{"surfaceId":{"type":"string"},"nodeId":{"type":"string"},"targetFps":{"type":"integer"},"preferredEncodings":{"type":"array","items":{"type":"string"}},"losslessUiText":{"type":"boolean"}},"required":["surfaceId"]}"#,
        ),
        tool(
            "fdc_broadcast",
            "Broadcast a FINOS FDC3 3.0 DeskContext onto the NAI Lattice channel via FdcBusPort.",
            r#"{"type":"object","properties":{"context":{"type":"object"},"metadata":{"type":"object"},"channelId":{"type":"string"}},"required":["context"]}"#,
        ),
        tool(
            "fdc_raise_intent",
            "Raise a FINOS FDC3 3.0 intent with typed DeskContext via FdcBusPort.",
            r#"{"type":"object","properties":{"intent":{"type":"string"},"context":{"type":"object"},"target":{"type":"object"},"metadata":{"type":"object"}},"required":["intent","context"]}"#,
        ),
        tool(
            "fdc_get_context",
            "Read the current FINOS FDC3 3.0 DeskContext and metadata for a context type.",
            r#"{"type":"object","properties":{"contextType":{"type":"string"},"channelId":{"type":"string"}},"required":["contextType"]}"#,
        ),
        tool(
            "compute_inventory",
            "Inspect live NPU/GPU/CPU compute inventory and loaded models via ComputePoolPort.",
            r#"{"type":"object","properties":{"nodeId":{"type":"string"}}}"#,
        ),
        // ── GoF extension boundary (`NaiExtensionRegistry`) ──────────────
        tool(
            "extension_status",
            "Inspect installed extension packs and active GoF bundle mode (NullObject vs ProcessProxy).",
            r#"{"type":"object"}"#,
        ),
        tool(
            "vanguard_predict",
            "Request next-surface predictions from VanguardPredictorPort via NaiExtensionRegistry.",
            r#"{"type":"object","properties":{"limit":{"type":"integer"}}}"#,
        ),
        tool(
            "store_catalog",
            "Search the AI & Agentic Store catalog via StoreBrokerPort in NaiExtensionRegistry.",
            r#"{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}}}"#,
        ),
    ]
}


fn call_tool(name: &str, args: Option<&Value>) -> Result<Value, String> {
    let empty = json!({});
    let args = args.unwrap_or(&empty);
    let get = |k: &str| -> String {
        args.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let num = |k: &str| -> u32 { args.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as u32 };

    // helpers
    fn move_in_group(app: &str, identity: &str, to: usize) -> Result<Value, String> {
        let mut order = core::get_window_order(app);
        if order.is_empty() {
            order = core::window_entries()
                .into_iter()
                .filter(|e| e.application == app)
                .map(|e| {
                    e.logical_identity
                        .rsplit_once(':')
                        .map(|(_, l)| l.to_string())
                        .unwrap_or(e.logical_identity)
                })
                .collect();
        }
        let idx = order
            .iter()
            .position(|id| id.eq_ignore_ascii_case(identity))
            .ok_or("identity not found in order")?;
        let item = order.remove(idx);
        let target = to.min(order.len());
        order.insert(target, item);
        core::set_window_order(app, &order);
        serde_json::to_value(&order).map_err(|e| e.to_string())
    }

    let value: Value = match name {
        "list_windows" => serde_json::to_value(core::window_entries()).unwrap(),
        "list_applications" => {
            use std::collections::HashMap;
            let mut counts: HashMap<String, usize> = HashMap::new();
            for e in core::window_entries() {
                *counts.entry(e.application).or_default() += 1;
            }
            let apps: Vec<_> = counts
                .into_iter()
                .map(
                    |(key, window_count)| seelen_core::system_state::ApplicationEntry {
                        key,
                        window_count,
                    },
                )
                .collect();
            serde_json::to_value(apps).unwrap()
        }
        "get_window" => serde_json::to_value(core::get_window(&get("identification"))).unwrap(),
        "find_windows" => serde_json::to_value(core::find_windows(&get("query"))).unwrap(),
        "focus_window" => serde_json::to_value(
            core::focus_window(&get("identification"), "mcp").map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "maximize_window" => serde_json::to_value(
            core::maximize_window(&get("identification"), "mcp").map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "restore_window" => serde_json::to_value(
            core::restore_window(&get("identification"), "mcp").map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "minimize_window" => serde_json::to_value(
            core::minimize_window(&get("identification"), "mcp").map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "close_window" => serde_json::to_value(
            core::close_window(&get("identification"), "mcp").map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "focus_and_maximize_window" => serde_json::to_value(
            core::focus_and_maximize_window(&get("identification"), "mcp")
                .map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "move_window_to_monitor" => serde_json::to_value(
            core::move_window_to_monitor(&get("identification"), num("monitor"), "mcp")
                .map_err(|e| e.to_string())?,
        )
        .unwrap(),
        "get_window_order" => serde_json::to_value(core::get_window_order(&get("app"))).unwrap(),
        "set_window_order" => {
            let identities: Vec<String> = args
                .get("identities")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            core::set_window_order(&get("app"), &identities);
            json!({ "success": true })
        }
        "move_window_in_group" => move_in_group(&get("app"), &get("identity"), num("to") as usize)?,
        "get_taskbar_items" => serde_json::to_value(core::get_taskbar_order()).unwrap(),
        "set_taskbar_item_order" => {
            let ids: Vec<String> = args
                .get("ids")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let mut items = crate::state::application::WEG_ITEMS_MANAGER.get();
            let mut pool: Vec<seelen_core::state::WegItem> = Vec::new();
            pool.append(&mut items.left);
            pool.append(&mut items.center);
            pool.append(&mut items.right);
            let mut by_id: std::collections::HashMap<String, seelen_core::state::WegItem> = pool
                .into_iter()
                .map(|it| (it.id().to_string(), it))
                .collect();
            let (l, c, r) = (items.left.len(), items.center.len(), items.right.len());
            let mut rebuild = |count: usize| -> Vec<seelen_core::state::WegItem> {
                let mut v = Vec::with_capacity(count);
                for id in &ids {
                    if let Some(item) = by_id.remove(id.as_str()) {
                        v.push(item);
                        if v.len() == count {
                            break;
                        }
                    }
                }
                v
            };
            let left = rebuild(l);
            let center = rebuild(c);
            let right = rebuild(r);
            items.left = left;
            items.center = center;
            items.right = right;
            crate::state::application::WEG_ITEMS_MANAGER
                .write(items)
                .map_err(|e| e.to_string())?;
            json!({ "success": true })
        }
        "get_active_window" => {
            #[cfg(target_os = "windows")]
            let entry = {
                let hwnd = crate::windows_api::window::Window::get_foregrounded().address();
                let entries = core::window_entries();
                entries
                    .iter()
                    .find(|e| e.hwnd == hwnd)
                    .cloned()
                    .or_else(|| entries.iter().find(|e| e.is_focused).cloned())
            };
            #[cfg(not(target_os = "windows"))]
            let entry = core::window_entries()
                .into_iter()
                .find(|e| e.is_focused);
            serde_json::to_value(entry).unwrap()
        }
        "get_recent_windows" => {
            serde_json::to_value(core::get_recent_windows(num("limit").max(1))).unwrap()
        }
        "get_window_thumbnail" => {
            let hwnd = args.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0) as isize;
            let previews =
                crate::modules::apps::application::previews::WinPreviewManager::instance()
                    .get_previews();
            serde_json::to_value(previews.get(&hwnd)).unwrap()
        }
        "get_window_identity" => {
            let entry = core::get_window(&get("identification"));
            serde_json::to_value(entry.map(|e| {
                json!({
                    "runtimeWindowId": e.runtime_window_id,
                    "logicalIdentity": e.logical_identity,
                    "alias": e.alias,
                    "application": e.application,
                    "hwnd": e.hwnd,
                })
            }))
            .unwrap()
        }
        "set_window_alias" => {
            core::set_window_alias(&get("alias"), &get("identity"));
            json!({ "success": true })
        }
        // ── system tray (same native command core as the webviews/CLI) ───
        "list_tray_icons" => {
            serde_json::to_value(crate::tauri_handlers::Handlers::list_tray_icons()).unwrap()
        }
        "list_pinned_tray_icons" => {
            serde_json::to_value(crate::tauri_handlers::Handlers::list_pinned_tray_icons()).unwrap()
        }
        "get_tray_pin_state" => {
            serde_json::to_value(crate::tauri_handlers::Handlers::get_tray_pin_state()).unwrap()
        }
        "pin_tray_icon" => {
            crate::tauri_handlers::Handlers::pin_tray_icon(get("logicalId"))
                .map_err(|e| e.to_string())?;
            json!({ "success": true })
        }
        "unpin_tray_icon" => {
            crate::tauri_handlers::Handlers::unpin_tray_icon(get("logicalId"))
                .map_err(|e| e.to_string())?;
            json!({ "success": true })
        }
        "set_tray_pin_order" => {
            let order: Vec<String> = args
                .get("order")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            crate::tauri_handlers::Handlers::set_tray_pin_order(order)
                .map_err(|e| e.to_string())?;
            json!({ "success": true })
        }
        "send_tray_action" => {
            let parsed =
                crate::cli::tray_cli::parse_action(&get("action")).map_err(|e| e.to_string())?;
            crate::tauri_handlers::Handlers::send_tray_action(get("logicalId"), parsed)
                .map_err(|e| e.to_string())?;
            json!({ "success": true })
        }
        // ── WorkstationPlane / FDC3 / ComputePool bridge ─────────────────
        "desk_nodes" => {
            let nodes = crate::platform::platform_factory()
                .workstation_plane()
                .list_nodes()
                .map_err(|e| e.to_string())?;
            serde_json::to_value(nodes).map_err(|e| e.to_string())?
        }
        "desk_monitors" => {
            let node_id = args
                .get("nodeId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(nai_desk_abi::node::NodeId::new);
            let monitors = crate::platform::platform_factory()
                .workstation_plane()
                .list_monitors(node_id.as_ref())
                .map_err(|e| e.to_string())?;
            serde_json::to_value(monitors).map_err(|e| e.to_string())?
        }
        "desk_surfaces" => {
            let node_id = args
                .get("nodeId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(nai_desk_abi::node::NodeId::new);
            let surfaces = crate::platform::platform_factory()
                .workstation_plane()
                .list_surfaces(node_id.as_ref())
                .map_err(|e| e.to_string())?;
            serde_json::to_value(surfaces).map_err(|e| e.to_string())?
        }
        "desk_focus_surface" => {
            let surface_id = args
                .get("surfaceId")
                .or_else(|| args.get("surface_id"))
                .or_else(|| args.get("identification"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing surfaceId".to_string())?;
            let node_id = args
                .get("nodeId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(nai_desk_abi::node::NodeId::new)
                .unwrap_or_else(nai_desk_abi::node::NodeId::local);
            crate::platform::platform_factory()
                .workstation_plane()
                .focus_surface(&node_id, &nai_desk_abi::desk::SurfaceId::new(surface_id))
                .map_err(|e| e.to_string())?;
            json!({ "success": true, "nodeId": node_id, "surfaceId": surface_id })
        }
        "surface_stream_binary_endpoint" => {
            use nai_desk_abi::stream::{
                STREAM_FRAME_HEADER_SIZE, STREAM_FRAME_MAGIC, STREAM_FRAME_VERSION,
                StreamEncoding, StreamSeatConfig,
            };
            let surface_id = args
                .get("surfaceId")
                .or_else(|| args.get("surface_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing surfaceId".to_string())?;
            let node_id = args
                .get("nodeId")
                .or_else(|| args.get("node_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(nai_desk_abi::node::NodeId::new)
                .unwrap_or_else(nai_desk_abi::node::NodeId::local);
            let target_fps = args
                .get("targetFps")
                .or_else(|| args.get("target_fps"))
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .clamp(1, 240) as u8;
            let preferred_encodings = args
                .get("preferredEncodings")
                .or_else(|| args.get("preferred_encodings"))
                .and_then(|v| serde_json::from_value::<Vec<StreamEncoding>>(v.clone()).ok())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| vec![StreamEncoding::XorLz4, StreamEncoding::ShmLease]);
            let lossless_ui_text = args
                .get("losslessUiText")
                .or_else(|| args.get("lossless_ui_text"))
                .and_then(Value::as_bool)
                .unwrap_or(true);

            let config = StreamSeatConfig {
                surface_id: nai_desk_abi::desk::SurfaceId::new(surface_id),
                node_id,
                target_fps,
                preferred_encodings,
                lossless_ui_text,
            };
            let endpoint = crate::platform::platform_factory()
                .stream_channel()
                .open_binary_channel(&config)
                .map_err(|e| e.to_string())?;
            json!({
                "stream_id": endpoint.stream_id,
                "transport": endpoint.transport,
                "addr": endpoint.addr,
                "shm_segment": endpoint.shm_segment,
                "header_format": {
                    "magic": "NSTM",
                    "magic_u32": format!("0x{STREAM_FRAME_MAGIC:08X}"),
                    "version": STREAM_FRAME_VERSION,
                    "header_bytes": STREAM_FRAME_HEADER_SIZE,
                    "framing": "u32_le_length_prefixed_nstm_packet"
                }
            })
        }
        "fdc_broadcast" => {
            use nai_desk_abi::fdc::{ContextMetadata, DeskContext, FdcBusPort};
            let ctx_val = args
                .get("context")
                .cloned()
                .ok_or_else(|| "missing context".to_string())?;
            let ctx: DeskContext =
                serde_json::from_value(ctx_val).map_err(|e| format!("invalid context: {e}"))?;
            let meta: Option<ContextMetadata> = args
                .get("metadata")
                .filter(|v| !v.is_null())
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| format!("invalid metadata: {e}"))?;
            let bridge = crate::bridge::SeelenWin32Bridge::instance();
            let delivered = match args
                .get("channelId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(ch) => bridge
                    .broadcast_on_channel(ch, ctx, meta)
                    .map_err(|e| e.to_string())?,
                None => bridge.broadcast(ctx, meta).map_err(|e| e.to_string())?,
            };
            serde_json::to_value(delivered).map_err(|e| e.to_string())?
        }
        "fdc_raise_intent" => {
            use nai_desk_abi::fdc::{FdcBusPort, IntentRequest};
            let req: IntentRequest = serde_json::from_value(args.clone())
                .map_err(|e| format!("invalid intent request: {e}"))?;
            let resolution = crate::bridge::SeelenWin32Bridge::instance()
                .raise_intent(req)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(resolution).map_err(|e| e.to_string())?
        }
        "fdc_get_context" => {
            use nai_desk_abi::fdc::FdcBusPort;
            let context_type = args
                .get("contextType")
                .or_else(|| args.get("context_type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let bridge = crate::bridge::SeelenWin32Bridge::instance();
            let ctx = match args
                .get("channelId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(ch) => bridge
                    .get_current_context_on_channel(ch, context_type)
                    .map_err(|e| e.to_string())?,
                None => bridge
                    .get_current_context(context_type)
                    .map_err(|e| e.to_string())?,
            };
            serde_json::to_value(ctx).map_err(|e| e.to_string())?
        }
        "compute_inventory" => {
            use nai_desk_abi::compute::ComputePoolPort;
            let node_id = args
                .get("nodeId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(nai_desk_abi::node::NodeId::new);
            let inv = crate::bridge::SeelenWin32Bridge::instance()
                .inventory(node_id.as_ref())
                .map_err(|e| e.to_string())?;
            serde_json::to_value(inv).map_err(|e| e.to_string())?
        }
        // ── GoF extension boundary (`NaiExtensionRegistry`) ──────────────
        "extension_status" => {
            let status = crate::bridge::NaiExtensionRegistry::instance().status();
            serde_json::to_value(status).map_err(|e| e.to_string())?
        }
        "vanguard_predict" => {
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(5)
                .clamp(1, 50) as usize;
            let batch = crate::bridge::NaiExtensionRegistry::instance()
                .predict_next(limit)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(batch).map_err(|e| e.to_string())?
        }
        "store_catalog" => {
            let query = get("query");
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .clamp(1, 100) as usize;
            let entries = crate::bridge::NaiExtensionRegistry::instance()
                .search_store_catalog(&query, limit)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(entries).map_err(|e| e.to_string())?
        }
        other => return Err(format!("unknown tool: {other}")),
    };
    Ok(value)
}

/// Dispatch a raw JSON-RPC request body (stateless). Returns the json answer.
pub fn handle_jsonrpc(body: &str) -> String {
    let request: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(err) => {
            return json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": format!("parse error: {err}") }
            })
            .to_string();
        }
    };

    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = request.get("params").cloned();

    let result: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "nai-os", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let name = params
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = params
                .as_ref()
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(name, Some(&args)) {
                Ok(value) => Ok(
                    json!({ "content": [{ "type": "json", "text": value.to_string() }], "isError": false }),
                ),
                Err(msg) => {
                    Ok(json!({ "content": [{ "type": "text", "text": msg }], "isError": true }))
                }
            }
        }
        "" => Err((-32600, "empty method".into())),
        other => Err((-32601, format!("method not found: {other}"))),
    };

    let answer = match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    };
    answer.to_string()
}

