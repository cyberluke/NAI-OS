pub mod cli;
pub mod loader;
pub mod manager;
pub mod permissions;
pub mod popups;
#[cfg(target_os = "windows")]
pub mod task_switcher;
#[cfg(target_os = "windows")]
pub mod toolbar;
#[cfg(target_os = "windows")]
pub mod wallpaper_manager;
pub mod webview;
#[cfg(target_os = "windows")]
pub mod weg;
#[cfg(target_os = "windows")]
pub mod window_manager;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use seelen_core::{
    Rect,
    handlers::SeelenEvent,
    resource::ResourceId,
    state::{
        Alignment, WidgetDebugInfo, WidgetInstanceMode, WidgetPreset, WidgetStatus,
        WidgetTriggerPayload, context_menu::ContextMenu, dialog::Dialog,
    },
    system_state::{AppBarEdge, ZOrder},
};
use tauri::{Emitter, Manager};
#[cfg(target_os = "windows")]
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos},
};

use crate::{
    app::{emit_to_webviews, get_app_handle},
    error::Result,
    platform::platform_factory,
    resources::RESOURCES,
    state::application::FULL_STATE,
    utils::{atomic_write_file, constants::SEELEN_COMMON},
    widgets::{manager::WIDGET_MANAGER, webview::WidgetWebviewLabel},
};
#[cfg(target_os = "windows")]
use crate::windows_api::{
    AppBarData, WindowsApi,
    input::{Keyboard, Mouse},
};

struct TriggerQueue<T> {
    ready: bool,
    dispatching: bool,
    pending: Option<T>,
}

impl<T> Default for TriggerQueue<T> {
    fn default() -> Self {
        Self {
            ready: false,
            dispatching: false,
            pending: None,
        }
    }
}

impl<T> TriggerQueue<T> {
    /// Records the latest readiness and optional incoming trigger under the queue lock.
    /// Returns `Some(payload)` to emit immediately (outside the lock) when the widget
    /// is ready and no prior trigger is currently mid-dispatch.
    fn submit(&mut self, ready: bool, incoming: Option<T>) -> Option<T> {
        self.ready = ready;
        if !ready || self.dispatching {
            if let Some(payload) = incoming {
                self.pending = Some(payload);
            }
            return None;
        }
        let next = incoming.or_else(|| self.pending.take());
        if next.is_some() {
            self.dispatching = true;
        }
        next
    }

    /// Pops the next queued trigger after an emission completes, or yields control
    /// back if the widget stopped being ready mid-dispatch.
    fn next(&mut self, ready: bool) -> Option<T> {
        self.ready = ready;
        if !ready {
            self.dispatching = false;
            return None;
        }
        let next = self.pending.take();
        if next.is_none() {
            self.dispatching = false;
        }
        next
    }

    fn is_idle(&self) -> bool {
        !self.dispatching && self.pending.is_none()
    }
}

static PENDING_TRIGGERS: LazyLock<Mutex<HashMap<WidgetWebviewLabel, TriggerQueue<WidgetTriggerPayload>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Serializes `WIDGET_MANAGER.is_ready` checks with `PENDING_TRIGGERS` queue
/// updates so a concurrent `Ready` transition cannot miss a trigger that was
/// just checked as not-ready, and emits all triggers outside the lock.
fn dispatch_trigger(
    label: &WidgetWebviewLabel,
    incoming: Option<WidgetTriggerPayload>,
) -> Result<bool> {
    let (ready, mut next) = {
        let mut queues = PENDING_TRIGGERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ready = WIDGET_MANAGER.is_ready(label);
        let queue = queues.entry(label.clone()).or_default();
        let next = queue.submit(ready, incoming);
        if queue.is_idle() {
            queues.remove(label);
        }
        (ready, next)
    };

    while let Some(payload) = next {
        let emit_res = emit_arbitrated_trigger(label, payload);
        next = {
            let mut queues = PENDING_TRIGGERS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let still_ready = WIDGET_MANAGER.is_ready(label);
            let queued = if let Some(queue) = queues.get_mut(label) {
                let item = queue.next(still_ready);
                if queue.is_idle() {
                    queues.remove(label);
                }
                item
            } else {
                None
            };
            queued
        };
        emit_res?;
    }

    Ok(ready)
}

fn trigger_widget_inner(
    mut payload: WidgetTriggerPayload,
    owner_hwnd: Option<isize>,
) -> Result<()> {
    let state = FULL_STATE.load();
    if !state.is_widget_enabled(&payload.id) {
        return Err("Can't trigger a disabled widget".into());
    }

    if matches!(
        payload.id.as_str(),
        "@seelen/apps-menu" | "@seelen/weg-preview" | "@seelen/weg"
    ) {
        #[cfg(target_os = "windows")]
        crate::modules::power_optimization::responsiveness::boost_interaction("widget-trigger");
    }

    let widget = RESOURCES
        .widgets
        .read_sync(&payload.id, |_, w| w.clone())
        .ok_or("Widget not found")?;

    let monitor_id = payload.monitor_id.as_ref().map(|id| id.to_string());
    let label = WidgetWebviewLabel::new(
        &payload.id,
        monitor_id.as_deref(),
        payload.instance_id.as_ref(),
    );

    match widget.instances {
        WidgetInstanceMode::Single => {}
        WidgetInstanceMode::ReplicaByMonitor => {
            if payload.monitor_id.is_none() {
                return Err("Monitor id is required for replica by monitor widgets".into());
            }
        }
        WidgetInstanceMode::Multiple => {
            let Some(instance_id) = &payload.instance_id else {
                return Err("Instance id is required for multiple instance widgets".into());
            };

            WIDGET_MANAGER.deployments.get(&payload.id, |container| {
                if !container.pods.contains_key(&label) {
                    container.create_runtime_instance(instance_id, owner_hwnd);
                }
            });
        }
    }

    #[cfg(target_os = "windows")]
    match &mut payload.desired_position {
        None => payload.desired_position = Some(Mouse::get_cursor_pos()?),
        // `i32::MIN` marks an axis as unset, so it falls back to the cursor position on
        // that axis while keeping the caller-provided value on the other.
        Some(pos) if pos.x == i32::MIN || pos.y == i32::MIN => {
            let cursor = Mouse::get_cursor_pos()?;
            if pos.x == i32::MIN {
                pos.x = cursor.x;
            }
            if pos.y == i32::MIN {
                pos.y = cursor.y;
            }
        }
        Some(_) => {}
    }

    if !dispatch_trigger(&label, Some(payload))? {
        log::trace!("Trigger postponed, because widget instance is not ready: {label}");
        WIDGET_MANAGER.deployments.get(&label.widget_id, |c| {
            c.start_webview(&label);
        });
    }
    Ok(())
}

/// Emit a `WidgetTriggered` to `label` through the popup session coordinator:
/// for exclusive system panels the coordinator first dismisses any other panel
/// currently open on the same scope (and, for a same-panel toggle, decides
/// whether to swallow the trigger so a single same-icon click cannot
/// close-then-reopen). Non-system-panel popups are emitted directly.
fn emit_arbitrated_trigger(
    label: &WidgetWebviewLabel,
    payload: WidgetTriggerPayload,
) -> Result<()> {
    use crate::widgets::popups::coordinator::Arbitration;

    // Resolve the ACTUAL native label. A pod recovered from a zombie label
    // collision lives under a retry label; emitting/looking up the canonical
    // key would make the window invisible to triggers and dismissal.
    let native_raw = WIDGET_MANAGER
        .deployments
        .get(&label.widget_id, |deployment| {
            deployment.pods.get(label, |pod| pod.native_raw_label())
        })
        .flatten()
        .unwrap_or_else(|| label.raw.clone());

    // Make sure the native outside-click observer is draining before any panel
    // can open so the very first outside click dismisses it.
    crate::widgets::popups::coordinator::ensure_pointer_observer();

    let hwnd = get_app_handle()
        .get_webview_window(&native_raw)
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as isize);

    let incoming_inst = payload
        .instance_id
        .as_ref()
        .map(|id| id.to_string());
    match crate::widgets::popups::coordinator::COORDINATOR.arbitrate_trigger(
        &label.widget_id,
        incoming_inst.as_deref(),
        &native_raw,
        hwnd,
    ) {
        Arbitration::NotOwned | Arbitration::Clear => {}
        Arbitration::Suppressed => {
            log::trace!(
                "[popup-coordinator] suppressed/toggled {}",
                label.widget_id
            );
            return Ok(());
        }
        Arbitration::Supersede(prev) => {
            crate::widgets::popups::coordinator::COORDINATOR.dismiss_panel(&prev, "superseded");
        }
    }

    get_app_handle().emit_to(native_raw.clone(), SeelenEvent::WidgetTriggered, &payload)?;

    // Native reveal fallback for NON-popup internal widgets (e.g. the settings
    // window, `preset: None` + `hidden: true`). A lazy widget's window is created
    // hidden and a JS-only show handshake is not enough: if the renderer is slow
    // or the `Widget.self.show()` is deferred behind init/ready, the native window
    // stays invisible — "settings doesn't open" while everything is technically
    // alive. Revealing the native window here guarantees a triggered settings
    // window becomes visible + focused regardless of the JS timing. Popups are
    // excluded: they drive their own pre-measure + show-outcome pipeline and a
    // native show would race their geometry gate.
    if hwnd.is_some() {
        let preset = RESOURCES
            .widgets
            .read_sync(&label.widget_id, |_, w| w.preset)
            .unwrap_or(WidgetPreset::None);
        if !matches!(
            preset,
            WidgetPreset::Desktop | WidgetPreset::Overlay | WidgetPreset::Popup
        ) && let Some(win) = get_app_handle().get_webview_window(&native_raw)
        {
            let _ = win.show();
            let _ = win.set_focus();
        }
    }
    Ok(())
}

/// Trigger a dialog from backend code (no owner webview; button events are emitted globally).
pub fn trigger_dialog_backend(dialog: Dialog) -> Result<()> {
    let mut payload = WidgetTriggerPayload::new("@seelen/dialog".into());
    payload.instance_id = Some(dialog.identifier);
    payload.align_x = Some(Alignment::Center);
    payload.align_y = Some(Alignment::Center);

    payload.add_custom_arg("dialog", serde_json::to_value(&dialog)?);

    trigger_widget_inner(payload, None)
}

pub fn show_settings() -> Result<()> {
    crate::tauri_handlers::Handlers::trigger_widget(WidgetTriggerPayload::new(
        "@seelen/settings".into(),
    ))
}

pub fn show_settings_at(route: &str) -> Result<()> {
    let mut payload = WidgetTriggerPayload::new("@seelen/settings".into());
    payload.add_custom_arg("route", route);
    crate::tauri_handlers::Handlers::trigger_widget(payload)
}

fn widget_data_dir(webview: &tauri::WebviewWindow) -> Result<PathBuf> {
    let label = WidgetWebviewLabel::try_from_raw(webview.label())?;
    let data_dir = SEELEN_COMMON.app_data_dir().join("data");

    let folder = match &*label.widget_id {
        ResourceId::Local(id) => id.trim_start_matches("@").replace("/", "-"),
        ResourceId::Remote(uuid) => uuid.to_string(),
    };

    let path = data_dir.join(folder);
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn notify_widget_statuses_change() {
    std::thread::spawn(|| {
        let mut result = Vec::new();
        WIDGET_MANAGER.deployments.for_each(|(_, deployment)| {
            deployment.pods.for_each(|(_, pod)| {
                result.push(WidgetDebugInfo {
                    label: pod.label.raw.clone(),
                    widget_id: pod.label.widget_id.to_string(),
                    monitor_id: pod.label.monitor_id.as_ref().map(|m| m.to_string()),
                    instance_id: pod.label.instance_id.map(|id| id.to_string()),
                    status: *pod.status(),
                    webview_window_id: pod.hwnd(),
                });
            });
        });
        emit_to_webviews(SeelenEvent::WidgetDebugInfoChanged, result);
    });
}

fn resolve_safe_path(base: &Path, filename: &str) -> Result<PathBuf> {
    let filename_path = PathBuf::from(filename);

    if filename_path.is_absolute() {
        return Err("Absolute paths are not allowed".into());
    }

    let joined = base.join(filename_path);
    let base_canon = base.canonicalize()?;

    let target_canon = joined.canonicalize().or_else(|_| {
        // if file does not exist, canonicalize the parent
        let parent = joined.parent().ok_or("Invalid path")?;
        let parent_canon = parent.canonicalize()?;
        Result::Ok(parent_canon.join(joined.file_name().ok_or("Invalid filename")?))
    })?;

    if !target_canon.starts_with(&base_canon) {
        return Err("Path traversal attempt detected >:(".into());
    }

    Ok(target_canon)
}

impl crate::tauri_handlers::Handlers {
    pub fn set_current_widget_status(
        webview: tauri::WebviewWindow,
        status: WidgetStatus,
    ) -> Result<()> {
        let label = WidgetWebviewLabel::try_from_raw(webview.label())?;
        if matches!(status, WidgetStatus::Ready) {
            // A reload bumps the recorder generation *before* the native
            // webview swap. A Ready invoke still in flight from the previous
            // document must not mark the new generation live — that races
            // the mount watchdog into thinking boot finished, then the
            // document dies and ping/pong fails until the dialog fires.
            let current = WIDGET_MANAGER
                .deployments
                .get(&label.widget_id, |deploy| {
                    deploy.pods.get(&label, |pod| *pod.status())
                })
                .flatten();
            let restarting = matches!(current, Some(WidgetStatus::Restarting));
            if restarting || !crate::boot::ready_belongs_to_current_document(&label.raw) {
                log::debug!("Ignoring stale Ready for {label} (status={current:?})");
                return Ok(());
            }
            // last mount-pipeline checkpoint: proves the frontend reached
            // `Widget.ready()` for the current renderer generation
            crate::boot::record_pod(&label.raw, "widget.ready.done");
        }
        WIDGET_MANAGER.set_status(&label, status);

        if matches!(status, WidgetStatus::Ready) {
            dispatch_trigger(&label, None)?;
        }
        Ok(())
    }

    /// Records a frontend bootstrap stage into the boot flight recorder.
    pub fn record_boot_stage(webview: tauri::WebviewWindow, stage: String) -> Result<()> {
        let label = WidgetWebviewLabel::try_from_raw(webview.label())?;

        // `window.location.reload()`, Vite HMR and `widgets-changed` start a
        // new document without going through `soft_restart`. Backend would
        // still think the pod is Ready and the watchdog would ping a dying
        // page until it gave up. The first bootstrap stage of the new
        // document (MainSetup records one before any await) is the signal
        // to drop back into Mounting. Bump *before* recording so the
        // stage is tagged with the new generation.
        if stage.starts_with("bootstrap.") {
            WIDGET_MANAGER.deployments.get(&label.widget_id, |deploy| {
                deploy.pods.get(&label, |pod| {
                    if matches!(pod.status(), WidgetStatus::Ready) {
                        pod.note_frontend_reload();
                    }
                });
            });
        }

        crate::boot::record_pod_frontend(&label.raw, &stage);
        Ok(())
    }

    pub fn trigger_widget(payload: WidgetTriggerPayload) -> Result<()> {
        trigger_widget_inner(payload, None)
    }

    pub fn trigger_context_menu(
        webview: tauri::WebviewWindow,
        menu: ContextMenu,
        forward_to: Option<String>,
    ) -> Result<()> {
        let owner = WidgetWebviewLabel::try_from_raw(webview.label())?;
        let owner_hwnd = webview.hwnd()?.0 as isize;

        let mut payload = WidgetTriggerPayload::new("@seelen/context-menu".into());
        payload.instance_id = Some(menu.identifier);
        payload.align_x = menu.align_x;
        payload.align_y = menu.align_y;

        // Dismissal policy of this trigger: the popup preset's focus-loss
        // auto-hide is skipped for menus whose opener owns the lifecycle
        // (dock hard gate). Default `true` keeps every other caller unchanged.
        payload.add_custom_arg(
            "hideOnFocusLoss",
            serde_json::to_value(menu.hide_on_focus_loss.unwrap_or(true))?,
        );
        payload.add_custom_arg("menu", serde_json::to_value(menu)?);
        payload.add_custom_arg("owner", serde_json::to_value(&owner.raw)?);
        payload.add_custom_arg(
            "forwardTo",
            serde_json::to_value(forward_to.unwrap_or(owner.raw))?,
        );
        trigger_widget_inner(payload, Some(owner_hwnd))
    }

    /// Trigger a dialog from within a widget (the owner webview is used for event routing).
    pub fn trigger_dialog(webview: tauri::WebviewWindow, dialog: Dialog) -> Result<()> {
        let owner = WidgetWebviewLabel::try_from_raw(webview.label())?;
        let owner_hwnd = webview.hwnd()?.0 as isize;

        let mut payload = WidgetTriggerPayload::new("@seelen/dialog".into());
        payload.instance_id = Some(dialog.identifier);

        payload.add_custom_arg("dialog", serde_json::to_value(&dialog)?);
        payload.add_custom_arg("owner", serde_json::to_value(&owner.raw)?);

        trigger_widget_inner(payload, Some(owner_hwnd))
    }

    pub fn get_self_window_handle(webview: tauri::WebviewWindow) -> Result<isize> {
        // EVERY widget boot awaits this (`Widget_0.prepare`) BEFORE it can call
        // `Widget.self.ready`. Right after WebView2 creates the controller the
        // HWND is not published yet, so `hwnd()` returns
        // RawHandleError(Unavailable). Failing hard aborted the whole frontend
        // boot → `ready` never fired → the loader reloaded the webview forever
        // ("Mount prove failed ... attempt N/5" loop observed live on
        // @seelen/tooltip and @seelen/weg-preview, with a RawHandleError every
        // cycle). Wait (bounded, ~1s) for the handle to be published instead.
        if let Ok(hwnd) = webview.hwnd() {
            return Ok(hwnd.0 as isize);
        }
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            if let Ok(hwnd) = webview.hwnd() {
                return Ok(hwnd.0 as isize);
            }
        }
        Ok(webview.hwnd()?.0 as isize)
    }

    pub fn set_self_position(
        webview: tauri::WebviewWindow,
        rect: Rect,
        source: Option<String>,
    ) -> Result<()> {
        #[cfg(target_os = "windows")]
        {
            // Move + size atomically via SetWindowPos so the HWND enters the target
            // monitor's DPI context cleanly. On cross-DPI transitions (e.g. 2.25 <-> 2.0)
            // Windows sends WM_DPICHANGED, so re-apply atomically if the monitor changed
            // or the resulting OS rect still differs.
            let native_hwnd = HWND(webview.hwnd()?.0);
            let prev_monitor = WindowsApi::monitor_from_window(native_hwnd);
            let width = (rect.right - rect.left).abs().max(1);
            let height = (rect.bottom - rect.top).abs().max(1);

            unsafe {
                SetWindowPos(
                    native_hwnd,
                    None,
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
            }

            let after_monitor = WindowsApi::monitor_from_window(native_hwnd);
            if prev_monitor != after_monitor {
                let _ = WindowsApi::set_border_none(native_hwnd);
            }
            let mut os_rect = WindowsApi::get_outer_window_rect(native_hwnd).ok();
            let monitor_changed = prev_monitor != after_monitor;
            let rect_differs = os_rect.is_some_and(|r| {
                r.left != rect.left
                    || r.top != rect.top
                    || (r.right - r.left) != width
                    || (r.bottom - r.top) != height
            });
            if monitor_changed || rect_differs {
                unsafe {
                    let _ = SetWindowPos(
                        native_hwnd,
                        None,
                        rect.left,
                        rect.top,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                os_rect = WindowsApi::get_outer_window_rect(native_hwnd).ok();
            }

            let tauri_size = webview.outer_size().ok();
            if let Ok(label) = WidgetWebviewLabel::try_from_raw(webview.label())
                && matches!(
                    label.widget_id.as_str(),
                    "@seelen/weg" | "@seelen/apps-menu" | "@seelen/weg-preview"
                )
            {
                crate::modules::power_optimization::responsiveness::register_hot_surface_hwnd(
                    native_hwnd,
                );
            }
            log::debug!(
                "set_self_position[{}]: requested {}x{} @ {},{} | os_rect={:?} | tauri_outer_size={:?}",
                source.as_deref().unwrap_or("unknown"),
                width,
                height,
                rect.left,
                rect.top,
                os_rect.map(|r| (r.right - r.left, r.bottom - r.top, r.left, r.top)),
                tauri_size.map(|s| (s.width, s.height)),
            );
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (webview, rect, source);
            Ok(())
        }
    }

    pub fn set_self_ignore_cursor_events(
        webview: tauri::WebviewWindow,
        ignore: bool,
    ) -> Result<()> {
        #[cfg(target_os = "windows")]
        {
            let hwnd = HWND(webview.hwnd()?.0);
            WindowsApi::set_overlay_click_through(hwnd, ignore);
        }
        #[cfg(not(target_os = "windows"))]
        {
            webview.set_ignore_cursor_events(ignore)?;
        }
        Ok(())
    }

    pub fn set_self_z_order(webview: tauri::WebviewWindow, z_order: ZOrder) -> Result<()> {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::UI::WindowsAndMessaging::{
                HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST,
            };
            let hwnd = HWND(webview.hwnd()?.0);

            WindowsApi::set_z_order(
                hwnd,
                match z_order {
                    ZOrder::TopMost => HWND_TOPMOST,
                    ZOrder::NoTopMost => HWND_NOTOPMOST,
                    ZOrder::Top => HWND_TOP,
                    ZOrder::Bottom => HWND_BOTTOM,
                },
            )?;
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (webview, z_order);
        }

        Ok(())
    }

    pub fn get_media_player_bounds() -> Result<seelen_core::system_state::MediaPlayerOverlayState> {
        use seelen_core::system_state::MediaPlayerOverlayState;

        let app = get_app_handle();
        let mut candidates: Vec<(Option<isize>, u8, String, Rect)> = Vec::new();

        for (raw_label, win) in app.webview_windows() {
            let decoded = WidgetWebviewLabel::try_from_raw(&raw_label).ok();
            let source_and_priority: Option<(&'static str, u8)> =
                if raw_label.contains("media-popup")
                    || decoded.as_ref().is_some_and(|l| {
                        l.widget_id.as_str() == "@seelen/media-popup"
                            || l.decoded.contains("media-popup")
                    })
                {
                    Some(("media-popup", 0))
                } else if raw_label.starts_with("nai-media-pip")
                    || raw_label.contains("media-pip")
                    || decoded.as_ref().is_some_and(|l| {
                        l.widget_id.as_str() == "@nai/media-pip"
                            || l.decoded.contains("media-pip")
                    })
                {
                    Some(("media-pip", 1))
                } else if raw_label.starts_with("nai-media-host")
                    || decoded.as_ref().is_some_and(|l| {
                        l.widget_id.as_str() == "@seelen/media-host"
                            || l.decoded.contains("nai-media-host")
                    })
                {
                    Some(("media-host", 2))
                } else {
                    None
                };

            let Some((source, priority)) = source_and_priority else {
                continue;
            };
            if !win.is_visible().unwrap_or(false) {
                continue;
            }
            let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) else {
                continue;
            };
            if size.width == 0 || size.height == 0 {
                continue;
            }
            let rect = Rect {
                left: pos.x,
                top: pos.y,
                right: pos.x.saturating_add(size.width as i32),
                bottom: pos.y.saturating_add(size.height as i32),
            };
            #[cfg(target_os = "windows")]
            let hwnd = win.hwnd().ok().map(|h| h.0 as isize);
            #[cfg(not(target_os = "windows"))]
            let hwnd: Option<isize> = None;

            candidates.push((hwnd, priority, source.to_owned(), rect));
        }

        let mut chosen: Option<(String, Rect)> = None;
        if candidates.len() == 1 {
            let (_, _, source, rect) = candidates.remove(0);
            chosen = Some((source, rect));
        } else if candidates.len() > 1 {
            #[cfg(target_os = "windows")]
            {
                use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, GetTopWindow, GetWindow};
                let mut cur = unsafe { GetTopWindow(None) }.ok();
                let mut steps = 0usize;
                while let Some(hwnd) = cur {
                    if steps >= 512 {
                        break;
                    }
                    steps += 1;
                    let raw_hwnd = hwnd.0 as isize;
                    if let Some((_, _, source, rect)) = candidates
                        .iter()
                        .find(|(cand_hwnd, _, _, _)| *cand_hwnd == Some(raw_hwnd))
                    {
                        chosen = Some((source.clone(), rect.clone()));
                        break;
                    }
                    cur = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
                }
            }
            if chosen.is_none() {
                candidates.sort_by_key(|(_, priority, _, _)| *priority);
                let (_, _, source, rect) = candidates.remove(0);
                chosen = Some((source, rect));
            }
        }

        if chosen.is_none() {
            let registry = crate::bridge::NaiExtensionRegistry::instance();
            let status = registry.status();
            if status.media.installed
                && let Ok(val) = registry.call_port_raw(
                    crate::bridge::ExtensionPortKind::Media,
                    "media_pip.query",
                    serde_json::json!({}),
                )
                && val.get("visible").and_then(serde_json::Value::as_bool) == Some(true)
                && let Some(b) = val.get("bounds")
            {
                let x = b.get("x").and_then(serde_json::Value::as_i64).unwrap_or(0) as i32;
                let y = b.get("y").and_then(serde_json::Value::as_i64).unwrap_or(0) as i32;
                let w = b
                    .get("width")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0) as i32;
                let h = b
                    .get("height")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0) as i32;
                if w > 0 && h > 0 {
                    chosen = Some((
                        "media-pip".to_owned(),
                        Rect {
                            left: x,
                            top: y,
                            right: x.saturating_add(w),
                            bottom: y.saturating_add(h),
                        },
                    ));
                }
            }
        }

        let (visible, source, bounds) = match chosen {
            Some((src, rect)) => (true, Some(src), Some(rect)),
            None => (false, None, None),
        };

        #[cfg(target_os = "windows")]
        let work_area = {
            let hmonitor = if let Some(ref rect) = bounds {
                WindowsApi::monitor_from_point(&rect.center())
            } else {
                WindowsApi::primary_monitor()
            };
            WindowsApi::monitor_work_area(hmonitor)
                .or_else(|_| WindowsApi::monitor_work_area(WindowsApi::primary_monitor()))
                .ok()
                .map(|r| {
                    let mut wa = Rect {
                        left: r.left,
                        top: r.top,
                        right: r.right,
                        bottom: r.bottom,
                    };
                    // Ensure top-edge Fancy Toolbar windows are never overlapped even when AppBar work-area hasn't shrunk rcWork yet.
                    for (raw_label, win) in app.webview_windows() {
                        if !(raw_label.contains("fancy-toolbar")
                            || WidgetWebviewLabel::try_from_raw(&raw_label)
                                .ok()
                                .is_some_and(|l| l.widget_id.as_str() == "@seelen/fancy-toolbar"))
                        {
                            continue;
                        }
                        if !win.is_visible().unwrap_or(false) {
                            continue;
                        }
                        if let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size())
                            && size.width > 0
                            && size.height > 0
                        {
                            let right = pos.x.saturating_add(size.width as i32);
                            let bottom = pos.y.saturating_add(size.height as i32);
                            let same_monitor_x = right > wa.left && pos.x < wa.right;
                            if same_monitor_x && pos.y <= wa.top + 8 && bottom > wa.top && bottom < wa.top + 200 {
                                wa.top = wa.top.max(bottom);
                            }
                        }
                    }
                    wa
                })
        };
        #[cfg(not(target_os = "windows"))]
        let work_area = None;

        Ok(MediaPlayerOverlayState {
            visible,
            source,
            bounds,
            work_area,
        })
    }

    pub fn show_start_menu() -> Result<()> {
        let guard = FULL_STATE.load();
        if guard.is_widget_enabled(&"@seelen/apps-menu".into()) {
            Self::trigger_widget(WidgetTriggerPayload::new("@seelen/apps-menu".into()))?;
            return Ok(());
        }
        // trick for showing the native start menu
        #[cfg(target_os = "windows")]
        {
            Keyboard::new().send_keys("{win}")
        }
        #[cfg(not(target_os = "windows"))]
        {
            Ok(())
        }
    }

    pub fn write_data_file(
        webview: tauri::WebviewWindow,
        filename: String,
        content: String,
    ) -> Result<()> {
        let base_path = widget_data_dir(&webview)?;
        let path = resolve_safe_path(&base_path, &filename)?;
        atomic_write_file(&path, content.as_bytes())?;
        Ok(())
    }

    pub fn read_data_file(webview: tauri::WebviewWindow, filename: String) -> Result<String> {
        let base_path = widget_data_dir(&webview)?;
        let path = resolve_safe_path(&base_path, &filename)?;
        Ok(std::fs::read_to_string(path)?)
    }

    pub fn debug_get_widgets_statuses() -> Vec<WidgetDebugInfo> {
        let mut result = Vec::new();
        WIDGET_MANAGER.deployments.for_each(|(_, deployment)| {
            deployment.pods.for_each(|(_, pod)| {
                result.push(WidgetDebugInfo {
                    label: pod.label.raw.clone(),
                    widget_id: pod.label.widget_id.to_string(),
                    monitor_id: pod.label.monitor_id.as_ref().map(|m| m.to_string()),
                    instance_id: pod.label.instance_id.map(|id| id.to_string()),
                    status: *pod.status(),
                    webview_window_id: pod.hwnd(),
                });
            });
        });
        result
    }

    pub fn debug_open_dev_tools(label: String) -> Result<()> {
        if !crate::utils::webview_security::are_devtools_authorized() {
            return Err("WebView2 DevTools are disabled in release builds".into());
        }
        let window = get_app_handle()
            .get_webview_window(&label)
            .ok_or("Widget window not found")?;
        window.open_devtools();
        Ok(())
    }

    pub fn register_app_bar(
        webview: tauri::WebviewWindow,
        rect: Rect,
        edge: AppBarEdge,
    ) -> Result<()> {
        let label = WidgetWebviewLabel::try_from_raw(webview.label())?;
        log::info!(target: &label.decoded, "Registering as Shell Bar");

        if (edge == AppBarEdge::Bottom || label.decoded.starts_with("@seelen/weg"))
            && FULL_STATE.load().is_weg_enabled()
            && !crate::app::is_dock_hide_suppressed()
            && is_native_taskbar_visible()
        {
            platform_factory().shell_platform().hide_native_taskbar();
        }

        #[cfg(target_os = "windows")]
        {
            let hwnd = HWND(webview.hwnd()?.0);
            log::info!(
                target: &label.decoded,
                "Shell Bar request: rect={},{},{},{} edge={:?}",
                rect.left, rect.top, rect.right, rect.bottom, edge
            );
            let rect = RECT {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            };
            let mut app_bar = AppBarData::from_handle(hwnd);
            app_bar.set_rect(rect);
            app_bar.set_edge(edge);
            app_bar.register_as_new_bar()?;
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            platform_factory().shell_platform().register_app_bar(rect, edge)
        }
    }

    /// Reset the primary work area to the dock/toolbar baseline. Called once
    /// by the dock before its first AppBar registration to clear a stale
    /// reservation left by a force-killed previous process.
    pub fn set_work_area(rect: Rect) -> Result<()> {
        platform_factory().shell_platform().set_work_area(rect)
    }

    pub fn unregister_app_bar(webview: tauri::WebviewWindow) -> Result<()> {
        let label = WidgetWebviewLabel::try_from_raw(webview.label())?;
        log::info!(target: &label.decoded, "Unregistering as Shell Bar");

        #[cfg(target_os = "windows")]
        {
            let hwnd = HWND(webview.hwnd()?.0);
            let mut app_bar = AppBarData::from_handle(hwnd);
            app_bar.unregister_bar()?;
        }
        Ok(())
    }
}

/// Remove every Shell AppBar registered by widget surfaces (dock, toolbar).
/// Called on app exit so a restart never inherits a stale shell entry for a
/// reused HWND (which used to strand the work-area reservation).
pub fn unregister_all_app_bars() {
    #[cfg(target_os = "windows")]
    AppBarData::unregister_all();
}

fn is_native_taskbar_visible() -> bool {
    #[cfg(target_os = "windows")]
    {
        let mut visible = false;
        let _ = crate::windows_api::WindowEnumerator::new().for_each(|w| {
            if !visible
                && crate::widgets::weg::TASKBAR_CLASS
                    .iter()
                    .any(|&c| w.class() == c)
                && w.title().is_empty()
                && w.is_visible()
            {
                visible = true;
            }
        });
        visible
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::TriggerQueue;

    #[test]
    fn trigger_queue_defers_until_ready_and_serializes_in_order() {
        let mut queue = TriggerQueue::default();

        // Trigger arrives while mounting -> postponed
        assert_eq!(queue.submit(false, Some("first")), None);
        assert!(!queue.is_idle());

        // Ready arrives -> drains "first" and marks dispatching
        assert_eq!(queue.submit(true, None), Some("first"));

        // Second trigger arrives mid-dispatch -> queued until first finishes
        assert_eq!(queue.submit(true, Some("second")), None);
        assert_eq!(queue.next(true), Some("second"));

        // Dispatch completes -> queue becomes idle
        assert_eq!(queue.next(true), None);
        assert!(queue.is_idle());
    }

    #[test]
    fn trigger_queue_preserves_pending_if_widget_stops_being_ready_mid_dispatch() {
        let mut queue = TriggerQueue::default();
        assert_eq!(queue.submit(true, Some("first")), Some("first"));
        assert_eq!(queue.submit(true, Some("second")), None);

        // Widget begins reloading while "first" was emitting
        assert_eq!(queue.next(false), None);
        assert!(!queue.is_idle());

        // Once reloaded widget becomes Ready again, "second" is delivered
        assert_eq!(queue.submit(true, None), Some("second"));
        assert_eq!(queue.next(true), None);
        assert!(queue.is_idle());
    }
}
