use seelen_core::system_state::{
    AutomationMetrics, PreviewLatency, TraceFrame, WindowActionResult, WindowEntry,
};

use crate::error::{Result, ResultLogExt};

use super::application as core;

struct PreviewClicks;
crate::event_manager!(PreviewClicks, (seelen_core::Point, u64));

/// The currently verified, session-owned content rectangle of the WEG preview,
/// published by the preview webview once its real (rendered) content box exists.
/// Used by the native outside-click hit-test instead of the raw HWND rect: an
/// oversized / ghost HWND (geometry not yet committed to the OS) must not make
/// its transparent margins count as "inside" and swallow desktop clicks. The
/// session id lets a stale rect from a superseded session be rejected (a newer
/// session republishes before it becomes interactive).
struct PreviewContentRect {
    session_id: String,
    rect: seelen_core::Rect,
}

static PREVIEW_CONTENT_RECT: std::sync::LazyLock<std::sync::Mutex<Option<PreviewContentRect>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

/// Observe actual left-button presses, not foreground/title/geometry changes.
/// The hook only queues data; native hit testing and webview IPC run off-hook.
unsafe extern "system" fn preview_mouse_hook(
    code: i32,
    message: windows::Win32::Foundation::WPARAM,
    data: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, MSLLHOOKSTRUCT, WM_LBUTTONDOWN};

    if code >= 0
        && message.0 == WM_LBUTTONDOWN as usize
        && crate::windows_api::event_window::IS_INTERACTIVE_SESSION
            .load(std::sync::atomic::Ordering::Acquire)
    {
        let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
        let pressed_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        PreviewClicks::send((
            seelen_core::Point {
                x: event.pt.x,
                y: event.pt.y,
            },
            pressed_at,
        ));
    }
    // Never consume the click: the outside application still receives it.
    unsafe { CallNextHookEx(None, code, message, data) }
}

fn preview_outside_click(point: seelen_core::Point, pressed_at: u64) -> Result<()> {
    use std::sync::MutexGuard;
    use tauri::{Emitter, Manager};
    use windows::Win32::Foundation::HWND;

    use crate::windows_api::window::Window;

    let app = crate::app::get_app_handle();
    let label = crate::widgets::webview::WidgetWebviewLabel::new(
        &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
        None,
        None,
    );
    let Some(window) = app.get_webview_window(&label.raw) else {
        return Ok(());
    };
    let native = Window::from(HWND(window.hwnd()?.0));
    if !native.is_visible() {
        return Ok(());
    }

    // ── Hit-test against the VERIFIED, session-owned content rectangle ──────
    // The preview webview publishes the real rendered content box (and its
    // session) before it becomes interactive. Use that box for the outside-click
    // boundary, NOT the raw HWND outer_rect(): the HWND can be stale or oversized
    // (geometry not committed to the OS), in which case clicks on its transparent
    // margins were previously misclassified as "inside" and never dismissed the
    // preview. Fall back to outer_rect() only when no verified content rect has
    // been published yet for the current lifecycle.
    let (inside, dismissed_session) = {
        let guard: MutexGuard<Option<PreviewContentRect>> = PREVIEW_CONTENT_RECT
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(vcr) => {
                let inside = vcr.rect.contains(&point);
                (inside, Some(vcr.session_id.clone()))
            }
            None => (native.outer_rect()?.contains(&point), None),
        }
    };
    if inside {
        // Click landed on (or within) the verified preview content — not a
        // dismissal; the owning dock/preview consume it.
        return Ok(());
    }

    // Let the preview validate the click against its current session before
    // hiding and notifying its dock. A queued old click must not close a new popup.
    window.emit(
        "weg-preview:outside-click",
        serde_json::json!({ "pressedAt": pressed_at, "x": point.x, "y": point.y }),
    )?;

    // ── Native recovery (session-guarded) ────────────────────────────────────
    // If the preview frontend never dismisses a confirmed outside click (a
    // wedged/ghost webview), force the native hide after a bounded grace so the
    // OS never keeps a stale preview HWND swallowing input. The hide is
    // conditional on the STILL-CURRENT session: if a newer session was published
    // (or shown) during the grace, do not hide that newer session.
    let dismissed_session_id = dismissed_session;
    crate::utils::spawn_named_thread("WegPreviewNativeRecovery", move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while std::time::Instant::now() < deadline {
            // The dismissed session must still be the current one (no newer
            // session superseded it during the grace).
            let current = PREVIEW_CONTENT_RECT
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match current.as_ref() {
                Some(vcr)
                    if vcr.session_id == dismissed_session_id.as_deref().unwrap_or_default() => {}
                _ => return, // newer session claimed the preview — do not hide it
            }
            drop(current);
            if let Some(window) = app.get_webview_window(&label.raw)
                && !window.is_visible().unwrap_or(false)
            {
                return; // frontend already hid it
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        log::warn!("[weg-preview] native force-hide fallback for stalled outside-click dismissal");
        if let Some(window) = app.get_webview_window(&label.raw)
            && window.is_visible().unwrap_or(false)
        {
            let _ = window.hide();
        }
        clear_preview_content_rect(dismissed_session_id.as_deref());
    });
    Ok(())
}

fn clear_preview_content_rect(session_id: Option<&str>) {
    let mut guard = PREVIEW_CONTENT_RECT
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match session_id {
        Some(id) if !id.is_empty() => {
            if guard.as_ref().is_some_and(|vcr| vcr.session_id == id) {
                *guard = None;
            }
        }
        _ => {
            *guard = None;
        }
    }
}

fn raise_visible_preview() -> Result<()> {
    use tauri::Manager;
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        },
    };

    let label = crate::widgets::webview::WidgetWebviewLabel::new(
        &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
        None,
        None,
    );
    let Some(window) = crate::app::get_app_handle().get_webview_window(&label.raw) else {
        return Ok(());
    };
    if !window.is_visible()? {
        return Ok(());
    }
    // Tao caches the always-on-top flag; setting true twice does not raise
    // the HWND again. Move within the topmost band without focus or geometry changes.
    // SWP_ASYNCWINDOWPOS: this webview is owned by NAI, but raising it must not
    // block the (event/hook) caller while the webview UI thread processes the
    // position change - async is the safe raise for an owned webview.
    unsafe {
        SetWindowPos(
            HWND(window.hwnd()?.0),
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )?;
    }
    crate::widgets::weg::dwm_thumbnails::restack_behind_preview_if_visible();
    Ok(())
}

fn register_preview_clicks() {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        use tauri::Listener;
        crate::app::get_app_handle().listen("weg-preview:raise", |_| {
            raise_visible_preview().log_error();
        });
        crate::app::get_app_handle().listen("weg-preview:closed", |event| {
            #[derive(serde::Deserialize)]
            struct Payload<'a> {
                #[serde(rename = "sessionId")]
                session_id: Option<&'a str>,
            }
            let session_id = serde_json::from_str::<Payload>(event.payload())
                .ok()
                .and_then(|p| p.session_id)
                .map(str::to_string);
            clear_preview_content_rect(session_id.as_deref());
        });
        crate::app::get_app_handle().listen("weg-preview:content-rect", |event| {
            // The preview webview publishes its verified, session-owned content
            // rectangle (screen-physical px) right before it becomes interactive.
            // This is the authoritative hit-test bound for outside-click dismissal
            // (see PREVIEW_CONTENT_RECT). A stale/superseded session is replaced
            // by the next publication; invalid payloads are ignored.
            #[derive(serde::Deserialize)]
            struct Payload<'a> {
                #[serde(rename = "sessionId")]
                session_id: &'a str,
                left: i32,
                top: i32,
                right: i32,
                bottom: i32,
            }
            let Ok(payload) = serde_json::from_str::<Payload>(event.payload()) else {
                return;
            };
            let rect = seelen_core::Rect {
                left: payload.left,
                top: payload.top,
                right: payload.right,
                bottom: payload.bottom,
            };
            let mut guard = PREVIEW_CONTENT_RECT
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(PreviewContentRect {
                session_id: payload.session_id.to_string(),
                rect,
            });
        });
        PreviewClicks::subscribe(|(point, pressed_at)| {
            preview_outside_click(point, pressed_at).log_error()
        });
        // Start the dispatcher before installing the low-level hook.
        let _ = PreviewClicks::event_tx();
        crate::utils::spawn_named_thread("WegPreviewClicks", || {
            use windows::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, HHOOK, MSG, SetWindowsHookExW, TranslateMessage,
                UnhookWindowsHookEx, WH_MOUSE_LL,
            };
            use windows::Win32::{Foundation::HINSTANCE, System::LibraryLoader::GetModuleHandleW};

            struct MouseHook(HHOOK);
            impl Drop for MouseHook {
                fn drop(&mut self) {
                    unsafe { UnhookWindowsHookEx(self.0) }.log_error();
                }
            }

            let hook = unsafe {
                GetModuleHandleW(None).and_then(|module| {
                    SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(preview_mouse_hook),
                        Some(HINSTANCE(module.0)),
                        0,
                    )
                })
            };
            let _hook = match hook {
                Ok(hook) => MouseHook(hook),
                Err(error) => {
                    log::error!("Could not observe preview outside clicks: {error}");
                    return;
                }
            };
            let mut message = MSG::default();
            unsafe {
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });
    });
}

// ===================== tauri command surface (UI) =====================
// Thin wrappers over the native window command core. All control planes
// (UI, CLI, MCP, REST) funnel into the same `core::` functions.

impl crate::tauri_handlers::Handlers {
    pub fn weg_get_window_entries() -> Result<Vec<WindowEntry>> {
        register_preview_clicks();
        Ok(core::task_switcher_entries())
    }

    pub fn weg_get_window(identification: String) -> Result<Option<WindowEntry>> {
        Ok(core::get_window(&identification))
    }

    pub fn weg_find_windows(query: String) -> Result<Vec<WindowEntry>> {
        Ok(core::find_windows(&query))
    }

    pub fn weg_focus_window(identification: String) -> Result<WindowActionResult> {
        core::focus_window(&identification, "ui")
    }

    pub fn weg_maximize_window(identification: String) -> Result<WindowActionResult> {
        core::maximize_window(&identification, "ui")
    }

    pub fn weg_restore_window(identification: String) -> Result<WindowActionResult> {
        core::restore_window(&identification, "ui")
    }

    pub fn weg_minimize_window(identification: String) -> Result<WindowActionResult> {
        core::minimize_window(&identification, "ui")
    }

    pub fn weg_focus_and_maximize_window(identification: String) -> Result<WindowActionResult> {
        core::focus_and_maximize_window(&identification, "ui")
    }

    pub fn weg_get_window_order(app: String) -> Result<Vec<String>> {
        Ok(core::get_window_order(&app))
    }

    pub fn weg_set_window_order(app: String, identities: Vec<String>) -> Result<()> {
        core::set_window_order(&app, &identities);
        Ok(())
    }

    pub fn weg_set_window_alias(alias: String, identity: String) -> Result<()> {
        core::set_window_alias(&alias, &identity);
        Ok(())
    }

    pub fn weg_get_recent_windows(limit: Option<u32>) -> Result<Vec<WindowEntry>> {
        Ok(core::get_recent_windows(limit.unwrap_or(10)))
    }

    pub fn weg_report_preview_latency(latency: PreviewLatency) -> Result<()> {
        core::report_preview_latency(&latency);
        Ok(())
    }

    pub fn weg_get_automation_metrics() -> Result<AutomationMetrics> {
        Ok(core::automation_metrics())
    }

    pub fn weg_get_trace() -> Result<Vec<TraceFrame>> {
        Ok(crate::modules::weg_core::application::get_trace())
    }

    /// Diagnostic: dump the real OS state of the `@seelen/weg-preview` window.
    /// Returns position, size, visibility, and whether the window exists at all.
    /// Callable from any webview console via `invoke("weg_debug_preview_state")`.
    pub fn weg_debug_preview_state() -> Result<serde_json::Value> {
        use tauri::Manager;

        use crate::widgets::webview::WidgetWebviewLabel;

        let app = crate::app::get_app_handle();
        let label = WidgetWebviewLabel::new(
            &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
            None,
            None,
        );
        let Some(window) = app.get_webview_window(&label.raw) else {
            return Ok(serde_json::json!({ "exists": false, "label": label.raw }));
        };

        let visible = window.is_visible().unwrap_or(false);
        let pos = window.outer_position().ok();
        let size = window.outer_size().ok();
        let inner_pos = window.inner_position().ok();
        let focused = window.is_focused().unwrap_or(false);

        // Native OS readback via GetWindowRect (bypasses Tauri cache)
        let os_rect = window
            .hwnd()
            .ok()
            .map(|h| unsafe { std::mem::transmute::<_, windows::Win32::Foundation::HWND>(h) })
            .and_then(|h| crate::windows_api::WindowsApi::get_outer_window_rect(h).ok())
            .map(|r| {
                serde_json::json!({
                    "left": r.left, "top": r.top, "right": r.right, "bottom": r.bottom,
                    "width": r.right - r.left, "height": r.bottom - r.top,
                })
            });

        let out = serde_json::json!({
            "exists": true,
            "label": label.raw,
            "visible": visible,
            "focused": focused,
            "outerPosition": pos.map(|p| serde_json::json!({"x": p.x, "y": p.y})),
            "innerPosition": inner_pos.map(|p| serde_json::json!({"x": p.x, "y": p.y})),
            "outerSize": size.map(|s| serde_json::json!({"width": s.width, "height": s.height})),
            "osRect": os_rect,
        });
        log::info!("weg_debug_preview_state: {out}");
        Ok(out)
    }

    /// Diagnostic: force-show the preview window at a known on-screen position,
    /// bypassing every show gate. Proves whether the window CAN become visible.
    /// Callable via `invoke("weg_debug_preview_force_show")`.
    pub fn weg_debug_preview_force_show() -> Result<serde_json::Value> {
        use tauri::Manager;

        use crate::widgets::webview::WidgetWebviewLabel;

        let app = crate::app::get_app_handle();
        let label = WidgetWebviewLabel::new(
            &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
            None,
            None,
        );
        let Some(window) = app.get_webview_window(&label.raw) else {
            return Ok(serde_json::json!({ "exists": false }));
        };

        // Force a known on-screen size + position (center of primary monitor area)
        let _ = window.set_size(tauri::PhysicalSize::new(600u32, 400u32));
        let _ = window.set_position(tauri::PhysicalPosition::new(600i32, 800i32));
        let _ = window.set_always_on_top(true);
        let _ = window.show();
        if let Ok(raw_hwnd) = window.hwnd() {
            crate::windows_api::WindowsApi::set_overlay_click_through(
                windows::Win32::Foundation::HWND(raw_hwnd.0),
                false,
            );
        }
        // Open the preview's OWN DevTools so its console (the [popup] gate logs) is
        // visible — the show-chain gates log there, not in the dock's console.
        if crate::utils::webview_security::are_devtools_authorized() {
            window.open_devtools();
        }

        let visible = window.is_visible().unwrap_or(false);
        let out = serde_json::json!({
            "exists": true,
            "forcedVisible": visible,
            "forcedRect": { "x": 600, "y": 800, "width": 600, "height": 400 },
        });
        log::error!("weg_debug_preview_force_show: {out}");
        Ok(out)
    }

    /// Diagnostic: force-reload the preview webview's bundle (destroys the stale
    /// warm pod so the next trigger recreates it with the current dev bundle).
    /// Use after editing preview/lib code when the warm preview runs stale JS.
    /// Callable via `invoke("weg_debug_preview_reload")`.
    pub fn weg_debug_preview_reload() -> Result<serde_json::Value> {
        use tauri::Manager;

        use crate::widgets::webview::WidgetWebviewLabel;

        let app = crate::app::get_app_handle();
        let label = WidgetWebviewLabel::new(
            &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
            None,
            None,
        );
        let Some(window) = app.get_webview_window(&label.raw) else {
            return Ok(serde_json::json!({ "exists": false, "reloaded": false }));
        };

        // Reload the webview's bundle from the dev server (fresh JS), keeping the
        // same window/pod. This picks up hot-reloaded lib + preview code.
        let reloaded = window.reload().is_ok();
        log::error!("weg_debug_preview_reload: reloaded={reloaded}");
        Ok(serde_json::json!({ "exists": true, "reloaded": reloaded }))
    }

    /// Diagnostic: fully DESTROY the preview pod (close window + remove from manager)
    /// so the next trigger recreates it from scratch with the current dev bundle.
    /// This is the reliable way to pick up lib/preview code changes — `reload()`
    /// keeps the warm pod which can serve a stale bundle.
    pub fn weg_debug_preview_destroy() -> Result<serde_json::Value> {
        use tauri::Manager;

        use crate::widgets::webview::WidgetWebviewLabel;

        let app = crate::app::get_app_handle();
        let label = WidgetWebviewLabel::new(
            &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
            None,
            None,
        );
        let Some(window) = app.get_webview_window(&label.raw) else {
            return Ok(serde_json::json!({ "existed": false, "destroyed": false }));
        };
        // Close + destroy the native window; the pod is dropped, so the next trigger
        // creates a fresh webview running the current bundle.
        let _ = window.close();
        let _ = window.destroy();
        clear_preview_content_rect(None);
        log::error!("weg_debug_preview_destroy: destroyed preview pod");
        Ok(serde_json::json!({ "existed": true, "destroyed": true }))
    }

    /// Diagnostic: report whether the preview pod is READY (trigger would emit) or
    /// POSTPONED (trigger would queue). This is the decisive readiness check.
    pub fn weg_debug_preview_ready() -> Result<serde_json::Value> {
        use crate::widgets::manager::WIDGET_MANAGER;
        use crate::widgets::webview::WidgetWebviewLabel;

        let label = WidgetWebviewLabel::new(
            &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
            None,
            None,
        );
        let ready = WIDGET_MANAGER.is_ready(&label);
        log::error!("weg_debug_preview_ready: ready={ready} label={label}");
        Ok(serde_json::json!({ "ready": ready, "label": label.raw }))
    }

    /// Hide only the `@seelen/weg-preview` webview (grouped window popup).
    ///
    /// The preview is kept warm: the window is hidden, not destroyed, not reloaded,
    /// so the next trigger paints immediately from the still-valid model. The main
    /// `@seelen/weg` webview is never touched by this command. Calling it while the
    /// preview is already hidden is a no-op.
    pub fn weg_hide_preview() -> Result<()> {
        use tauri::Manager;

        use crate::widgets::webview::WidgetWebviewLabel;

        let app = crate::app::get_app_handle();
        // `@seelen/weg-preview` is a `Single` instance widget: the raw label is
        // the plain widget id encoded exactly like the loader created it.
        let label = WidgetWebviewLabel::new(
            &seelen_core::resource::WidgetId::from("@seelen/weg-preview"),
            None,
            None,
        );
        if let Some(window) = app.get_webview_window(&label.raw) {
            let _ = window.hide();
            log::trace!("preview lifecycle: preview-hidden via WegHidePreview");
        }
        crate::widgets::weg::dwm_thumbnails::clear_thumbnails();
        clear_preview_content_rect(None);
        Ok(())
    }
}
