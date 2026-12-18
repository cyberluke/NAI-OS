//! Tauri command handlers & WinEvent hook registration for `SeelenWin32Bridge`.
//!
//! All Tauri commands are declared in `libs/core/src/handlers/commands.rs`
//! (`slu_commands_declaration!`) and implemented here as plain methods on
//! `crate::tauri_handlers::Handlers`. Never annotate with `#[tauri::command]`.

use std::sync::Once;
use std::sync::atomic::Ordering;

use nai_desk_abi::compute::{ComputeDispatchRequest, ComputePoolPort};
use nai_desk_abi::desk::{
    AppLaunchRequest, FocusTelemetryEvent, SurfaceId, WorkstationPlane,
};
use nai_desk_abi::fdc::{ContextMetadata, DeskContext, FdcBusPort, IntentRequest};
use nai_desk_abi::node::{HlcStamp, NodeDescriptor, NodeId};
use nai_desk_abi::services::PilotTurnRequest;
use nai_desk_abi::stream::{StreamSeatConfig, StreamSeatPort};
use nai_desk_abi::{AbiResult, ProtocolError};
use serde_json::Value;

use crate::error::{AppError, Result};
use crate::hook::HookManager;
use crate::windows_api::event_window::IS_INTERACTIVE_SESSION;
use crate::windows_api::window::event::WinEvent;

use super::{ExtensionPortKind, NaiExtensionRegistry, SeelenWin32Bridge};

fn map_abi_err(err: nai_desk_abi::AbiError) -> AppError {
    AppError::from(err.to_string())
}

fn parse_node_id(node_id: Option<String>) -> Option<NodeId> {
    node_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(NodeId::new)
}

fn run_session_future_blocking<F, T>(fut: F) -> std::result::Result<T, ProtocolError>
where
    F: std::future::Future<Output = crate::error::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let joined = std::thread::spawn(move || {
        if let Some(handle) = crate::try_tokio_handle() {
            handle.block_on(fut)
        } else {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| {
                    crate::error::AppError::from(format!("Tokio runtime init failed: {e}"))
                })?
                .block_on(fut)
        }
    })
    .join()
    .map_err(|_| ProtocolError::Internal {
        message: "session async task panicked".to_owned(),
    })?;
    joined.map_err(|err| ProtocolError::Internal {
        message: err.to_string(),
    })
}

/// Wire the process-wide `NaiExtensionRegistry` event sink once so real-time
/// notifications pushed by persistent extension workers broadcast to webviews.
fn ensure_extension_event_sink() {
    static SINK_ONCE: Once = Once::new();
    SINK_ONCE.call_once(|| {
        NaiExtensionRegistry::instance().set_event_sink(Some(std::sync::Arc::new(
            |event_name, payload| {
                if event_name == "nai::trigger-widget" {
                    if let Some(widget_id) = payload
                        .get("widgetId")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        let mut trigger = seelen_core::state::WidgetTriggerPayload::new(
                            seelen_core::resource::WidgetId::from(widget_id),
                        );
                        if let Some(args) = payload.get("customArgs").and_then(|v| v.as_object()) {
                            for (k, v) in args {
                                trigger.add_custom_arg(k, v.clone());
                            }
                        }
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = crate::tauri_handlers::Handlers::trigger_widget(trigger) {
                                log::warn!("nai::trigger-widget failed: {err}");
                            }
                        });
                    }
                    return;
                }
                crate::app::emit_raw_webview_event(event_name, payload);
            },
        )));
    });
}

/// Register the `HookManager` focus/preemption subscription once.
/// Callback only performs cheap reads and bounded `try_send` telemetry
/// (no `thread::spawn`, no blocking I/O).
pub fn register_bridge_hooks() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        let _ = SeelenWin32Bridge::instance();
        ensure_extension_event_sink();
        HookManager::subscribe(|(event, window)| {
            if event != WinEvent::SystemForeground {
                return;
            }
            if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                return;
            }
            let bridge = SeelenWin32Bridge::instance();
            bridge.preempt_operator_on_focus();

            let hwnd = window.address();
            let app_id = window
                .process()
                .program_exe_name()
                .unwrap_or_else(|_| "unknown".to_owned());
            let title = window.title();
            let monitor_id = Some(window.monitor_id().0);
            let workspace_id = window.workspace_id().map(|w| w.0);
            let stamp = HlcStamp::new(0, 0, "local");

            let _ = bridge.record_focus_event(FocusTelemetryEvent {
                node_id: NodeId::local(),
                surface_id: SurfaceId::new(format!("{hwnd:x}")),
                app_id,
                title,
                workspace_id,
                monitor_id,
                hlc: stamp,
            });
        });
    });
}

impl crate::tauri_handlers::Handlers {
    pub fn desk_node_descriptor() -> Result<Value> {
        let desc = SeelenWin32Bridge::instance()
            .node_descriptor()
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(desc)?)
    }

    pub fn desk_nodes() -> Result<Value> {
        let nodes = SeelenWin32Bridge::instance()
            .list_nodes()
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(nodes)?)
    }

    pub fn desk_register_peer_node(node: Value) -> Result<Value> {
        let descriptor: NodeDescriptor = serde_json::from_value(node)?;
        SeelenWin32Bridge::instance()
            .register_peer_node(descriptor.clone())
            .map_err(map_abi_err)?;
        Ok(serde_json::json!({ "registered": true, "id": descriptor.id }))
    }

    pub fn desk_monitors(node_id: Option<String>) -> Result<Value> {
        let nid = parse_node_id(node_id);
        let monitors = SeelenWin32Bridge::instance()
            .list_monitors(nid.as_ref())
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(monitors)?)
    }

    pub fn desk_surfaces(node_id: Option<String>) -> Result<Value> {
        let nid = parse_node_id(node_id);
        let surfaces = SeelenWin32Bridge::instance()
            .list_surfaces(nid.as_ref())
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(surfaces)?)
    }

    pub fn desk_focus_surface(node_id: Option<String>, surface_id: String) -> Result<bool> {
        let nid = parse_node_id(node_id).unwrap_or_else(NodeId::local);
        SeelenWin32Bridge::instance()
            .focus_surface(&nid, &SurfaceId::new(surface_id))
            .map_err(map_abi_err)?;
        Ok(true)
    }

    pub fn desk_launch_app(request: Value) -> Result<Value> {
        let req: AppLaunchRequest = serde_json::from_value(request)?;
        let receipt = SeelenWin32Bridge::instance()
            .launch_app(req)
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(receipt)?)
    }

    pub fn desk_record_focus_event(event: Value) -> Result<Value> {
        let ev: FocusTelemetryEvent = serde_json::from_value(event)?;
        SeelenWin32Bridge::instance()
            .record_focus_event(ev)
            .map_err(map_abi_err)?;
        Ok(serde_json::json!({
            "recorded": true,
            "hlc": SeelenWin32Bridge::instance().current_hlc(),
        }))
    }

    pub fn fdc_broadcast(
        context: Value,
        metadata: Option<Value>,
        channel_id: Option<String>,
    ) -> Result<Value> {
        let ctx: DeskContext = serde_json::from_value(context)?;
        let meta: Option<ContextMetadata> = metadata.map(serde_json::from_value).transpose()?;
        let bridge = SeelenWin32Bridge::instance();
        let delivered = match channel_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(ch) => bridge
                .broadcast_on_channel(ch, ctx, meta)
                .map_err(map_abi_err)?,
            None => bridge.broadcast(ctx, meta).map_err(map_abi_err)?,
        };
        Ok(serde_json::to_value(delivered)?)
    }

    pub fn fdc_raise_intent(request: Value) -> Result<Value> {
        let req: IntentRequest = serde_json::from_value(request)?;
        let resolution = SeelenWin32Bridge::instance()
            .raise_intent(req)
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(resolution)?)
    }

    pub fn fdc_get_context(
        context_type: String,
        channel_id: Option<String>,
    ) -> Result<Option<Value>> {
        let bridge = SeelenWin32Bridge::instance();
        let ctx = match channel_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(ch) => bridge
                .get_current_context_on_channel(ch, &context_type)
                .map_err(map_abi_err)?,
            None => bridge
                .get_current_context(&context_type)
                .map_err(map_abi_err)?,
        };
        Ok(ctx.map(serde_json::to_value).transpose()?)
    }

    pub fn fdc_join_channel(channel_id: String) -> Result<Value> {
        let active = SeelenWin32Bridge::instance()
            .join_channel(&channel_id)
            .map_err(map_abi_err)?;
        Ok(serde_json::json!({ "channelId": active }))
    }

    pub fn fdc_clear_context(
        context_type: Option<String>,
        channel_id: Option<String>,
    ) -> Result<Value> {
        let bridge = SeelenWin32Bridge::instance();
        let channel = channel_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| bridge.active_channel());
        bridge
            .clear_context_on_channel(&channel, context_type.as_deref())
            .map_err(map_abi_err)?;
        Ok(serde_json::json!({ "cleared": true, "channelId": channel }))
    }

    pub fn surface_stream_open(config: Value) -> Result<Value> {
        let cfg: StreamSeatConfig = serde_json::from_value(config)?;
        let handle = SeelenWin32Bridge::instance()
            .open_stream(cfg)
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(handle)?)
    }

    pub fn surface_stream_close(stream_id: String) -> Result<bool> {
        SeelenWin32Bridge::instance()
            .close_stream(&stream_id)
            .map_err(map_abi_err)?;
        Ok(true)
    }

    pub fn surface_input_lease(
        node_id: Option<String>,
        surface_id: String,
        holder: String,
        ttl_ms: Option<u64>,
    ) -> Result<Value> {
        let nid = parse_node_id(node_id).unwrap_or_else(NodeId::local);
        let lease = SeelenWin32Bridge::instance()
            .acquire_input_lease(&nid, &SurfaceId::new(surface_id), &holder, ttl_ms.unwrap_or(5_000))
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(lease)?)
    }

    pub fn surface_input_preempt(node_id: Option<String>, surface_id: String) -> Result<Value> {
        let nid = parse_node_id(node_id).unwrap_or_else(NodeId::local);
        let lease = SeelenWin32Bridge::instance()
            .preempt_by_operator(&nid, &SurfaceId::new(surface_id))
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(lease)?)
    }

    pub fn compute_inventory(node_id: Option<String>) -> Result<Value> {
        let nid = parse_node_id(node_id);
        let inv = SeelenWin32Bridge::instance()
            .inventory(nid.as_ref())
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(inv)?)
    }

    pub fn compute_route(request: Value) -> Result<Value> {
        let req: ComputeDispatchRequest = serde_json::from_value(request)?;
        let decision = SeelenWin32Bridge::instance()
            .route(&req)
            .map_err(map_abi_err)?;
        Ok(serde_json::to_value(decision)?)
    }

    pub fn compute_dispatch(request: Value) -> Result<Value> {
        let req: ComputeDispatchRequest = serde_json::from_value(request)?;
        SeelenWin32Bridge::instance()
            .dispatch(req)
            .map_err(map_abi_err)
    }

    pub fn extension_status() -> Value {
        ensure_extension_event_sink();
        let status = NaiExtensionRegistry::instance().status();
        serde_json::to_value(status).unwrap_or_else(|_| {
            serde_json::json!({
                "bundleMode": "null",
                "extensionPackInstalled": false
            })
        })
    }

    pub fn extension_invoke(
        webview: tauri::WebviewWindow,
        method: String,
        payload: Option<Value>,
    ) -> Result<Value> {
        ensure_extension_event_sink();
        let caller_widget = crate::widgets::webview::WidgetWebviewLabel::try_from_raw(webview.label())
            .ok()
            .map(|l| l.widget_id);

        #[cfg(windows)]
        let caller_hwnd_raw: Option<isize> = webview.hwnd().ok().map(|h| h.0 as isize);
        #[cfg(windows)]
        let caller_hwnd_u64: Option<u64> = webview.hwnd().ok().map(|h| h.0 as usize as u64);
        #[cfg(not(windows))]
        let caller_hwnd_u64: Option<u64> = None;

        let caller_widget_str = caller_widget.as_ref().map(|w| w.to_string());
        let effective_payload = inject_npilot_caller_context(
            &method,
            payload,
            caller_hwnd_u64,
            caller_widget_str.as_deref(),
        );

        let is_weg_caller = caller_widget
            .as_ref()
            .is_some_and(|w| *w == seelen_core::resource::WidgetId::known_weg());
        let is_flyout_caller = caller_widget
            .as_ref()
            .is_some_and(|w| *w == seelen_core::resource::WidgetId::known_npilot_flyout());
        let lease_purpose = effective_payload
            .as_ref()
            .and_then(|v| v.get("purpose"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let is_dock_compose = lease_purpose.as_deref() == Some("dock-compose");
        let is_flyout_purpose = matches!(
            lease_purpose.as_deref(),
            Some("flyout-compose" | "flyout-picker" | "flyout-background")
        );

        let mut result = dispatch_extension_invoke(
            NaiExtensionRegistry::instance(),
            &method,
            effective_payload,
        )
        .map_err(map_abi_err)?;

        #[cfg(windows)]
        if let Some(hwnd_raw) = caller_hwnd_raw {
            let native_hwnd =
                windows::Win32::Foundation::HWND(hwnd_raw as *mut std::ffi::c_void);
            let trimmed_method = method.trim();
            if trimmed_method == "nai_npilot_acquire_focus_lease"
                && ((is_weg_caller && is_dock_compose)
                    || (is_flyout_caller && is_flyout_purpose))
            {
                let _ = crate::windows_api::WindowsApi::set_window_focusable(native_hwnd, true);
                crate::windows_api::WindowsApi::switch_to_window(native_hwnd);
                if crate::windows_api::WindowsApi::get_foreground_window() != native_hwnd {
                    let _ = crate::cli::ServicePipe::request_sync(
                        slu_ipc::messages::SvcAction::SetForeground(hwnd_raw),
                    );
                    crate::windows_api::WindowsApi::switch_to_window(native_hwnd);
                }
                let wv_clone = webview.clone();
                if let Some(app) = crate::APP_HANDLE.get() {
                    let _ = app.run_on_main_thread(move || {
                        let h = windows::Win32::Foundation::HWND(
                            hwnd_raw as *mut std::ffi::c_void,
                        );
                        crate::windows_api::WindowsApi::switch_to_window(h);
                        unsafe {
                            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow(h);
                            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(h));
                        }
                        let _ = wv_clone.set_focus();
                    });
                }
                let _ = webview.set_focus();
                if let Some(obj) = result.as_object_mut() {
                    let fg_confirmed =
                        crate::windows_api::WindowsApi::get_foreground_window() == native_hwnd;
                    if fg_confirmed {
                        obj.insert("foregroundConfirmed".into(), Value::Bool(true));
                    }
                    obj.insert("webviewFocusRequested".into(), Value::Bool(true));
                }
            } else if trimmed_method == "nai_npilot_release_focus_lease"
                && (is_weg_caller || is_dock_compose || is_flyout_caller || is_flyout_purpose)
            {
                let _ = crate::windows_api::WindowsApi::set_window_focusable(native_hwnd, false);
            }
        }

        Ok(result)
    }
}

fn inject_npilot_caller_context(
    method: &str,
    payload: Option<Value>,
    caller_hwnd: Option<u64>,
    caller_widget_id: Option<&str>,
) -> Option<Value> {
    let trimmed = method.trim();
    if !matches!(
        trimmed,
        "nai_npilot_acquire_focus_lease"
            | "nai_npilot_release_focus_lease"
            | "nai_npilot_window_action"
    ) {
        return payload;
    }

    let mut obj = match payload {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };

    if let Some(hwnd_u64) = caller_hwnd.filter(|&h| h != 0) {
        let missing_hwnd = obj
            .get("hwnd")
            .and_then(Value::as_u64)
            .filter(|&v| v != 0)
            .is_none();
        if missing_hwnd {
            obj.insert("hwnd".into(), Value::from(hwnd_u64));
        }
    }

    if let Some(widget_id) = caller_widget_id.map(str::trim).filter(|s| !s.is_empty()) {
        let missing_widget = obj
            .get("widgetId")
            .or_else(|| obj.get("widget_id"))
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if missing_widget {
            obj.insert("widgetId".into(), Value::from(widget_id));
        }
    }

    Some(Value::Object(obj))
}

fn str_field<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = args.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn node_id_field(args: &Value, keys: &[&str]) -> Option<NodeId> {
    str_field(args, keys).map(NodeId::new)
}

fn serialize_abi<T: serde::Serialize>(val: T, context: &str) -> AbiResult<Value> {
    serde_json::to_value(val).map_err(|e| ProtocolError::Internal {
        message: format!("failed to serialize {context}: {e}"),
    })
}

fn call_raw_or_fallback(
    registry: &NaiExtensionRegistry,
    port: ExtensionPortKind,
    rpc_method: &str,
    params: Value,
    fallback: Value,
) -> AbiResult<Value> {
    match registry.call_port_raw(port, rpc_method, params) {
        Ok(val) => Ok(val),
        Err(ProtocolError::UnsupportedCapability { .. }) => Ok(fallback),
        Err(ProtocolError::Transport { message }) if message.contains("method not found") => {
            Ok(fallback)
        }
        Err(err) => Err(err),
    }
}

fn call_port_result_or_fallback(
    res: AbiResult<Value>,
    fallback: Value,
) -> AbiResult<Value> {
    match res {
        Ok(val) => Ok(val),
        Err(ProtocolError::UnsupportedCapability { .. }) => Ok(fallback),
        Err(ProtocolError::Transport { message }) if message.contains("method not found") => {
            Ok(fallback)
        }
        Err(err) => Err(err),
    }
}

fn is_local_ai_method(method: &str) -> bool {
    method.starts_with("local_ai.")
        || method.starts_with("lusi.")
        || method == "nai_ai_request"
        || method == "nai_media_models"
        || method.starts_with("nai_lusi_")
        || method.starts_with("nai_vision_")
        || method.starts_with("nai_stt_")
        || method.starts_with("nai_tts_")
        || method.starts_with("nai_dictation_")
        || method.starts_with("nai_kelvin_")
        || method.starts_with("nai_web_search")
        || method.starts_with("nai_local_")
        || method.starts_with("nai_hardware")
        || method.starts_with("nai_model_")
        || method.starts_with("nai_voice_pe_")
        || method.starts_with("nai_combos_")
        || method.starts_with("nai_runtime_")
}

fn is_media_method(method: &str) -> bool {
    if method == "nai_media_models" {
        return false;
    }
    method.starts_with("media.")
        || method == "get_ffmpeg"
        || method == "get_demucs"
        || method == "nai_the_player_command"
        || method.starts_with("nai_cast_")
        || method.starts_with("nai_youtube_")
        || method.starts_with("nai_shorts_")
        || method.starts_with("nai_demucs_")
        || method.starts_with("nai_ffmpeg")
        || method.starts_with("nai_media_")
        || method.starts_with("nai_pip_")
}

fn is_workspace_method(method: &str) -> bool {
    method.starts_with("workspace.")
        || method.starts_with("nai_theselfie_")
        || method == "nai_graph"
        || method == "nai_toggle_pin"
        || method == "nai_agents"
        || method == "nai_get_drives"
        || method == "nai_get_known_folders"
        || method == "nai_activate"
        || method == "nai_open_path"
        || method == "nai_open_settings"
        || method == "nai_onboarding_complete"
        || method.starts_with("nai_activit")
        || method.starts_with("nai_pin")
        || method.starts_with("nai_pwa_")
        || method.starts_with("nai_files_")
        || method.starts_with("nai_social_")
        || method.starts_with("nai_club_")
        || method.starts_with("nai_alliance_")
        || method.starts_with("nai_agent_")
        || method.starts_with("nai_prefs_")
        || method.starts_with("nai_npilot_")
        || method.starts_with("nai_unified_queue_")
        || method.starts_with("nai_infra_")
}

fn map_local_ai_rpc_method(method: &str) -> String {
    match method {
        "nai_lusi_status" | "nai_lusi_readiness" => "lusi.status".to_owned(),
        "nai_lusi_orchestrator_overview" => "lusi.orchestrator_overview".to_owned(),
        "nai_lusi_discover" => "lusi.discover".to_owned(),
        "nai_lusi_quarantine_device" => "lusi.quarantine_device".to_owned(),
        "nai_lusi_relocate_workload" => "lusi.relocate_workload".to_owned(),
        "nai_lusi_widgets_state" => "widgets.state".to_owned(),
        "nai_lusi_widgets_tts" => "widgets.tts_by_id".to_owned(),
        "nai_vision_models" => "vision.models".to_owned(),
        "nai_vision_analyze" => "vision.analyze".to_owned(),
        "nai_vision_cancel" => "vision.cancel".to_owned(),
        "nai_model_server_models" => "local_ai.model_server_models".to_owned(),
        "nai_model_api_key_status" => "local_ai.api_key_status".to_owned(),
        "nai_model_api_key_set" => "local_ai.api_key_set".to_owned(),
        "nai_ai_request" => "local_ai.request".to_owned(),
        "nai_stt_live_status" => "stt.live_status".to_owned(),
        "nai_stt_live_start" => "stt.live_start".to_owned(),
        "nai_stt_live_push" => "stt.live_push".to_owned(),
        "nai_stt_live_stop" => "stt.live_stop".to_owned(),
        "nai_tts_speak" => "tts.speak".to_owned(),
        "nai_tts_speech_timestamps" => "tts.speech_with_timestamps".to_owned(),
        "nai_tts_dsp_get" => "tts.dsp_get".to_owned(),
        "nai_tts_dsp_set" => "tts.dsp_set".to_owned(),
        "nai_dictation_start" => "dictation.start".to_owned(),
        "nai_dictation_stop" => "dictation.stop".to_owned(),
        "nai_dictation_claim" => "dictation.claim".to_owned(),
        "nai_dictation_deliver" => "dictation.deliver".to_owned(),
        "nai_dictation_release" => "dictation.release".to_owned(),
        "nai_kelvin_status" => "kelvin.status".to_owned(),
        "nai_kelvin_pair" => "kelvin.pair".to_owned(),
        "nai_kelvin_unpair" => "kelvin.unpair".to_owned(),
        "nai_web_search" => "web_search.query".to_owned(),
        "nai_local_search" => "semantic.search".to_owned(),
        "nai_local_index" => "semantic.local_index".to_owned(),
        "nai_local_score" => "semantic.local_score".to_owned(),
        "nai_hardware_inventory" | "nai_hardware_profiles" => "hardware.inventory".to_owned(),
        "nai_voice_pe_status" => "local_ai.voice_pe_status".to_owned(),
        "nai_voice_pe_discover" => "local_ai.voice_pe_discover".to_owned(),
        "nai_voice_pe_configure" => "local_ai.voice_pe_configure".to_owned(),
        "nai_voice_pe_action" => "local_ai.voice_pe_action".to_owned(),
        "nai_voice_pe_forget" => "local_ai.voice_pe_forget".to_owned(),
        "nai_voice_pe_track" => "local_ai.voice_pe_track".to_owned(),
        "nai_voice_pe_affiliate_link" => "local_ai.voice_pe_affiliate_link".to_owned(),
        "nai_voice_pe_visualizer" => "voice_pe.visualizer".to_owned(),
        "nai_voice_pe_modes_get" => "voice_pe.modes_get".to_owned(),
        "nai_voice_pe_modes_set" => "voice_pe.modes_set".to_owned(),
        "nai_voice_pe_led_effects" => "voice_pe.led_effects".to_owned(),
        "nai_voice_pe_led_set" => "voice_pe.led_set".to_owned(),
        "nai_voice_pe_barge_in" => "voice_pe.barge_in".to_owned(),
        "nai_voice_pe_diagnostics" => "voice_pe.diagnostics".to_owned(),
        "nai_voice_pe_logs" => "voice_pe.logs".to_owned(),
        "nai_voice_pe_device_config" => "voice_pe.device_config".to_owned(),
        "nai_combos_list" => "combos.list".to_owned(),
        "nai_combos_catalog" => "combos.catalog".to_owned(),
        "nai_combos_save" => "combos.save".to_owned(),
        "nai_combos_resolve" => "combos.resolve".to_owned(),
        "nai_combos_run" => "combos.run".to_owned(),
        "nai_combos_speech" => "combos.speech".to_owned(),
        "nai_combos_speech_cancel" => "combos.speech_cancel".to_owned(),
        "nai_runtime_services" => "runtime.services".to_owned(),
        "nai_runtime_service_action" => "runtime.service_action".to_owned(),
        "nai_runtime_rescan" => "runtime.rescan".to_owned(),
        "nai_media_models" => "media.models".to_owned(),
        other if other.starts_with("local_ai.") || other.starts_with("lusi.") => other.to_owned(),
        other => format!("local_ai.{}", other.trim_start_matches("nai_")),
    }
}

fn map_media_rpc_method(method: &str) -> String {
    match method {
        "media.status" | "nai_cast_status" => "cast.status".to_owned(),
        "nai_cast_capabilities" => "cast.capabilities".to_owned(),
        "nai_cast_devices" => "cast.devices".to_owned(),
        "nai_cast_play" => "cast.play".to_owned(),
        "nai_cast_pause" => "cast.pause".to_owned(),
        "nai_cast_stop" => "cast.stop".to_owned(),
        "nai_cast_volume" => "cast.volume".to_owned(),
        "nai_cast_disconnect" => "cast.disconnect".to_owned(),
        "nai_cast_session" => "cast.session".to_owned(),
        "nai_cast_events" => "cast.events".to_owned(),
        "nai_cast_reconnect" => "cast.reconnect".to_owned(),
        "nai_cast_install_direct" => "cast.install_direct".to_owned(),
        "nai_cast_start_experimental" => "cast.start_experimental".to_owned(),
        "nai_cast_media" => "cast.media".to_owned(),
        "nai_cast_seek" => "cast.seek".to_owned(),
        "nai_cast_refresh" => "cast.refresh".to_owned(),
        "nai_cast_pair_direct" => "cast.pair_direct".to_owned(),
        "nai_youtube_playlists" => "youtube.playlists".to_owned(),
        "nai_youtube_shelf" => "youtube.shelf".to_owned(),
        "nai_youtube_resolve" => "youtube.resolve".to_owned(),
        "nai_youtube_oauth_status" => "youtube.oauth_status".to_owned(),
        "nai_youtube_playlist_detail" => "youtube.playlist_detail".to_owned(),
        "nai_youtube_oauth_start" => "youtube.oauth_start".to_owned(),
        "nai_youtube_sign_out" => "youtube.sign_out".to_owned(),
        "nai_shorts_queue" => "shorts.queue".to_owned(),
        "nai_shorts_search" => "shorts.search".to_owned(),
        "nai_shorts_enqueue" => "shorts.enqueue".to_owned(),
        "nai_shorts_next" => "shorts.next".to_owned(),
        "nai_demucs_separate" => "demucs.separate".to_owned(),
        "get_demucs" => "demucs.status".to_owned(),
        "nai_ffmpeg_probe" => "ffmpeg.probe".to_owned(),
        "get_ffmpeg" => "ffmpeg.status".to_owned(),
        "nai_media_session_query" => "media_session.query".to_owned(),
        "nai_media_session_create" => "media_session.create".to_owned(),
        "nai_media_session_update_state" => "media_session.update_state".to_owned(),
        "nai_media_session_set_volume" => "media_session.set_volume".to_owned(),
        "nai_media_session_transfer" => "media_session.transfer".to_owned(),
        "nai_media_session_close" => "media_session.close".to_owned(),
        "nai_the_player_command" => "media_session.the_player_command".to_owned(),
        "nai_pip_query" => "media_pip.query".to_owned(),
        "nai_pip_show" => "media_pip.show".to_owned(),
        "nai_pip_hide" => "media_pip.hide".to_owned(),
        "nai_pip_toggle" => "media_pip.toggle".to_owned(),
        "nai_pip_drag_start" => "media_pip.drag_start".to_owned(),
        "nai_theselfie_status" | "nai_theselfie_state" => "theselfie.status".to_owned(),
        "nai_theselfie_trigger" => "theselfie.trigger".to_owned(),
        other if other.starts_with("media.") => other.to_owned(),
        other if other.starts_with("nai_") => format!("media.{}", other.trim_start_matches("nai_")),
        other => format!("media.{other}"),
    }
}

fn map_workspace_rpc_method(method: &str) -> String {
    match method {
        "workspace.list" | "nai_activities" => "workspace.activities".to_owned(),
        "nai_activity_create" => "workspace.activity_create".to_owned(),
        "nai_activity_switch" => "workspace.activity_switch".to_owned(),
        "nai_activity_bind" => "workspace.activity_bind".to_owned(),
        "nai_activity_restore" => "workspace.activity_restore".to_owned(),
        "nai_activity_set_scratchpad" => "workspace.activity_set_scratchpad".to_owned(),
        "nai_pins_resolve" => "workspace.pins_resolve".to_owned(),
        "nai_pin_set" => "workspace.pin_set".to_owned(),
        "nai_pin_remove" => "workspace.pin_remove".to_owned(),
        "nai_toggle_pin" => "workspace.toggle_pin".to_owned(),
        "nai_pwa_status" => "workspace.pwa_status".to_owned(),
        "nai_pwa_install" => "workspace.pwa_install".to_owned(),
        "nai_pwa_launch" => "workspace.pwa_launch".to_owned(),
        "nai_pwa_uninstall" => "workspace.pwa_uninstall".to_owned(),
        "nai_pwa_refresh" => "workspace.pwa_refresh".to_owned(),
        "nai_prefs_get" => "workspace.prefs_get".to_owned(),
        "nai_prefs_set" => "workspace.prefs_set".to_owned(),
        "nai_social_status" | "nai_social_timeline" => "workspace.social_status".to_owned(),
        "nai_social_compose" => "workspace.social_compose".to_owned(),
        "nai_club_status" => "workspace.club_status".to_owned(),
        "nai_club_connect" => "workspace.club_connect".to_owned(),
        "nai_club_disconnect" => "workspace.club_disconnect".to_owned(),
        "nai_club_register" => "workspace.club_register".to_owned(),
        "nai_alliance_set_preferred" => "workspace.alliance_set_preferred".to_owned(),
        "nai_agents" => "workspace.agents".to_owned(),
        "nai_agent_focus" => "workspace.agent_focus".to_owned(),
        "nai_agent_start" => "workspace.agent_start".to_owned(),
        "nai_agent_stop" => "workspace.agent_stop".to_owned(),
        "nai_agent_logs" => "workspace.agent_logs".to_owned(),
        "nai_get_drives" => "workspace.drives".to_owned(),
        "nai_get_known_folders" => "workspace.known_folders".to_owned(),
        "nai_telemetry" => "workspace.telemetry".to_owned(),
        "nai_npilot_state" => "workspace.npilot_state".to_owned(),
        "nai_npilot_runtime_catalog" => "workspace.npilot_runtime_catalog".to_owned(),
        "nai_npilot_context" => "workspace.npilot_context".to_owned(),
        "nai_npilot_episodes" => "workspace.npilot_episodes".to_owned(),
        "nai_npilot_capture" => "workspace.npilot_capture".to_owned(),
        "nai_npilot_vision_targets" => "workspace.npilot_vision_targets".to_owned(),
        "nai_npilot_capture_target" => "workspace.npilot_capture_target".to_owned(),
        "nai_npilot_vision_describe" => "workspace.npilot_vision_describe".to_owned(),
        "nai_npilot_describe_attachment" => "workspace.npilot_describe_attachment".to_owned(),
        "nai_npilot_ocr" => "workspace.npilot_ocr".to_owned(),
        "nai_npilot_deictic" => "workspace.npilot_deictic".to_owned(),
        "nai_npilot_namespace" => "workspace.npilot_namespace".to_owned(),
        "nai_npilot_persona" => "workspace.npilot_persona".to_owned(),
        "nai_npilot_memory_delete" => "workspace.npilot_memory_delete".to_owned(),
        "nai_npilot_memory_clear" => "workspace.npilot_memory_clear".to_owned(),
        "nai_npilot_acquire_focus_lease" => "workspace.npilot_acquire_focus_lease".to_owned(),
        "nai_npilot_release_focus_lease" => "workspace.npilot_release_focus_lease".to_owned(),
        "nai_npilot_activity" => "workspace.npilot_activity".to_owned(),
        "nai_npilot_set_activity" => "workspace.npilot_set_activity".to_owned(),
        "nai_npilot_notify_commit" => "workspace.npilot_notify_commit".to_owned(),
        "nai_npilot_notify_editor_focus" => "workspace.npilot_notify_editor_focus".to_owned(),
        "nai_npilot_proactive_pending" => "workspace.npilot_proactive_pending".to_owned(),
        "nai_npilot_window_action" => "workspace.npilot_window_action".to_owned(),
        "nai_npilot_lattice_publish_context" => {
            "workspace.npilot_lattice_publish_context".to_owned()
        }
        "nai_npilot_lattice_research" => "workspace.npilot_lattice_research".to_owned(),
        "nai_npilot_lattice_bridge_state" => "workspace.npilot_lattice_bridge_state".to_owned(),
        "nai_npilot_lattice_import_conversations" => {
            "workspace.npilot_lattice_import_conversations".to_owned()
        }
        "nai_graph" => "workspace.graph".to_owned(),
        "nai_activate" => "workspace.activate".to_owned(),
        "nai_open_path" => "workspace.open_path".to_owned(),
        "nai_open_program_location" => "workspace.open_program_location".to_owned(),
        "nai_social_notifications" => "workspace.social_notifications".to_owned(),
        "nai_open_settings" => "workspace.open_settings".to_owned(),
        "nai_onboarding_complete" => "workspace.onboarding_complete".to_owned(),
        "nai_files_dialogs_sync" => "workspace.files_dialogs_sync".to_owned(),
        "nai_unified_queue_list" => "workspace.unified_queue_list".to_owned(),
        "nai_unified_queue_clear_done" => "workspace.unified_queue_clear_done".to_owned(),
        other if other.starts_with("workspace.") => other.to_owned(),
        other => format!("workspace.{}", other.trim_start_matches("nai_")),
    }
}

/// Dispatch canonical (`vanguard.*`, `store.*`, `updater.*`, `pilot.*`, `audio.*`,
/// `local_ai.*`, `media.*`, `workspace.*`) and optional UI methods through
/// `NaiExtensionRegistry`, returning graceful JSON fallbacks whenever
/// `NullExtensionBundle` (or an uninstalled port) is active.
pub fn dispatch_extension_invoke(
    registry: &NaiExtensionRegistry,
    method: &str,
    payload: Option<Value>,
) -> AbiResult<Value> {
    let method = method.trim();
    if method.is_empty() {
        return Err(ProtocolError::InvalidArgument {
            field: "method".to_owned(),
            reason: "extension_invoke method cannot be empty".to_owned(),
        });
    }

    let args = payload.unwrap_or_else(|| serde_json::json!({}));
    let status = registry.status();

    match method {
        // ── Canonical Focus Predictor Port ────────────────────────────────
        "vanguard.ingest_focus_event" => {
            let event: FocusTelemetryEvent =
                serde_json::from_value(args).map_err(|e| ProtocolError::InvalidArgument {
                    field: "payload".to_owned(),
                    reason: format!("invalid FocusTelemetryEvent payload: {e}"),
                })?;
            registry.vanguard().ingest_focus_event(&event)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "vanguard.predict_next" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 50) as usize;
            let batch = registry.vanguard().predict_next(limit)?;
            serialize_abi(batch, "PredictionBatch")
        }

        // ── Canonical Store Broker Port ───────────────────────────────────
        "store.search_catalog" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let entries = registry.store().search_catalog(query, limit)?;
            serialize_abi(entries, "Vec<StoreAppEntry>")
        }
        "store.install_app" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).ok_or_else(|| {
                ProtocolError::InvalidArgument {
                    field: "app_id".to_owned(),
                    reason: "store.install_app requires app_id".to_owned(),
                }
            })?;
            let target_node = node_id_field(&args, &["target_node", "targetNode"]);
            let receipt = registry
                .store()
                .install_app(app_id, target_node.as_ref())?;
            serialize_abi(receipt, "StoreInstallResult")
        }
        "store.reconcile" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).ok_or_else(|| {
                ProtocolError::InvalidArgument {
                    field: "app_id".to_owned(),
                    reason: "store.reconcile requires app_id".to_owned(),
                }
            })?;
            if !status.store.installed {
                return Ok(serde_json::json!({
                    "appId": app_id,
                    "installed": false,
                    "phases": [],
                    "selectedProviders": [],
                    "registeredMcpServers": [],
                    "bundleMode": status.bundle_mode,
                    "message": "external store broker extension is not installed",
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Store, "store.reconcile", args)
        }
        "store.mcp_servers" => {
            if !status.store.installed {
                return Ok(serde_json::json!([]));
            }
            registry.call_port_raw(ExtensionPortKind::Store, "store.mcp_servers", args)
        }

        // ── Canonical Updater Service Port ────────────────────────────────
        "updater.check_updates" => {
            let node_id = node_id_field(&args, &["node_id", "nodeId"]);
            let updates = registry.updater().check_updates(node_id.as_ref())?;
            serialize_abi(updates, "Vec<PackageUpdateInfo>")
        }
        "updater.apply_update" => {
            let package_id =
                str_field(&args, &["package_id", "packageId", "id"]).ok_or_else(|| {
                    ProtocolError::InvalidArgument {
                        field: "package_id".to_owned(),
                        reason: "updater.apply_update requires package_id".to_owned(),
                    }
                })?;
            if !status.updater.installed {
                return Ok(serde_json::json!({
                    "package_id": package_id,
                    "installed_version": "",
                    "hot_reloaded": false,
                    "installed": false,
                    "bundle_mode": status.bundle_mode,
                    "message": "external updater extension is not installed",
                }));
            }
            let target_version = str_field(&args, &["target_version", "targetVersion"]);
            let receipt = registry
                .updater()
                .apply_update(package_id, target_version)?;
            serialize_abi(receipt, "UpdateApplyReceipt")
        }
        "updater.rollback" => {
            let package_id =
                str_field(&args, &["package_id", "packageId", "id"]).ok_or_else(|| {
                    ProtocolError::InvalidArgument {
                        field: "package_id".to_owned(),
                        reason: "updater.rollback requires package_id".to_owned(),
                    }
                })?;
            if !status.updater.installed {
                return Ok(serde_json::json!({
                    "packageId": package_id,
                    "installed": false,
                    "rolledBack": false,
                    "bundleMode": status.bundle_mode,
                    "message": "external updater extension is not installed",
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Updater, "updater.rollback", args)
        }
        "updater.install_local" => {
            if !status.updater.installed {
                return Ok(serde_json::json!({
                    "installed": false,
                    "bundleMode": status.bundle_mode,
                    "message": "external updater extension is not installed",
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Updater, "updater.install_local", args)
        }
        "updater.provision_plan" => {
            if !status.updater.installed {
                return Ok(serde_json::json!({
                    "installed": false,
                    "executionOrder": [],
                    "bundleMode": status.bundle_mode,
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Updater, "updater.provision_plan", args)
        }
        "provisioning_status" | "provisioning_plan" | "provisioning_apply" => {
            let plan_args = args
                .get("request")
                .cloned()
                .map(|selection| serde_json::json!({ "selection": selection }))
                .unwrap_or_else(|| args.clone());
            let plan = if status.updater.installed {
                registry
                    .call_port_raw(ExtensionPortKind::Updater, "updater.provision_plan", plan_args)
                    .unwrap_or_else(|_| serde_json::json!({}))
            } else {
                serde_json::json!({})
            };
            Ok(build_provisioning_status_from_plan(&plan))
        }
        "provisioning_cancel" => Ok(serde_json::json!({ "cancelled": true })),
        "provisioning_open_url" => {
            let url = str_field(&args, &["url"]).unwrap_or("");
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err(ProtocolError::InvalidArgument {
                    field: "url".to_owned(),
                    reason: "provisioning_open_url only accepts http(s) URLs".to_owned(),
                });
            }
            let _ = open::that_detached(url);
            Ok(serde_json::json!({ "opened": true }))
        }

        // ── Canonical N-Pilot Kernel Port ─────────────────────────────────
        "pilot.run_turn" => {
            if !status.pilot.installed {
                let thread_id = str_field(&args, &["thread_id", "threadId"]).unwrap_or("");
                return Ok(serde_json::json!({
                    "installed": false,
                    "bundle_mode": status.bundle_mode,
                    "thread_id": thread_id,
                    "run_id": "",
                    "reply": "",
                    "invoked_tools": [],
                    "message": "external N-Pilot kernel extension is not installed",
                }));
            }
            let req: PilotTurnRequest =
                serde_json::from_value(args).map_err(|e| ProtocolError::InvalidArgument {
                    field: "payload".to_owned(),
                    reason: format!("invalid PilotTurnRequest payload: {e}"),
                })?;
            let resp = registry.pilot().run_turn(req)?;
            serialize_abi(resp, "PilotTurnResponse")
        }
        "pilot.cancel_run" => {
            let run_id = str_field(&args, &["run_id", "runId"]).unwrap_or("");
            let cancelled = registry.pilot().cancel_run(run_id)?;
            Ok(serde_json::json!({ "cancelled": cancelled }))
        }

        // ── Canonical Audio Capabilities Port ─────────────────────────────
        "audio.list_profiles" => registry.audio().list_profiles(),
        "audio.rme_status" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            registry.audio().rme_status(hardware_id)
        }
        "audio.spatial_formats" => {
            let endpoint_id = str_field(&args, &["endpoint_id", "endpointId", "id"]).unwrap_or("");
            registry.audio().spatial_formats(endpoint_id)
        }
        "audio.endpoint_processing" => {
            let endpoint_id = str_field(&args, &["endpoint_id", "endpointId", "id"]).unwrap_or("");
            registry.audio().endpoint_processing(endpoint_id)
        }
        "audio.vendor_info" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            registry.audio().vendor_info(hardware_id)
        }
        "audio.toggle_pin" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            registry.audio().toggle_pin(hardware_id)
        }

        // ── Optional UI Compatibility Bridges ─────────────────────────────
        "get_focus_prediction" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 50) as usize;
            if status.vanguard.installed {
                match registry.call_port_raw(
                    ExtensionPortKind::Vanguard,
                    "vanguard.get_focus_prediction",
                    args.clone(),
                ) {
                    Ok(val) => return Ok(val),
                    Err(ProtocolError::Transport { message })
                        if message.contains("method not found") => {}
                    Err(err) => return Err(err),
                }
            }
            let batch = registry.vanguard().predict_next(limit)?;
            let top = batch.predictions.first();
            let highlighted_app_id = top.map(|p| p.app_id.clone());
            let highlight_strength = top.map(|p| p.score.clamp(0.0, 1.0)).unwrap_or(0.0);
            let warmed_up = !batch.predictions.is_empty();
            Ok(serde_json::json!({
                "predictions": batch.predictions,
                "hlc": batch.hlc,
                "model_version": batch.model_version,
                "highlightedAppId": highlighted_app_id,
                "highlightStrength": highlight_strength,
                "warmedUp": warmed_up,
                "transitionCount": 0,
                "activeProfile": if status.vanguard.installed { "vanguard" } else { "null" },
                "modelId": batch.model_version,
                "calibrationReady": warmed_up,
                "updatedAtMs": batch.hlc.wall_ms,
            }))
        }
        "get_focus_prediction_diagnostics" => {
            let fallback = serde_json::json!({
                "transitionCount": 0,
                "vocabularySize": 0,
                "activeModel": status.vanguard.id.clone().unwrap_or_else(|| "none".to_owned()),
                "activeModelVersion": status.vanguard.version.clone().unwrap_or_else(|| "none".to_owned()),
                "shadowModel": "none",
                "shadowModelVersion": "none",
                "shadowStatus": if status.vanguard.installed { "active" } else { "uninstalled" },
                "installed": status.vanguard.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            match registry.call_port_raw(
                ExtensionPortKind::Vanguard,
                "vanguard.get_diagnostics",
                args.clone(),
            ) {
                Ok(val) => return Ok(val),
                Err(ProtocolError::Transport { message })
                    if message.contains("method not found") => {}
                Err(err) => return Err(err),
            }
            let batch = registry.vanguard().predict_next(1)?;
            Ok(serde_json::json!({
                "transitionCount": batch.predictions.len(),
                "vocabularySize": batch.predictions.len(),
                "activeModel": status.vanguard.id.unwrap_or_else(|| batch.model_version.clone()),
                "activeModelVersion": batch.model_version,
                "shadowModel": "none",
                "shadowModelVersion": "none",
                "shadowStatus": "active",
                "installed": true,
                "bundleMode": status.bundle_mode,
                "warmedUp": !batch.predictions.is_empty(),
            }))
        }
        "nai_apps" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let entries = registry.store().search_catalog(query, limit)?;
            serialize_abi(entries, "Vec<StoreAppEntry>")
        }
        "nai_catalog" => {
            let fallback = serde_json::json!([]);
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.catalog",
                args,
                fallback,
            )
        }
        "nai_catalog_entry" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).unwrap_or("");
            let fallback = serde_json::json!({
                "id": app_id,
                "installed": false,
                "state": "NotInstalled",
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed || app_id.is_empty() {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.catalog_entry",
                args,
                fallback,
            )
        }
        "nai_app_status" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).unwrap_or("");
            let fallback = serde_json::json!({
                "id": app_id,
                "installed": false,
                "state": "NotInstalled",
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed || app_id.is_empty() {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.app_status",
                args,
                fallback,
            )
        }
        "nai_install" | "nai_agentic_install_app" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).unwrap_or("");
            if app_id.is_empty() {
                return Ok(serde_json::json!({
                    "app_id": "",
                    "version": "",
                    "installed": false,
                    "message": "external store broker extension is not installed",
                }));
            }
            let target_node = node_id_field(&args, &["target_node", "targetNode"]);
            let receipt = registry
                .store()
                .install_app(app_id, target_node.as_ref())?;
            serialize_abi(receipt, "StoreInstallResult")
        }
        "nai_update" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).unwrap_or("");
            let fallback = serde_json::json!({
                "app_id": app_id,
                "version": "",
                "installed": false,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed || app_id.is_empty() {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.update",
                args,
                fallback,
            )
        }
        "nai_uninstall" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).unwrap_or("");
            let fallback = serde_json::json!({
                "app_id": app_id,
                "uninstalled": false,
                "installed": false,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed || app_id.is_empty() {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.uninstall",
                args,
                fallback,
            )
        }
        "nai_launch" | "nai_store_launch" | "nai_agentic_launch_app" => {
            let fallback = serde_json::json!({
                "ok": false,
                "launched": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.launch",
                args,
                fallback,
            )
        }
        "nai_remember_launch" => {
            let fallback = serde_json::json!({ "ok": false, "installed": status.store.installed });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.remember_launch",
                args,
                fallback,
            )
        }
        "nai_remember_native_launch" => {
            let fallback = serde_json::json!({ "ok": false, "installed": status.store.installed });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.remember_native_launch",
                args,
                fallback,
            )
        }
        "nai_store_detection_snapshot" => {
            let fallback = serde_json::json!({
                "installed": status.store.installed,
                "entries": {},
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.detection_snapshot",
                args,
                fallback,
            )
        }
        "nai_store_jobs" => {
            let fallback = serde_json::json!([]);
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.jobs",
                args,
                fallback,
            )
        }
        "nai_store_cancel" => {
            let fallback = serde_json::json!({
                "cancelled": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.cancel",
                args,
                fallback,
            )
        }
        "nai_capsules" => {
            let fallback = serde_json::json!([]);
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.capsules",
                args,
                fallback,
            )
        }
        "nai_capabilities" => Ok(serde_json::json!([])),
        "nai_gateway_models" => {
            let fallback = serde_json::json!({
                "ok": false,
                "models": [],
                "message": "local AI extension is not installed",
            });
            if !status.local_ai.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::LocalAi,
                "lusi.status",
                args,
                fallback,
            )
        }
        "nai_lane_status" => {
            let fallback = serde_json::json!({
                "installed": status.store.installed,
                "lanes": {},
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.lane_status",
                args,
                fallback,
            )
        }
        "nai_reconcile" | "nai_agentic_reconcile" | "nai_agentic_repair" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"])
                .unwrap_or("")
                .to_owned();
            if !status.store.installed || app_id.is_empty() {
                return Ok(serde_json::json!({
                    "appId": app_id,
                    "installed": false,
                    "phases": [],
                    "selectedProviders": [],
                    "registeredMcpServers": [],
                    "bundleMode": status.bundle_mode,
                    "message": "external store broker extension is not installed",
                }));
            }
            let mut reconcile_args = args;
            if let Some(obj) = reconcile_args.as_object_mut() {
                obj.entry("app_id".to_owned())
                    .or_insert_with(|| Value::String(app_id));
            }
            registry.call_port_raw(ExtensionPortKind::Store, "store.reconcile", reconcile_args)
        }
        "nai_agentic_mcp_servers" => {
            let fallback = serde_json::json!([]);
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.mcp_servers",
                args,
                fallback,
            )
        }
        "nai_agentic_detail" => {
            let app_id = str_field(&args, &["app_id", "appId", "id"]).unwrap_or("");
            let fallback = serde_json::json!({
                "id": app_id,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_detail",
                args,
                fallback,
            )
        }
        "nai_agentic_handoff" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_handoff",
                args,
                fallback,
            )
        }
        "nai_agentic_instance" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_instance",
                args,
                fallback,
            )
        }
        "nai_agentic_mcp_start" | "nai_agentic_mcp_restart" => {
            let fallback = serde_json::json!({
                "ok": false,
                "started": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_mcp_start",
                args,
                fallback,
            )
        }
        "nai_agentic_overview" => {
            let fallback = serde_json::json!({
                "installed": status.store.installed,
                "apps": [],
                "entries": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_overview",
                args,
                fallback,
            )
        }
        "nai_agentic_provision" | "nai_agentic_install_enable" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
                "message": "external store broker extension is not installed",
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_provision",
                args,
                fallback,
            )
        }
        "nai_agentic_queue_cancel" => {
            let fallback = serde_json::json!({
                "ok": false,
                "cancelled": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_queue_cancel",
                args,
                fallback,
            )
        }
        "nai_agentic_queue_enqueue" | "nai_agentic_install_mcp" => {
            let fallback = serde_json::json!({
                "ok": false,
                "enqueued": false,
                "installed": status.store.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_queue_enqueue",
                args,
                fallback,
            )
        }
        "nai_agentic_queue_list" => {
            let fallback = serde_json::json!([]);
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_queue_list",
                args,
                fallback,
            )
        }
        "nai_agentic_update_all" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.store.installed,
                "updated": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.agentic_update_all",
                args,
                fallback,
            )
        }
        "nai_store_update_all" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.store.installed,
                "updated": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.store.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Store,
                "store.update_all",
                args,
                fallback,
            )
        }
        "nai_packages_list" | "nai_packages_status" => {
            let fallback = serde_json::json!([]);
            if !status.updater.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Updater,
                "updater.packages_status",
                args,
                fallback,
            )
        }
        "nai_packages_check" | "nai_updates_check_now" => {
            let node_id = node_id_field(&args, &["node_id", "nodeId"]);
            let updates = registry.updater().check_updates(node_id.as_ref())?;
            serialize_abi(updates, "Vec<PackageUpdateInfo>")
        }
        "nai_packages_install" | "nai_packages_update_all" | "nai_updates_install_component" => {
            let package_id = str_field(
                &args,
                &[
                    "package_id",
                    "packageId",
                    "component_id",
                    "componentId",
                    "component",
                    "id",
                ],
            )
            .unwrap_or("");
            if !status.updater.installed || package_id.is_empty() {
                return Ok(serde_json::json!({
                    "package_id": package_id,
                    "installed_version": "",
                    "hot_reloaded": false,
                    "installed": false,
                    "bundle_mode": status.bundle_mode,
                    "message": "external updater extension is not installed",
                }));
            }
            let target_version = str_field(&args, &["target_version", "targetVersion"]);
            let receipt = registry
                .updater()
                .apply_update(package_id, target_version)?;
            serialize_abi(receipt, "UpdateApplyReceipt")
        }
        "nai_packages_rollback" => {
            let package_id = str_field(&args, &["package_id", "packageId", "id"]).unwrap_or("");
            if !status.updater.installed || package_id.is_empty() {
                return Ok(serde_json::json!({
                    "packageId": package_id,
                    "installed": false,
                    "rolledBack": false,
                    "bundleMode": status.bundle_mode,
                    "message": "external updater extension is not installed",
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Updater, "updater.rollback", args)
        }
        "nai_packages_set_index_url" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.updater.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.updater.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Updater,
                "updater.set_index_url",
                args,
                fallback,
            )
        }
        "nai_packages_overview" => {
            let fallback = serde_json::json!({
                "installed": status.updater.installed,
                "packages": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.updater.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Updater,
                "updater.overview",
                args,
                fallback,
            )
        }
        "nai_packages_install_local" => {
            if !status.updater.installed {
                return Ok(serde_json::json!({
                    "installed": false,
                    "bundleMode": status.bundle_mode,
                    "message": "external updater extension is not installed",
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Updater, "updater.install_local", args)
        }
        "nai_packages_provision_plan" => {
            if !status.updater.installed {
                return Ok(serde_json::json!({
                    "installed": false,
                    "executionOrder": [],
                    "bundleMode": status.bundle_mode,
                }));
            }
            registry.call_port_raw(ExtensionPortKind::Updater, "updater.provision_plan", args)
        }
        "nai_updates_postpone" => {
            let fallback = serde_json::json!({
                "ok": false,
                "postponed": false,
                "installed": status.updater.installed,
                "bundleMode": status.bundle_mode,
                "message": "external updater extension is not installed",
            });
            if !status.updater.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Updater,
                "updater.postpone",
                args,
                fallback,
            )
        }
        "nai_updates_resume" => {
            let fallback = serde_json::json!({
                "ok": false,
                "resumed": false,
                "installed": status.updater.installed,
                "bundleMode": status.bundle_mode,
                "message": "external updater extension is not installed",
            });
            if !status.updater.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Updater,
                "updater.resume",
                args,
                fallback,
            )
        }
        "nai_npilot_ask" | "nai_npilot_ask_stream" => {
            let thread_id = str_field(&args, &["thread_id", "threadId"]).unwrap_or("default");
            let fallback = serde_json::json!({
                "installed": false,
                "ok": false,
                "bundle_mode": status.bundle_mode,
                "thread_id": thread_id,
                "run_id": "",
                "reply": "",
                "invoked_tools": [],
                "message": "external N-Pilot kernel extension is not installed",
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.run_turn",
                args,
                fallback,
            )
        }
        "nai_npilot_suggest" => {
            let fallback = serde_json::json!({
                "installed": status.pilot.installed,
                "suggestions": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.suggest",
                args,
                fallback,
            )
        }
        "nai_lattice_widget_snapshot" => {
            let ids = args
                .get("ids")
                .and_then(Value::as_array)
                .or_else(|| args.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default();
            Ok(crate::obs::lattice_widgets::snapshot_blocking(ids))
        }
        "nai_lattice_widget_catalog" => Ok(crate::obs::lattice_widgets::catalog_blocking()),
        "nai_npilot_capability_matrix" | "pilot.capability_matrix" => {
            let fallback = serde_json::json!({
                "installed": status.pilot.installed,
                "capabilities": [],
                "bundleMode": status.bundle_mode,
                "chat": true,
                "vision": false,
                "ocr": true,
                "agentic_action": {
                    "available": false,
                    "state": "disabled",
                },
                "full_app_context": {
                    "state": "unavailable",
                },
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.capability_matrix",
                args,
                fallback,
            )
        }
        "nai_npilot_agent_cancel" => {
            if !status.pilot.installed {
                return Ok(serde_json::json!({
                    "ok": false,
                    "cancelled": false,
                    "installed": false,
                    "bundleMode": status.bundle_mode,
                    "message": "external N-Pilot kernel extension is not installed",
                }));
            }
            let run_id =
                str_field(&args, &["run_id", "runId", "request_id", "requestId", "id"])
                    .unwrap_or("");
            let cancelled = registry.pilot().cancel_run(run_id)?;
            Ok(serde_json::json!({
                "ok": cancelled,
                "cancelled": cancelled,
                "installed": true,
            }))
        }
        "nai_npilot_agent_capabilities" => {
            let fallback = serde_json::json!({
                "installed": status.pilot.installed,
                "capabilities": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.agent_capabilities",
                args,
                fallback,
            )
        }
        "nai_npilot_agent_set_enabled" => {
            let fallback = serde_json::json!({
                "ok": false,
                "enabled": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.agent_set_enabled",
                args,
                fallback,
            )
        }
        "nai_npilot_agent_state" => {
            let fallback = serde_json::json!({
                "installed": status.pilot.installed,
                "enabled": false,
                "health": "unavailable",
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.agent_state",
                args,
                fallback,
            )
        }
        "nai_npilot_agent_submit" => {
            let fallback = serde_json::json!({
                "ok": false,
                "accepted": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
                "message": "external N-Pilot kernel extension is not installed",
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.agent_submit",
                args,
                fallback,
            )
        }
        "nai_npilot_backend_probe" => {
            let fallback = serde_json::json!({
                "ok": false,
                "reachable": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.backend_probe",
                args,
                fallback,
            )
        }
        "nai_npilot_set_backend" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.set_backend",
                args,
                fallback,
            )
        }
        "nai_npilot_cloud_ask_stream" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
                "message": "external N-Pilot kernel extension is not installed",
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.cloud_ask_stream",
                args,
                fallback,
            )
        }
        "nai_npilot_skills_list" => {
            let fallback = serde_json::json!({
                "installed": status.pilot.installed,
                "skills": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.skills_list",
                args,
                fallback,
            )
        }
        "nai_npilot_transcribe" => {
            let fallback = serde_json::json!({
                "ok": false,
                "text": "",
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.transcribe",
                args,
                fallback,
            )
        }
        "nai_npilot_session_ack" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.session_ack",
                args,
                fallback,
            )
        }
        "nai_npilot_session_attach" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.session_attach",
                args,
                fallback,
            )
        }
        "nai_npilot_session_bind" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.session_bind",
                args,
                fallback,
            )
        }
        "nai_npilot_session_detach" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.session_detach",
                args,
                fallback,
            )
        }
        "nai_npilot_session_list" => {
            let fallback = serde_json::json!({
                "installed": status.pilot.installed,
                "sessions": [],
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.session_list",
                args,
                fallback,
            )
        }
        "nai_npilot_session_open" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.pilot.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.session_open",
                args,
                fallback,
            )
        }
        "nai_telemetry" => {
            let bridge = SeelenWin32Bridge::instance();
            let fallback = serde_json::json!({
                "node": bridge.node_descriptor().ok(),
                "hlc": bridge.current_hlc(),
                "focus_events_buffered": bridge.recent_focus_events().len(),
                "intent_history_len": bridge.intent_history().len(),
                "active_streams": bridge.list_streams().len(),
                "extensions": status,
            });
            if !status.workspace.installed {
                return Ok(fallback);
            }
            call_port_result_or_fallback(
                registry.workspace().invoke("workspace.telemetry", args),
                fallback,
            )
        }
        "get_audio_hardware_profiles"
        | "nai_audio_profiles"
        | "nai_audio_hardware_profiles"
        | "audio_hardware_profiles" => registry.audio().list_profiles(),
        "get_audio_rme_status" | "nai_audio_rme_status" | "audio_rme_status" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            registry.audio().rme_status(hardware_id)
        }
        "get_audio_spatial_formats" | "nai_audio_spatial_formats" | "audio_spatial_formats" => {
            let endpoint_id = str_field(&args, &["endpoint_id", "endpointId", "id"]).unwrap_or("");
            registry.audio().spatial_formats(endpoint_id)
        }
        "get_audio_endpoint_processing"
        | "nai_audio_endpoint_processing"
        | "audio_endpoint_processing" => {
            let endpoint_id = str_field(&args, &["endpoint_id", "endpointId", "id"]).unwrap_or("");
            registry.audio().endpoint_processing(endpoint_id)
        }
        "get_audio_vendor_app_info" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            let fallback = serde_json::json!({
                "installed": status.audio.installed,
                "supported": false,
                "hardwareId": hardware_id,
                "bundleMode": status.bundle_mode,
            });
            if !status.audio.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Audio,
                "audio.vendor_app_info",
                args,
                fallback,
            )
        }
        "nai_audio_vendor_info" | "nai_audio_vendor_app_info" | "audio_vendor_app_info" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            registry.audio().vendor_info(hardware_id)
        }
        "nai_audio_toggle_pin" | "audio_toggle_pin" => {
            let hardware_id = str_field(&args, &["hardware_id", "hardwareId", "id"]).unwrap_or("");
            registry.audio().toggle_pin(hardware_id)
        }
        "audio_launch_vendor_app"
        | "audio_rme_command"
        | "audio_set_effect"
        | "audio_set_enhancements"
        | "audio_set_spatial_format" => {
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.audio.installed,
                "method": method,
                "bundle_mode": status.bundle_mode,
                "message": "external audio capabilities extension is not installed",
            });
            if !status.audio.installed {
                return Ok(fallback);
            }
            let rpc = format!("audio.{}", method.trim_start_matches("audio_"));
            call_raw_or_fallback(registry, ExtensionPortKind::Audio, &rpc, args, fallback)
        }
        other
            if other.starts_with("nai_audio_")
                || other.starts_with("audio_")
                || other.starts_with("get_audio_") =>
        {
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.audio.installed,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "external audio capabilities extension is not installed",
            });
            if !status.audio.installed {
                return Ok(fallback);
            }
            let suffix = other
                .trim_start_matches("get_audio_")
                .trim_start_matches("nai_audio_")
                .trim_start_matches("audio_");
            let rpc = format!("audio.{suffix}");
            call_raw_or_fallback(registry, ExtensionPortKind::Audio, &rpc, args, fallback)
        }
        "nai_prefs_get" => {
            let fallback = serde_json::json!({});
            if status.workspace.installed {
                return call_port_result_or_fallback(
                    registry.workspace().invoke("workspace.prefs_get", args),
                    fallback,
                );
            }
            if !status.pilot.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Pilot,
                "pilot.prefs_get",
                args,
                fallback,
            )
        }
        other if other.starts_with("nai_prefs_") => {
            if status.workspace.installed {
                let fallback = serde_json::json!({
                    "ok": false,
                    "supported": false,
                    "installed": true,
                    "method": other,
                    "bundle_mode": status.bundle_mode,
                    "message": "external workspace extension is not installed",
                });
                let rpc = format!("workspace.{}", other.trim_start_matches("nai_"));
                return call_port_result_or_fallback(
                    registry.workspace().invoke(&rpc, args),
                    fallback,
                );
            }
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.pilot.installed,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "external workspace extension is not installed",
            });
            if !status.pilot.installed {
                return Ok(fallback);
            }
            let rpc = format!("pilot.{}", other.trim_start_matches("nai_"));
            call_raw_or_fallback(registry, ExtensionPortKind::Pilot, &rpc, args, fallback)
        }
        other if is_local_ai_method(other) => {
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.local_ai.installed,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "external local_ai extension is not installed",
            });
            if !status.local_ai.installed {
                return Ok(fallback);
            }
            let rpc = map_local_ai_rpc_method(other);
            call_port_result_or_fallback(registry.local_ai().invoke(&rpc, args), fallback)
        }
        other if is_media_method(other) => {
            if other == "nai_media_session_query" && !status.media.installed {
                let cached = crate::server::http::get_cached_player_state();
                if cached.get("active").and_then(Value::as_bool) == Some(true) {
                    return Ok(cached);
                }
            }
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.media.installed,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "external media extension is not installed",
            });
            if !status.media.installed {
                return Ok(fallback);
            }
            let rpc = map_media_rpc_method(other);
            let res = call_port_result_or_fallback(registry.media().invoke(&rpc, args), fallback)?;
            if other == "nai_media_session_query" && res.get("active").and_then(Value::as_bool) != Some(true) {
                let cached = crate::server::http::get_cached_player_state();
                if cached.get("active").and_then(Value::as_bool) == Some(true) {
                    return Ok(cached);
                }
            }
            Ok(res)
        }
        other if is_workspace_method(other) => {
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.workspace.installed,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "external workspace extension is not installed",
            });
            if !status.workspace.installed {
                return Ok(fallback);
            }
            let rpc = map_workspace_rpc_method(other);
            call_port_result_or_fallback(registry.workspace().invoke(&rpc, args), fallback)
        }
        "get_predictive_dock_profiles" => {
            let fallback = serde_json::json!([]);
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.get_predictive_dock_profiles",
                args,
                fallback,
            )
        }
        "get_predictive_dock_model_status" => {
            let fallback = serde_json::json!({
                "installed": status.vanguard.installed,
                "mode": status.vanguard.mode,
                "activeModel": status.vanguard.id.clone().unwrap_or_else(|| "none".to_owned()),
                "activeId": status.vanguard.id.clone().unwrap_or_else(|| "none".to_owned()),
                "status": if status.vanguard.installed { "ready" } else { "unavailable" },
                "version": status.vanguard.version,
                "models": [],
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.get_predictive_dock_model_status",
                args,
                fallback,
            )
        }
        "get_predictive_dock_training_environment" => {
            let fallback = serde_json::json!({
                "available": status.vanguard.installed,
                "backend": status.vanguard.transport,
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.get_predictive_dock_training_environment",
                args,
                fallback,
            )
        }
        "train_predictive_dock_model" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.vanguard.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.train_model",
                args,
                fallback,
            )
        }
        "promote_predictive_dock_model" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.vanguard.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.promote_model",
                args,
                fallback,
            )
        }
        "rollback_predictive_dock_model" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.vanguard.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.rollback_model",
                args,
                fallback,
            )
        }
        "set_predictive_dock_local_variant" => {
            let fallback = serde_json::json!({
                "ok": false,
                "installed": status.vanguard.installed,
                "bundleMode": status.bundle_mode,
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Vanguard,
                "vanguard.set_local_variant",
                args,
                fallback,
            )
        }
        other if other.starts_with("get_predictive_dock_")
            || other.contains("predictive_dock")
            || other.starts_with("get_focus_prediction")
            || other.starts_with("set_focus_prediction") =>
        {
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": status.vanguard.installed,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "optional external focus predictor extension is not installed",
            });
            if !status.vanguard.installed {
                return Ok(fallback);
            }
            let rpc = format!("vanguard.{other}");
            call_raw_or_fallback(registry, ExtensionPortKind::Vanguard, &rpc, args, fallback)
        }

        "nai_account_snapshot" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let snap = crate::session::infrastructure::maybe_redact_account_snapshot(
                crate::session::application::SessionManager::get_account_snapshot(),
            );
            serialize_abi(snap, "NaiAccountSnapshot")
        }
        "nai_account_login" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let switch_account = args
                .get("switchAccount")
                .or_else(|| args.get("switch_account"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mode = str_field(&args, &["mode"]).map(str::to_owned);
            crate::session::application::SessionManager::login_with_options(switch_account, mode)
                .map_err(|err| ProtocolError::Internal {
                    message: err.to_string(),
                })?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "nai_account_logout" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let snap = run_session_future_blocking(
                crate::session::application::SessionManager::logout(),
            )?;
            let redacted = crate::session::infrastructure::maybe_redact_account_snapshot(snap);
            serialize_abi(redacted, "NaiAccountSnapshot")
        }
        "nai_account_refresh" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let snap = run_session_future_blocking(
                crate::session::application::SessionManager::refresh_account(),
            )?;
            let redacted = crate::session::infrastructure::maybe_redact_account_snapshot(snap);
            serialize_abi(redacted, "NaiAccountSnapshot")
        }
        "nai_account_open_url" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let path = str_field(&args, &["path"]).unwrap_or("/account/").to_owned();
            crate::session::application::SessionManager::open_url(path).map_err(|err| {
                ProtocolError::Internal {
                    message: err.to_string(),
                }
            })?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "nai_compute_api" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let method = str_field(&args, &["method"]).unwrap_or("GET").to_owned();
            let path = str_field(&args, &["path"]).unwrap_or("").to_owned();
            let body = args.get("body").cloned().filter(|v| !v.is_null());
            run_session_future_blocking(
                crate::session::application::SessionManager::compute_api(method, path, body),
            )
        }
        "nai_merchant_disclosure" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let mode = str_field(&args, &["mode"]).map(str::to_owned);
            run_session_future_blocking(
                crate::session::application::SessionManager::merchant_disclosure(mode),
            )
        }
        "nai_commercial_config" => {
            crate::session::infrastructure::ensure_session_events_registered();
            let mode = str_field(&args, &["mode"]).map(str::to_owned);
            run_session_future_blocking(
                crate::session::application::SessionManager::commercial_config(mode),
            )
        }
        "nai_license_device_status" => {
            let fallback = serde_json::json!({
                "installed": status.updater.installed,
                "hardwareBackedTpm": false,
                "status": "unavailable",
                "bundleMode": status.bundle_mode,
            });
            if !status.updater.installed {
                return Ok(fallback);
            }
            call_raw_or_fallback(
                registry,
                ExtensionPortKind::Updater,
                "license.device_status",
                args,
                fallback,
            )
        }

        other if other.starts_with("nai_") => {
            let fallback = serde_json::json!({
                "ok": false,
                "supported": false,
                "installed": false,
                "method": other,
                "bundle_mode": status.bundle_mode,
                "message": "optional external extension is not installed",
            });
            Ok(fallback)
        }

        other => Err(ProtocolError::UnsupportedCapability {
            node_id: "local".to_owned(),
            capability: format!("extension.method:{other}"),
        }),
    }
}

fn build_provisioning_status_from_plan(plan: &Value) -> Value {
    let items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ready_count = plan
        .get("readyCount")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| {
            items
                .iter()
                .filter(|item| item.get("status").and_then(Value::as_str) == Some("ready"))
                .count() as u64
        });
    let total_count = items.len() as u64;
    let manifest_version = plan
        .get("manifestVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let app_version = env!("CARGO_PKG_VERSION");

    let mut components = Vec::with_capacity(items.len());
    let mut capabilities = serde_json::Map::new();
    let mut pending = Vec::new();
    for item in &items {
        let id = item.get("id").and_then(Value::as_str).unwrap_or("");
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("not-installed");
        let reason = item.get("reason").and_then(Value::as_str).unwrap_or("");
        let action = item.get("action").and_then(Value::as_str).unwrap_or("skip");
        let capability = item.get("capability").and_then(Value::as_str).unwrap_or("");
        let phase = item.get("phase").and_then(Value::as_str).unwrap_or("core");
        if matches!(action, "install" | "upgrade" | "repair" | "record") && !id.is_empty() {
            pending.push(Value::String(id.to_owned()));
        }
        if !capability.is_empty() {
            capabilities.insert(
                capability.to_owned(),
                serde_json::json!({
                    "status": status,
                    "reason": reason,
                }),
            );
        }
        components.push(serde_json::json!({
            "id": id,
            "revision": item.get("revision").and_then(Value::as_u64).unwrap_or(1),
            "title": item.get("title").and_then(Value::as_str).unwrap_or(id),
            "description": reason,
            "kind": item.get("kind").and_then(Value::as_str).unwrap_or("recommended"),
            "capability": capability,
            "phase": phase,
            "platforms": ["windows"],
            "dependsOn": item.get("dependsOn").cloned().unwrap_or_else(|| serde_json::json!([])),
            "sizeBytes": item.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0),
            "applyType": action,
            "manual": action == "manual",
            "status": status,
            "detail": if status == "ready" { "" } else { reason },
            "ui": { "group": phase },
        }));
    }

    serde_json::json!({
        "manifestVersion": manifest_version,
        "appVersion": app_version,
        "running": false,
        "rebootRequired": false,
        "progress": {
            "running": false,
            "component": "",
            "title": "",
            "phase": "",
            "downloaded_bytes": 0,
            "total_bytes": 0,
            "ready": ready_count,
            "total": total_count,
            "error": "",
            "started_at_unix_ms": 0,
            "finished_at_unix_ms": 0,
        },
        "components": components,
        "capabilities": Value::Object(capabilities),
        "pending": pending,
        "choices": {},
        "logs": [],
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use nai_desk_abi::node::HlcStamp;
    use nai_desk_abi::services::{
        PackageUpdateInfo, PilotTurnResponse, PredictedSurface, PredictionBatch, StoreAppEntry,
        StoreInstallResult, UpdateApplyReceipt,
    };

    use super::*;
    use crate::bridge::{
        ExtensionIpcTransport, NullExtensionBundle, ProcessProxyExtensionBundle,
    };

    struct MockExtTransport {
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl MockExtTransport {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl ExtensionIpcTransport for MockExtTransport {
        fn transport_kind(&self) -> &'static str {
            "mock_ext"
        }

        fn target_label(&self) -> String {
            "mock://ext".to_owned()
        }

        fn call(&self, method: &str, params: Value) -> AbiResult<Value> {
            self.calls
                .lock()
                .expect("lock calls")
                .push((method.to_owned(), params.clone()));

            let out = match method {
                "vanguard.predict_next" => serde_json::to_value(PredictionBatch {
                    predictions: vec![PredictedSurface {
                        surface_id: SurfaceId::new("0x100"),
                        node_id: NodeId::local(),
                        app_id: "code.exe".to_owned(),
                        score: 0.88,
                        rank: 1,
                        reason: "predictor-v2".to_owned(),
                    }],
                    hlc: HlcStamp::new(5_000, 1, "local"),
                    model_version: "predictor-v2".to_owned(),
                })
                .unwrap(),
                "vanguard.get_focus_prediction" => serde_json::json!({
                    "highlightedAppId": "code.exe",
                    "highlightStrength": 0.88,
                    "warmedUp": true,
                    "model_version": "predictor-v2",
                }),
                "vanguard.get_diagnostics" => serde_json::json!({
                    "installed": true,
                    "activeModelVersion": "predictor-v2",
                    "shadowStatus": "active",
                }),
                "vanguard.get_predictive_dock_model_status" => serde_json::json!({
                    "installed": true,
                    "status": "ready",
                }),
                "vanguard.train_model"
                | "vanguard.promote_model"
                | "vanguard.rollback_model"
                | "vanguard.set_local_variant" => serde_json::json!({
                    "ok": true,
                    "method": method,
                }),
                "store.search_catalog" => serde_json::to_value(vec![StoreAppEntry {
                    id: "freecad".to_owned(),
                    name: "FreeCAD".to_owned(),
                    version: "1.0.0".to_owned(),
                    category: "cad".to_owned(),
                    agentic: true,
                    installed: false,
                }])
                .unwrap(),
                "store.catalog" => serde_json::json!([{ "id": "freecad", "name": "FreeCAD" }]),
                "store.catalog_entry" | "store.app_status" => serde_json::json!({
                    "id": params["app_id"].as_str().or_else(|| params["id"].as_str()).unwrap_or("freecad"),
                    "installed": true,
                    "method": method,
                }),
                "store.install_app" => serde_json::to_value(StoreInstallResult {
                    app_id: "freecad".to_owned(),
                    version: "1.0.0".to_owned(),
                    installed: true,
                    message: Some("ok".to_owned()),
                })
                .unwrap(),
                "store.reconcile" => serde_json::json!({
                    "appId": params["app_id"].as_str().unwrap_or(""),
                    "installed": true,
                    "phases": ["discover", "solve"],
                }),
                "store.mcp_servers" => serde_json::json!([{ "appId": "freecad" }]),
                "store.update"
                | "store.uninstall"
                | "store.launch"
                | "store.remember_launch"
                | "store.remember_native_launch"
                | "store.detection_snapshot"
                | "store.jobs"
                | "store.cancel"
                | "store.capsules"
                | "store.lane_status"
                | "store.agentic_detail"
                | "store.agentic_handoff"
                | "store.agentic_instance"
                | "store.agentic_mcp_start"
                | "store.agentic_overview"
                | "store.agentic_provision"
                | "store.agentic_queue_cancel"
                | "store.agentic_queue_enqueue"
                | "store.agentic_queue_list"
                | "store.agentic_update_all"
                | "store.update_all" => serde_json::json!({
                    "port": "store",
                    "method": method,
                    "params": params,
                }),
                "updater.check_updates" => serde_json::to_value(vec![PackageUpdateInfo {
                    package_id: "dock".to_owned(),
                    current_version: "2.8.260".to_owned(),
                    available_version: "2.8.261".to_owned(),
                    delta_bytes: Some(2048),
                    sha256: "deadbeef".to_owned(),
                }])
                .unwrap(),
                "updater.packages_status" => serde_json::json!([{
                    "package_id": "dock",
                    "installed_version": "2.8.261",
                }]),
                "updater.apply_update" => serde_json::to_value(UpdateApplyReceipt {
                    package_id: params["package_id"].as_str().unwrap_or("dock").to_owned(),
                    installed_version: "2.8.261".to_owned(),
                    hot_reloaded: true,
                })
                .unwrap(),
                "updater.rollback" => serde_json::json!({
                    "packageId": params["package_id"].as_str().unwrap_or(""),
                    "rolledBack": true,
                }),
                "updater.set_index_url"
                | "updater.overview"
                | "updater.postpone"
                | "updater.resume" => serde_json::json!({
                    "ok": true,
                    "port": "updater",
                    "method": method,
                    "params": params,
                }),
                "pilot.run_turn" => serde_json::to_value(PilotTurnResponse {
                    thread_id: params["thread_id"].as_str().unwrap_or("").to_owned(),
                    run_id: "r-1".to_owned(),
                    reply: "done".to_owned(),
                    invoked_tools: vec![],
                })
                .unwrap(),
                "pilot.cancel_run" => Value::Bool(true),
                "pilot.suggest"
                | "pilot.capability_matrix"
                | "pilot.agent_capabilities"
                | "pilot.agent_set_enabled"
                | "pilot.agent_state"
                | "pilot.agent_submit"
                | "pilot.backend_probe"
                | "pilot.set_backend"
                | "pilot.cloud_ask_stream"
                | "pilot.skills_list"
                | "pilot.transcribe"
                | "pilot.session_ack"
                | "pilot.session_attach"
                | "pilot.session_bind"
                | "pilot.session_detach"
                | "pilot.session_list"
                | "pilot.session_open" => serde_json::json!({
                    "port": "pilot",
                    "method": method,
                    "params": params,
                }),
                "pilot.prefs_get" => serde_json::json!({ "npilot": { "enabled": true } }),
                "pilot.prefs_set" => serde_json::json!({ "ok": true }),
                "audio.list_profiles" => serde_json::json!([{ "id": "rme-ucx2", "pinned": true }]),
                "audio.rme_status" => serde_json::json!({ "connected": true, "sampleRate": 96000 }),
                "audio.spatial_formats" => serde_json::json!({ "formats": ["WindowsSonic"] }),
                "audio.endpoint_processing" => serde_json::json!({ "bypassed": false }),
                "audio.vendor_info" => serde_json::json!({ "vendor": "RME" }),
                "audio.toggle_pin" => serde_json::json!({ "hardwareId": "rme-ucx2", "pinned": false }),
                "audio.vendor_app_info"
                | "audio.launch_vendor_app"
                | "audio.rme_command"
                | "audio.set_effect"
                | "audio.set_enhancements"
                | "audio.set_spatial_format" => serde_json::json!({
                    "port": "audio",
                    "method": method,
                }),
                other
                    if other == "media.models"
                        || other.starts_with("local_ai.")
                        || other.starts_with("lusi.")
                        || other.starts_with("widgets.")
                        || other.starts_with("stt.")
                        || other.starts_with("vision.")
                        || other.starts_with("tts.")
                        || other.starts_with("dictation.")
                        || other.starts_with("kelvin.")
                        || other.starts_with("web_search.")
                        || other.starts_with("semantic.")
                        || other.starts_with("hardware.")
                        || other.starts_with("voice_pe.")
                        || other.starts_with("combos.")
                        || other.starts_with("runtime.") =>
                {
                    serde_json::json!({
                        "port": "local_ai",
                        "method": other,
                        "params": params,
                    })
                }
                other
                    if other.starts_with("media.")
                        || other.starts_with("cast.")
                        || other.starts_with("youtube.")
                        || other.starts_with("shorts.")
                        || other.starts_with("demucs.")
                        || other.starts_with("ffmpeg.")
                        || other.starts_with("media_session.")
                        || other.starts_with("media_pip.")
                        || other.starts_with("theselfie.") =>
                {
                    serde_json::json!({
                        "port": "media",
                        "method": other,
                        "params": params,
                    })
                }
                other if other.starts_with("workspace.") => serde_json::json!({
                    "port": "workspace",
                    "method": other,
                    "params": params,
                }),
                other => {
                    return Err(ProtocolError::Transport {
                        message: format!("method not found: {other}"),
                    });
                }
            };
            Ok(out)
        }
    }

    #[test]
    fn extension_invoke_gracefully_falls_back_under_null_bundle() {
        let registry = NaiExtensionRegistry::from_factory(&NullExtensionBundle);

        let pred = dispatch_extension_invoke(&registry, "get_focus_prediction", None)
            .expect("get_focus_prediction fallback");
        assert_eq!(pred["predictions"], serde_json::json!([]));
        assert_eq!(pred["model_version"], "none");
        assert_eq!(pred["warmedUp"], false);

        let diag = dispatch_extension_invoke(&registry, "get_focus_prediction_diagnostics", None)
            .expect("get_focus_prediction_diagnostics fallback");
        assert_eq!(diag["installed"], false);
        assert_eq!(diag["shadowStatus"], "uninstalled");

        let apps = dispatch_extension_invoke(&registry, "nai_apps", None)
            .expect("nai_apps fallback");
        assert_eq!(apps, serde_json::json!([]));

        let reconcile = dispatch_extension_invoke(
            &registry,
            "nai_reconcile",
            Some(serde_json::json!({ "app_id": "freecad" })),
        )
        .expect("nai_reconcile fallback");
        assert_eq!(reconcile["installed"], false);

        let pkgs = dispatch_extension_invoke(&registry, "nai_packages_list", None)
            .expect("nai_packages_list fallback");
        assert_eq!(pkgs, serde_json::json!([]));

        let telem = dispatch_extension_invoke(&registry, "nai_telemetry", None)
            .expect("nai_telemetry fallback");
        assert_eq!(telem["extensions"]["bundleMode"], "null");
        assert_eq!(telem["extensions"]["extensionPackInstalled"], false);

        let pilot = dispatch_extension_invoke(
            &registry,
            "pilot.run_turn",
            Some(serde_json::json!({ "thread_id": "t-9", "prompt": "hi" })),
        )
        .expect("pilot.run_turn graceful fallback");
        assert_eq!(pilot["installed"], false);

        let ai_req = dispatch_extension_invoke(
            &registry,
            "nai_ai_request",
            Some(serde_json::json!({ "thread_id": "t-9", "prompt": "hi" })),
        )
        .expect("nai_ai_request fallback");
        assert_eq!(ai_req["installed"], false);

        let audio = dispatch_extension_invoke(&registry, "nai_audio_profiles", None)
            .expect("nai_audio_profiles fallback");
        assert_eq!(audio, serde_json::json!([]));

        let prefs = dispatch_extension_invoke(&registry, "nai_prefs_get", None)
            .expect("nai_prefs_get fallback");
        assert_eq!(prefs, serde_json::json!({}));

        let pd_profiles = dispatch_extension_invoke(&registry, "get_predictive_dock_profiles", None)
            .expect("predictive_dock fallback");
        assert_eq!(pd_profiles, serde_json::json!([]));

        for matrix_method in ["nai_npilot_capability_matrix", "pilot.capability_matrix"] {
            let cap_matrix = dispatch_extension_invoke(&registry, matrix_method, None)
                .expect("capability_matrix fallback");
            assert_eq!(cap_matrix["chat"], true, "method={matrix_method}");
            assert_eq!(cap_matrix["vision"], false, "method={matrix_method}");
            assert_eq!(cap_matrix["ocr"], true, "method={matrix_method}");
            assert_eq!(
                cap_matrix["agentic_action"]["available"],
                false,
                "method={matrix_method}"
            );
            assert_eq!(
                cap_matrix["agentic_action"]["state"],
                "disabled",
                "method={matrix_method}"
            );
            assert_eq!(
                cap_matrix["full_app_context"]["state"],
                "unavailable",
                "method={matrix_method}"
            );
        }

        let widget_snap = dispatch_extension_invoke(
            &registry,
            "nai_lattice_widget_snapshot",
            Some(serde_json::json!({ "ids": ["hardware.cpu"] })),
        )
        .expect("nai_lattice_widget_snapshot");
        assert_eq!(widget_snap["schema"], "nai.widgets.snapshot.v1");
        assert!(widget_snap["widgets"].is_array());

        let widget_cat = dispatch_extension_invoke(&registry, "nai_lattice_widget_catalog", None)
            .expect("nai_lattice_widget_catalog");
        assert_eq!(widget_cat["schema"], "nai.widgets.catalog.v1");
        assert!(widget_cat["widgets"].is_array());

        for local_ai_method in [
            "local_ai.models",
            "nai_lusi_readiness",
            "nai_vision_models",
            "nai_tts_speak",
            "nai_dictation_target",
            "nai_kelvin_status",
            "nai_web_search",
            "nai_local_search",
            "nai_hardware_profile",
            "nai_model_server_models",
            "nai_lusi_widgets_state",
            "nai_stt_live_status",
            "nai_tts_dsp_get",
            "nai_voice_pe_visualizer",
            "nai_combos_list",
            "nai_runtime_services",
            "nai_media_models",
        ] {
            let res = dispatch_extension_invoke(&registry, local_ai_method, None)
                .expect("local_ai fallback");
            assert_eq!(res["installed"], false, "method={local_ai_method}");
        }

        for media_method in [
            "media.status",
            "nai_cast_status",
            "nai_youtube_playlists",
            "nai_shorts_queue",
            "nai_demucs_separate",
            "nai_ffmpeg_probe",
            "nai_media_session_query",
            "nai_pip_query",
            "nai_theselfie_state",
            "get_ffmpeg",
            "get_demucs",
        ] {
            let res = dispatch_extension_invoke(&registry, media_method, None)
                .expect("media fallback");
            assert_eq!(res["installed"], false, "method={media_method}");
        }

        for workspace_method in [
            "workspace.list",
            "nai_activities",
            "nai_pins_resolve",
            "nai_pwa_status",
            "nai_files_dialogs_sync",
            "nai_social_timeline",
            "nai_club_status",
            "nai_agents",
            "nai_prefs_set",
            "nai_npilot_state",
            "nai_graph",
            "nai_toggle_pin",
        ] {
            let res = dispatch_extension_invoke(&registry, workspace_method, None)
                .expect("workspace fallback");
            assert_eq!(res["installed"], false, "method={workspace_method}");
        }
    }

    #[test]
    fn extension_invoke_routes_canonical_and_optional_methods_to_active_bundle() {
        let tx = Arc::new(MockExtTransport::new());
        let bundle = ProcessProxyExtensionBundle::from_transports_with_audio(
            Some(tx.clone()),
            Some(tx.clone()),
            Some(tx.clone()),
            Some(tx.clone()),
            Some(tx.clone()),
        );
        let registry = NaiExtensionRegistry::from_factory(&bundle);

        let pred = dispatch_extension_invoke(&registry, "get_focus_prediction", None)
            .expect("get_focus_prediction via vanguard");
        assert_eq!(pred["highlightedAppId"], "code.exe");
        assert_eq!(pred["warmedUp"], true);

        let diag = dispatch_extension_invoke(&registry, "get_focus_prediction_diagnostics", None)
            .expect("get_focus_prediction_diagnostics via vanguard");
        assert_eq!(diag["installed"], true);
        assert_eq!(diag["activeModelVersion"], "predictor-v2");

        let pd_status = dispatch_extension_invoke(&registry, "get_predictive_dock_model_status", None)
            .expect("get_predictive_dock_model_status via vanguard");
        assert_eq!(pd_status["installed"], true);
        assert_eq!(pd_status["status"], "ready");

        let apps = dispatch_extension_invoke(
            &registry,
            "nai_apps",
            Some(serde_json::json!({ "query": "cad" })),
        )
        .expect("nai_apps via store");
        assert_eq!(apps[0]["id"], "freecad");

        let reconcile = dispatch_extension_invoke(
            &registry,
            "nai_reconcile",
            Some(serde_json::json!({ "app_id": "freecad" })),
        )
        .expect("nai_reconcile via store");
        assert_eq!(reconcile["installed"], true);

        let pkgs = dispatch_extension_invoke(&registry, "nai_packages_list", None)
            .expect("nai_packages_list via updater");
        assert_eq!(pkgs[0]["package_id"], "dock");

        let pkgs_check = dispatch_extension_invoke(&registry, "nai_packages_check", None)
            .expect("nai_packages_check via updater");
        assert_eq!(pkgs_check[0]["package_id"], "dock");

        let pkgs_overview = dispatch_extension_invoke(&registry, "nai_packages_overview", None)
            .expect("nai_packages_overview via updater");
        assert_eq!(pkgs_overview["method"], "updater.overview");

        let rollback = dispatch_extension_invoke(
            &registry,
            "nai_packages_rollback",
            Some(serde_json::json!({ "package_id": "dock" })),
        )
        .expect("nai_packages_rollback via updater");
        assert_eq!(rollback["rolledBack"], true);

        let pilot = dispatch_extension_invoke(
            &registry,
            "pilot.run_turn",
            Some(serde_json::json!({ "thread_id": "t-1", "prompt": "ping" })),
        )
        .expect("pilot.run_turn via pilot");
        assert_eq!(pilot["run_id"], "r-1");

        let pilot_ask = dispatch_extension_invoke(
            &registry,
            "nai_npilot_ask",
            Some(serde_json::json!({ "thread_id": "t-1", "prompt": "ping" })),
        )
        .expect("nai_npilot_ask via pilot");
        assert_eq!(pilot_ask["run_id"], "r-1");

        let pilot_suggest = dispatch_extension_invoke(&registry, "nai_npilot_suggest", None)
            .expect("nai_npilot_suggest via pilot");
        assert_eq!(pilot_suggest["method"], "pilot.suggest");

        let pilot_caps =
            dispatch_extension_invoke(&registry, "nai_npilot_capability_matrix", None)
                .expect("nai_npilot_capability_matrix via pilot");
        assert_eq!(pilot_caps["method"], "pilot.capability_matrix");

        let audio = dispatch_extension_invoke(&registry, "get_audio_hardware_profiles", None)
            .expect("get_audio_hardware_profiles via audio");
        assert_eq!(audio[0]["id"], "rme-ucx2");

        let vendor_app = dispatch_extension_invoke(&registry, "get_audio_vendor_app_info", None)
            .expect("get_audio_vendor_app_info via audio");
        assert_eq!(vendor_app["method"], "audio.vendor_app_info");

        let audio_fx = dispatch_extension_invoke(&registry, "audio_set_effect", None)
            .expect("audio_set_effect via audio");
        assert_eq!(audio_fx["method"], "audio.set_effect");

        let train_pd = dispatch_extension_invoke(&registry, "train_predictive_dock_model", None)
            .expect("train_predictive_dock_model via vanguard");
        assert_eq!(train_pd["method"], "vanguard.train_model");

        let prefs = dispatch_extension_invoke(&registry, "nai_prefs_get", None)
            .expect("nai_prefs_get via pilot");
        assert_eq!(prefs["npilot"]["enabled"], true);

        let err = dispatch_extension_invoke(&registry, "unknown.method", None)
            .expect_err("unknown non-UI method rejected");
        assert!(matches!(err, ProtocolError::UnsupportedCapability { .. }));
    }

    #[test]
    fn extension_invoke_routes_local_ai_media_and_workspace_ports() {
        let store_tx = Arc::new(MockExtTransport::new());
        let local_ai_tx = Arc::new(MockExtTransport::new());
        let media_tx = Arc::new(MockExtTransport::new());
        let workspace_tx = Arc::new(MockExtTransport::new());

        let bundle = ProcessProxyExtensionBundle::from_all_transports(
            None,
            Some(store_tx.clone()),
            None,
            None,
            None,
            Some(local_ai_tx.clone()),
            Some(media_tx.clone()),
            Some(workspace_tx.clone()),
        );
        let registry = NaiExtensionRegistry::from_factory(&bundle);

        let local_ai_cases = [
            ("local_ai.models", "local_ai.models"),
            ("nai_lusi_status", "lusi.status"),
            ("nai_lusi_readiness", "lusi.status"),
            ("nai_lusi_discover", "lusi.discover"),
            ("nai_vision_models", "vision.models"),
            ("nai_vision_analyze", "vision.analyze"),
            ("nai_vision_cancel", "vision.cancel"),
            ("nai_model_server_models", "local_ai.model_server_models"),
            ("nai_model_api_key_status", "local_ai.api_key_status"),
            ("nai_model_api_key_set", "local_ai.api_key_set"),
            ("nai_ai_request", "local_ai.request"),
            ("nai_tts_speak", "tts.speak"),
            ("nai_dictation_start", "dictation.start"),
            ("nai_dictation_stop", "dictation.stop"),
            ("nai_kelvin_status", "kelvin.status"),
            ("nai_kelvin_pair", "kelvin.pair"),
            ("nai_kelvin_unpair", "kelvin.unpair"),
            ("nai_web_search", "web_search.query"),
            ("nai_local_search", "semantic.search"),
            ("nai_local_index", "semantic.local_index"),
            ("nai_local_score", "semantic.local_score"),
            ("nai_hardware_inventory", "hardware.inventory"),
            ("nai_hardware_profiles", "hardware.inventory"),
            ("nai_voice_pe_status", "local_ai.voice_pe_status"),
            ("nai_voice_pe_discover", "local_ai.voice_pe_discover"),
            ("nai_voice_pe_configure", "local_ai.voice_pe_configure"),
            ("nai_voice_pe_action", "local_ai.voice_pe_action"),
            ("nai_voice_pe_forget", "local_ai.voice_pe_forget"),
            ("nai_voice_pe_track", "local_ai.voice_pe_track"),
            ("nai_voice_pe_affiliate_link", "local_ai.voice_pe_affiliate_link"),
            ("nai_lusi_widgets_state", "widgets.state"),
            ("nai_lusi_widgets_tts", "widgets.tts_by_id"),
            ("nai_stt_live_status", "stt.live_status"),
            ("nai_stt_live_start", "stt.live_start"),
            ("nai_stt_live_push", "stt.live_push"),
            ("nai_stt_live_stop", "stt.live_stop"),
            ("nai_tts_speech_timestamps", "tts.speech_with_timestamps"),
            ("nai_tts_dsp_get", "tts.dsp_get"),
            ("nai_tts_dsp_set", "tts.dsp_set"),
            ("nai_voice_pe_visualizer", "voice_pe.visualizer"),
            ("nai_voice_pe_modes_get", "voice_pe.modes_get"),
            ("nai_voice_pe_modes_set", "voice_pe.modes_set"),
            ("nai_voice_pe_led_effects", "voice_pe.led_effects"),
            ("nai_voice_pe_led_set", "voice_pe.led_set"),
            ("nai_voice_pe_barge_in", "voice_pe.barge_in"),
            ("nai_voice_pe_diagnostics", "voice_pe.diagnostics"),
            ("nai_voice_pe_logs", "voice_pe.logs"),
            ("nai_voice_pe_device_config", "voice_pe.device_config"),
            ("nai_combos_list", "combos.list"),
            ("nai_combos_catalog", "combos.catalog"),
            ("nai_combos_save", "combos.save"),
            ("nai_combos_resolve", "combos.resolve"),
            ("nai_combos_run", "combos.run"),
            ("nai_combos_speech", "combos.speech"),
            ("nai_combos_speech_cancel", "combos.speech_cancel"),
            ("nai_runtime_services", "runtime.services"),
            ("nai_runtime_service_action", "runtime.service_action"),
            ("nai_runtime_rescan", "runtime.rescan"),
            ("nai_media_models", "media.models"),
        ];
        for (input, expected_rpc) in local_ai_cases {
            let res = dispatch_extension_invoke(&registry, input, None).expect("local_ai dispatch");
            assert_eq!(res["port"], "local_ai", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        let media_cases = [
            ("media.status", "cast.status"),
            ("media.cast_status", "media.cast_status"),
            ("nai_cast_status", "cast.status"),
            ("nai_cast_capabilities", "cast.capabilities"),
            ("nai_cast_devices", "cast.devices"),
            ("nai_cast_play", "cast.play"),
            ("nai_cast_pause", "cast.pause"),
            ("nai_cast_stop", "cast.stop"),
            ("nai_cast_volume", "cast.volume"),
            ("nai_cast_disconnect", "cast.disconnect"),
            ("nai_cast_session", "cast.session"),
            ("nai_cast_events", "cast.events"),
            ("nai_cast_reconnect", "cast.reconnect"),
            ("nai_cast_install_direct", "cast.install_direct"),
            ("nai_cast_start_experimental", "cast.start_experimental"),
            ("nai_youtube_playlists", "youtube.playlists"),
            ("nai_youtube_shelf", "youtube.shelf"),
            ("nai_youtube_resolve", "youtube.resolve"),
            ("nai_youtube_oauth_status", "youtube.oauth_status"),
            ("nai_shorts_queue", "shorts.queue"),
            ("nai_demucs_separate", "demucs.separate"),
            ("get_demucs", "demucs.status"),
            ("nai_ffmpeg_probe", "ffmpeg.probe"),
            ("get_ffmpeg", "ffmpeg.status"),
            ("nai_media_session_query", "media_session.query"),
            ("nai_media_session_create", "media_session.create"),
            ("nai_media_session_update_state", "media_session.update_state"),
            ("nai_media_session_set_volume", "media_session.set_volume"),
            ("nai_media_session_transfer", "media_session.transfer"),
            ("nai_media_session_close", "media_session.close"),
            ("nai_the_player_command", "media_session.the_player_command"),
            ("nai_pip_query", "media_pip.query"),
            ("nai_pip_show", "media_pip.show"),
            ("nai_pip_hide", "media_pip.hide"),
            ("nai_pip_toggle", "media_pip.toggle"),
            ("nai_pip_drag_start", "media_pip.drag_start"),
            ("nai_theselfie_status", "theselfie.status"),
        ];
        for (input, expected_rpc) in media_cases {
            let res = dispatch_extension_invoke(&registry, input, None).expect("media dispatch");
            assert_eq!(res["port"], "media", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        let workspace_cases = [
            ("workspace.list", "workspace.activities"),
            ("workspace.activities", "workspace.activities"),
            ("nai_activities", "workspace.activities"),
            ("nai_activity_set_scratchpad", "workspace.activity_set_scratchpad"),
            ("nai_pins_resolve", "workspace.pins_resolve"),
            ("nai_pwa_status", "workspace.pwa_status"),
            ("nai_files_dialogs_sync", "workspace.files_dialogs_sync"),
            ("nai_social_status", "workspace.social_status"),
            ("nai_social_timeline", "workspace.social_status"),
            ("nai_club_status", "workspace.club_status"),
            ("nai_alliance_set_preferred", "workspace.alliance_set_preferred"),
            ("nai_agents", "workspace.agents"),
            ("nai_get_drives", "workspace.drives"),
            ("nai_get_known_folders", "workspace.known_folders"),
            ("nai_telemetry", "workspace.telemetry"),
            ("nai_prefs_get", "workspace.prefs_get"),
            ("nai_prefs_set", "workspace.prefs_set"),
            ("nai_npilot_state", "workspace.npilot_state"),
            ("nai_graph", "workspace.graph"),
            ("nai_activate", "workspace.activate"),
            ("nai_open_path", "workspace.open_path"),
            ("nai_open_settings", "workspace.open_settings"),
            ("nai_onboarding_complete", "workspace.onboarding_complete"),
            ("nai_toggle_pin", "workspace.toggle_pin"),
            ("nai_unified_queue_list", "workspace.unified_queue_list"),
            ("nai_unified_queue_clear_done", "workspace.unified_queue_clear_done"),
            ("nai_infra_get_snapshot", "workspace.infra_get_snapshot"),
            ("nai_infra_ssh_ping", "workspace.infra_ssh_ping"),
        ];
        for (input, expected_rpc) in workspace_cases {
            let res =
                dispatch_extension_invoke(&registry, input, None).expect("workspace dispatch");
            assert_eq!(res["port"], "workspace", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        // Store-owned agentic & launch methods must route to Store.
        let install = dispatch_extension_invoke(
            &registry,
            "nai_agentic_install_app",
            Some(serde_json::json!({ "app_id": "freecad" })),
        )
        .expect("nai_agentic_install_app still routes to store");
        assert_eq!(install["installed"], true);

        let catalog = dispatch_extension_invoke(&registry, "nai_catalog", None)
            .expect("nai_catalog routes to store.catalog");
        assert_eq!(catalog[0]["id"], "freecad");

        let launch = dispatch_extension_invoke(&registry, "nai_launch", None)
            .expect("nai_launch routes to store.launch");
        assert_eq!(launch["method"], "store.launch");

        assert_eq!(local_ai_tx.calls.lock().unwrap().len(), local_ai_cases.len());
        assert_eq!(media_tx.calls.lock().unwrap().len(), media_cases.len());
        assert_eq!(workspace_tx.calls.lock().unwrap().len(), workspace_cases.len());
        assert_eq!(store_tx.calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn extension_invoke_maps_remaining_48_ui_commands() {
        // 1. Graceful fallback under NullExtensionBundle.
        let null_registry = NaiExtensionRegistry::from_factory(&NullExtensionBundle);
        for method in [
            "nai_agentic_detail",
            "nai_agentic_handoff",
            "nai_agentic_instance",
            "nai_agentic_mcp_start",
            "nai_agentic_overview",
            "nai_agentic_provision",
            "nai_agentic_queue_cancel",
            "nai_agentic_queue_enqueue",
            "nai_agentic_update_all",
            "nai_store_update_all",
            "nai_updates_install_component",
            "nai_updates_postpone",
            "nai_updates_resume",
            "nai_dictation_claim",
            "nai_dictation_deliver",
            "nai_dictation_release",
            "nai_lusi_quarantine_device",
            "nai_lusi_relocate_workload",
            "nai_npilot_agent_cancel",
            "nai_npilot_agent_capabilities",
            "nai_npilot_agent_set_enabled",
            "nai_npilot_agent_state",
            "nai_npilot_agent_submit",
            "nai_npilot_backend_probe",
            "nai_npilot_set_backend",
            "nai_npilot_cloud_ask_stream",
            "nai_npilot_skills_list",
            "nai_npilot_transcribe",
            "nai_npilot_session_ack",
            "nai_npilot_session_attach",
            "nai_npilot_session_bind",
            "nai_npilot_session_detach",
            "nai_npilot_session_list",
            "nai_npilot_session_open",
            "nai_club_connect",
            "nai_club_disconnect",
            "nai_club_register",
            "nai_social_compose",
            "nai_npilot_acquire_focus_lease",
            "nai_npilot_activity",
            "nai_npilot_set_activity",
            "nai_npilot_notify_commit",
            "nai_npilot_notify_editor_focus",
            "nai_npilot_proactive_pending",
            "nai_npilot_window_action",
            "nai_npilot_lattice_import_conversations",
        ] {
            let res = dispatch_extension_invoke(&null_registry, method, None)
                .expect("null fallback succeeds");
            assert_eq!(res["installed"], false, "method={method}");
        }

        let queue_list_null =
            dispatch_extension_invoke(&null_registry, "nai_agentic_queue_list", None)
                .expect("nai_agentic_queue_list null fallback");
        assert_eq!(queue_list_null, serde_json::json!([]));

        let updates_check_null =
            dispatch_extension_invoke(&null_registry, "nai_updates_check_now", None)
                .expect("nai_updates_check_now null fallback");
        assert_eq!(updates_check_null, serde_json::json!([]));

        // 2. Active routing via MockExtTransport across Store, Updater, LocalAi, Pilot, and Workspace.
        let store_tx = Arc::new(MockExtTransport::new());
        let updater_tx = Arc::new(MockExtTransport::new());
        let pilot_tx = Arc::new(MockExtTransport::new());
        let local_ai_tx = Arc::new(MockExtTransport::new());
        let workspace_tx = Arc::new(MockExtTransport::new());

        let bundle = ProcessProxyExtensionBundle::from_all_transports(
            None,
            Some(store_tx.clone()),
            Some(updater_tx.clone()),
            Some(pilot_tx.clone()),
            None,
            Some(local_ai_tx.clone()),
            None,
            Some(workspace_tx.clone()),
        );
        let registry = NaiExtensionRegistry::from_factory(&bundle);

        let store_cases = [
            ("nai_agentic_detail", "store.agentic_detail"),
            ("nai_agentic_handoff", "store.agentic_handoff"),
            ("nai_agentic_instance", "store.agentic_instance"),
            ("nai_agentic_mcp_start", "store.agentic_mcp_start"),
            ("nai_agentic_overview", "store.agentic_overview"),
            ("nai_agentic_provision", "store.agentic_provision"),
            ("nai_agentic_queue_cancel", "store.agentic_queue_cancel"),
            ("nai_agentic_queue_enqueue", "store.agentic_queue_enqueue"),
            ("nai_agentic_queue_list", "store.agentic_queue_list"),
            ("nai_agentic_update_all", "store.agentic_update_all"),
            ("nai_store_update_all", "store.update_all"),
        ];
        for (input, expected_rpc) in store_cases {
            let res = dispatch_extension_invoke(&registry, input, None).expect("store dispatch");
            assert_eq!(res["port"], "store", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        let check_now = dispatch_extension_invoke(&registry, "nai_updates_check_now", None)
            .expect("nai_updates_check_now via updater");
        assert_eq!(check_now[0]["package_id"], "dock");

        let install_comp = dispatch_extension_invoke(
            &registry,
            "nai_updates_install_component",
            Some(serde_json::json!({ "package_id": "npilot" })),
        )
        .expect("nai_updates_install_component via updater");
        assert_eq!(install_comp["package_id"], "npilot");
        assert_eq!(install_comp["hot_reloaded"], true);

        let postpone = dispatch_extension_invoke(
            &registry,
            "nai_updates_postpone",
            Some(serde_json::json!({ "hours": 4 })),
        )
        .expect("nai_updates_postpone via updater");
        assert_eq!(postpone["port"], "updater");
        assert_eq!(postpone["method"], "updater.postpone");

        let resume = dispatch_extension_invoke(&registry, "nai_updates_resume", None)
            .expect("nai_updates_resume via updater");
        assert_eq!(resume["port"], "updater");
        assert_eq!(resume["method"], "updater.resume");

        let local_ai_cases = [
            ("nai_dictation_claim", "dictation.claim"),
            ("nai_dictation_deliver", "dictation.deliver"),
            ("nai_dictation_release", "dictation.release"),
            ("nai_lusi_quarantine_device", "lusi.quarantine_device"),
            ("nai_lusi_relocate_workload", "lusi.relocate_workload"),
        ];
        for (input, expected_rpc) in local_ai_cases {
            let res = dispatch_extension_invoke(&registry, input, None).expect("local_ai dispatch");
            assert_eq!(res["port"], "local_ai", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        let cancel = dispatch_extension_invoke(
            &registry,
            "nai_npilot_agent_cancel",
            Some(serde_json::json!({ "run_id": "run-42" })),
        )
        .expect("nai_npilot_agent_cancel via pilot");
        assert_eq!(cancel["cancelled"], true);

        let pilot_cases = [
            ("nai_npilot_agent_capabilities", "pilot.agent_capabilities"),
            ("nai_npilot_agent_set_enabled", "pilot.agent_set_enabled"),
            ("nai_npilot_agent_state", "pilot.agent_state"),
            ("nai_npilot_agent_submit", "pilot.agent_submit"),
            ("nai_npilot_backend_probe", "pilot.backend_probe"),
            ("nai_npilot_set_backend", "pilot.set_backend"),
            ("nai_npilot_cloud_ask_stream", "pilot.cloud_ask_stream"),
            ("nai_npilot_skills_list", "pilot.skills_list"),
            ("nai_npilot_transcribe", "pilot.transcribe"),
            ("nai_npilot_session_ack", "pilot.session_ack"),
            ("nai_npilot_session_attach", "pilot.session_attach"),
            ("nai_npilot_session_bind", "pilot.session_bind"),
            ("nai_npilot_session_detach", "pilot.session_detach"),
            ("nai_npilot_session_list", "pilot.session_list"),
            ("nai_npilot_session_open", "pilot.session_open"),
        ];
        for (input, expected_rpc) in pilot_cases {
            let res = dispatch_extension_invoke(&registry, input, None).expect("pilot dispatch");
            assert_eq!(res["port"], "pilot", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        let workspace_cases = [
            ("nai_club_connect", "workspace.club_connect"),
            ("nai_club_disconnect", "workspace.club_disconnect"),
            ("nai_club_register", "workspace.club_register"),
            ("nai_social_compose", "workspace.social_compose"),
            (
                "nai_npilot_acquire_focus_lease",
                "workspace.npilot_acquire_focus_lease",
            ),
            (
                "nai_npilot_release_focus_lease",
                "workspace.npilot_release_focus_lease",
            ),
            ("nai_npilot_activity", "workspace.npilot_activity"),
            ("nai_npilot_set_activity", "workspace.npilot_set_activity"),
            ("nai_npilot_notify_commit", "workspace.npilot_notify_commit"),
            (
                "nai_npilot_notify_editor_focus",
                "workspace.npilot_notify_editor_focus",
            ),
            (
                "nai_npilot_proactive_pending",
                "workspace.npilot_proactive_pending",
            ),
            ("nai_npilot_window_action", "workspace.npilot_window_action"),
            (
                "nai_npilot_lattice_import_conversations",
                "workspace.npilot_lattice_import_conversations",
            ),
        ];
        for (input, expected_rpc) in workspace_cases {
            let res =
                dispatch_extension_invoke(&registry, input, None).expect("workspace dispatch");
            assert_eq!(res["port"], "workspace", "input={input}");
            assert_eq!(res["method"], expected_rpc, "input={input}");
        }

        assert_eq!(store_tx.calls.lock().unwrap().len(), store_cases.len());
        assert_eq!(updater_tx.calls.lock().unwrap().len(), 4);
        assert_eq!(local_ai_tx.calls.lock().unwrap().len(), local_ai_cases.len());
        assert_eq!(pilot_tx.calls.lock().unwrap().len(), 1 + pilot_cases.len());
        assert_eq!(
            workspace_tx.calls.lock().unwrap().len(),
            workspace_cases.len()
        );
    }

    #[test]
    fn inject_npilot_caller_context_populates_missing_hwnd_and_widget_id() {
        let injected = inject_npilot_caller_context(
            "nai_npilot_acquire_focus_lease",
            Some(serde_json::json!({ "purpose": "dock-compose", "generation": 2 })),
            Some(0x12345),
            Some("@seelen/weg"),
        )
        .expect("object");
        assert_eq!(injected["hwnd"], 0x12345);
        assert_eq!(injected["widgetId"], "@seelen/weg");
        assert_eq!(injected["purpose"], "dock-compose");

        let from_none = inject_npilot_caller_context(
            "nai_npilot_release_focus_lease",
            None,
            Some(0x54321),
            Some("@seelen/weg"),
        )
        .expect("object from none");
        assert_eq!(from_none["hwnd"], 0x54321);
        assert_eq!(from_none["widgetId"], "@seelen/weg");

        let preserved = inject_npilot_caller_context(
            "nai_npilot_window_action",
            Some(serde_json::json!({ "hwnd": 999, "widgetId": "@seelen/npilot-flyout" })),
            Some(0x12345),
            Some("@seelen/weg"),
        )
        .expect("preserved");
        assert_eq!(preserved["hwnd"], 999);
        assert_eq!(preserved["widgetId"], "@seelen/npilot-flyout");

        let untouched = inject_npilot_caller_context(
            "nai_npilot_state",
            Some(serde_json::json!({ "ok": true })),
            Some(0x12345),
            Some("@seelen/weg"),
        )
        .expect("untouched");
        assert!(untouched.get("hwnd").is_none());
    }
}
