use std::{path::PathBuf, sync::Once};

use base64::Engine;
use seelen_core::{
    resource::WidgetId,
    state::{Widget, WidgetLoader, WidgetPreset},
    system_state::MonitorId,
};

use tauri::Manager;
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GetTopWindow, GetWindow, HWND_TOPMOST, WS_EX_TOPMOST,
    },
};

use crate::{
    app::get_app_handle,
    error::{Result, ResultLogExt},
    hook::HookManager,
    state::application::FULL_STATE,
    utils::constants::SEELEN_COMMON,
    windows_api::{WindowsApi, window::event::WinEvent},
};

pub struct WidgetWebview(pub tauri::WebviewWindow);

impl WidgetWebview {
    /// Pick the Tauri window label for a creation attempt.
    ///
    /// A failed `WebviewWindowBuilder::build()` can leave its label registered
    /// in Tauri's manager forever; `destroy()` is accepted but the entry never
    /// disappears (observed live: the flyout and tooltip looped on
    /// `WindowLabelAlreadyExists` across every retry and cooldown). Blocking
    /// creation on a label we cannot free leaves the widget dead until restart.
    ///
    /// Recovery: when the canonical label is occupied, derive a NEW label from
    /// the same decoded widget identity plus an ignored `retry=` query param.
    /// It is still valid base64 of a parseable widget label (`try_from_raw`
    /// ignores unknown params), so the webview resolves the same widget id,
    /// while Tauri gets a fresh, collision-free window label. The orphaned
    /// hidden window is harmless and dies with the process.
    pub fn native_label_for(label: &WidgetWebviewLabel) -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static RETRY_SEQ: AtomicU64 = AtomicU64::new(1);

        let app = get_app_handle();
        let occupied = |raw: &str| {
            app.get_window(raw).is_some()
                || app.get_webview_window(raw).is_some()
                || app.get_webview(raw).is_some()
        };
        if !occupied(&label.raw) {
            return label.raw.clone();
        }
        let separator = if label.decoded.contains('?') { '&' } else { '?' };
        let decoded = format!(
            "{}{}retry={}",
            label.decoded,
            separator,
            RETRY_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(decoded)
    }

    pub fn create(
        widget: &Widget,
        label: &WidgetWebviewLabel,
        owner_hwnd: Option<isize>,
        native_label: &str,
    ) -> Result<Self> {
        let state = FULL_STATE.load();
        let title = widget.metadata.display_name.get(state.locale());

        let args = WebviewArgs::create(
            state.settings.hardware_acceleration || widget.force_hardware_acceleration,
            state.settings.unstable_optimizations,
        );

        let url = match widget.loader {
            WidgetLoader::Legacy => {
                return Err("Legacy widgets are not supported by the new widget loader".into());
            }
            WidgetLoader::InternalReact => {
                let resource_name = widget
                    .id
                    .resource_name()
                    .ok_or("Can't get internal resource path")?;
                tauri::WebviewUrl::App(format!("react/{resource_name}/index.html").into())
            }
            WidgetLoader::Internal => {
                let resource_name = widget
                    .id
                    .resource_name()
                    .ok_or("Can't get internal resource path")?;
                tauri::WebviewUrl::App(format!("svelte/{resource_name}/index.html").into())
            }
            WidgetLoader::ThirdParty => {
                tauri::WebviewUrl::App("vanilla/third_party/index.html".into())
            }
        };

        let mut builder = tauri::WebviewWindowBuilder::new(get_app_handle(), native_label, url)
            .title(title)
            .devtools(crate::utils::webview_security::are_devtools_authorized())
            .transparent(true)
            .visible(false);

        if matches!(
            widget.preset,
            WidgetPreset::Desktop | WidgetPreset::Overlay | WidgetPreset::Popup
        ) {
            builder = builder
                .decorations(false)
                .shadow(false)
                .skip_taskbar(true)
                .minimizable(false)
                .maximizable(false)
                .closable(false);
        } else if widget.id == WidgetId::known_settings() {
            // Settings uses a custom React header bar; disable native decorations
            // from creation so startup/reload never flashes a WS_CAPTION frame.
            builder = builder.decorations(false);
        }

        if matches!(widget.preset, WidgetPreset::Desktop | WidgetPreset::Overlay) {
            builder = builder.focusable(false).focused(false);
        }

        match widget.preset {
            WidgetPreset::Desktop => {
                builder = builder.always_on_bottom(true).resizable(false);
            }
            WidgetPreset::Overlay => {
                // the window manager overlay is not topmost, its z-order is handled by the wm hook
                let always_on_top = widget.id != WidgetId::known_wm();
                // Overlay windows (the N-Pilot flyout, dock, popups) are
                // content-autosized via the presentation coordinator
                // (`contentHeightCssPx` / `SetSelfPosition`). `resizable(false)`
                // strips WS_THICKFRAME/WS_SIZEBOX, and Windows then rejects ANY
                // programmatic size change (`set_size`/SetWindowPos) — locking the
                // flyout at its small creation size and making the whole
                // autoscale pipeline silently no-op (measured content height is
                // never applied). `decorations(false)` (above) already removes the
                // user-facing resize affordance, so keeping the window resizable is
                // invisible to the user but required for the autosize to converge.
                builder = builder.always_on_top(always_on_top).resizable(true);
            }
            WidgetPreset::Popup => {
                // Popup windows are content-autosized (`autoSizeByContent`), which
                // requires programmatic resizing. `resizable(false)` removes the
                // WS_THICKFRAME/WS_SIZEBOX style, and Windows then rejects ANY size
                // change (SetWindowPos/set_size) — locking the window at its
                // creation size (full monitor) so the geometry gate always fails.
                // `decorations(false)` already removes the user-facing resize
                // affordance, so keeping the window resizable is invisible to the
                // user but required for the autosize pipeline to converge.
                //
                // `focusable(false)`/`focused(false)` (WS_EX_NOACTIVATE): the popup
                // must not steal foreground keyboard focus when it shows — a hover
                // preview that takes focus makes the dock's `isThisWebviewFocused`
                // flip false, which (with HideMode) hides the dock, and the preview
                // then hides on focus loss, producing a hide/reload loop. Pointer
                // input still works with WS_EX_NOACTIVATE; only keyboard foreground
                // is not taken.
                builder = builder
                    .inner_size(1.0, 1.0)
                    .always_on_top(true)
                    .resizable(true)
                    .focusable(false)
                    .focused(false);
            }
            _ => {}
        }

        if let Some(owner) = owner_hwnd {
            // SAFETY: HWND in windows 0.61 (tauri) and 0.62 (ours) share the same memory layout
            #[allow(clippy::missing_transmute_annotations)]
            {
                builder = builder.owner_raw(unsafe { std::mem::transmute(owner) });
            }
        }

        let window = builder
            // Wry silently denies new windows if no handler is set, so `target="_blank"` links
            // and `window.open` do nothing. Open external web/mail/tel links via the OS handler.
            .on_new_window(|url, _features| {
                if matches!(url.scheme(), "http" | "https" | "mailto" | "tel") {
                    WindowsApi::execute(url.to_string(), None, None, false).log_error();
                }
                tauri::webview::NewWindowResponse::Deny
            })
            .data_directory(args.data_directory())
            .additional_browser_args(&args.to_string())
            .build()?;

        // Widgets handle their own show/hide animations, avoid the ones from the system.
        //
        // A MISSING HANDLE MEANS THE WEBVIEW DID NOT REALLY COME UP. WebView2
        // reports creation success while the controller fails (0x8007139F); the
        // window is then a zombie: it never reaches Ready, the loader reloads it
        // forever (@seelen/tooltip loop) and its buttons/invokes hang.
        // Returning Err here is CORRECT: the caller releases the stale label
        // (release_stale_window) and retries — the boot itself is already
        // non-blocking, so this can never black the desktop.
        match window.hwnd() {
            Ok(hwnd) => {
                let native_hwnd = HWND(hwnd.0);
                let skip_taskbar = matches!(
                    widget.preset,
                    WidgetPreset::Desktop | WidgetPreset::Overlay | WidgetPreset::Popup
                );
                WindowsApi::guard_taskbar_restart_deadlock_on_window(&window, skip_taskbar);
                WindowsApi::set_system_transitions_disabled(native_hwnd, true).log_error();
                if skip_taskbar {
                    // Suppress Windows 11 DWM 1px native window border and native corner
                    // ring on all frameless widgets (prevents ugly border flashes on
                    // secondary monitors / transparent overlays / popups).
                    WindowsApi::set_border_none(native_hwnd).log_error();
                    WindowsApi::set_corner_preference_none(native_hwnd).log_error();

                    use windows::Win32::UI::WindowsAndMessaging::{
                        GWL_STYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                        SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_CAPTION,
                        WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
                    };
                    let mut style = WindowsApi::get_styles(native_hwnd);
                    style &= !(WS_CAPTION | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU);
                    if matches!(widget.preset, WidgetPreset::Desktop | WidgetPreset::Overlay) {
                        style &= !WS_THICKFRAME;
                    }
                    if matches!(widget.preset, WidgetPreset::Overlay | WidgetPreset::Popup) {
                        WindowsApi::ensure_overlay_non_occluding(native_hwnd);
                        let hwnd_raw = native_hwnd.0 as isize;
                        let _ = window.run_on_main_thread(move || {
                            WindowsApi::install_non_occluding_overlay_guard(HWND(hwnd_raw as *mut _));
                        });
                    }
                    unsafe {
                        SetWindowLongPtrW(native_hwnd, GWL_STYLE, style.0 as isize);
                        let _ = SetWindowPos(
                            native_hwnd,
                            None,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE
                                | SWP_NOSIZE
                                | SWP_NOZORDER
                                | SWP_NOACTIVATE
                                | SWP_FRAMECHANGED,
                        );
                    }
                }
            }
            Err(err) => {
                log::warn!(
                    "{label}: webview has no native handle after creation ({err}); \
                     failing so the loader can clean up and retry"
                );
                return Err(format!("{label}: webview handle unavailable ({err})").into());
            }
        }
        crate::utils::webview_security::enforce_webview_inspector_policy(&window);
        install_media_permission_handler(&window, &format!("{label}"));
        if matches!(
            widget.id.as_str(),
            "@seelen/weg" | "@seelen/apps-menu" | "@seelen/weg-preview"
        ) {
            if let Ok(hwnd) = window.hwnd() {
                crate::modules::power_optimization::responsiveness::register_hot_surface_hwnd(
                    HWND(hwnd.0),
                );
            }
            crate::widgets::popups::coordinator::ensure_pointer_observer();
            if widget.id.as_str() == "@seelen/weg-preview" {
                crate::widgets::weg::dwm_thumbnails::warm_host();
            }
        }
        crate::modules::power_optimization::responsiveness::boost_webviews_now();
        start_z_order_guard();
        Ok(Self(window))
    }

    #[allow(dead_code)]
    pub fn reload(&self) {
        self.0.reload().log_error();
    }

    /// Handle to the underlying webview, cheap to clone, safe to hold outside
    /// this struct's lifetime (unlike `WidgetWebview` itself, which destroys the
    /// native window on drop).
    pub fn handle(&self) -> tauri::WebviewWindow {
        self.0.clone()
    }
}

const WINUI_WINDOW_CLASS: &str = "WinUIDesktopWin32WindowClass";

/// Starts the OS workaround that keeps topmost widgets z-order healthy when third-party
/// WinUI 3 apps (`WinUIDesktopWin32WindowClass`) corrupt global `WS_EX_TOPMOST` stacking
/// (microsoft/microsoft-ui-xaml#9990 / Seelen UI #2020). Safe to call multiple times.
pub fn start_z_order_guard() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        HookManager::subscribe(|(event, origin)| {
            if event == WinEvent::ObjectCreate && origin.class() == WINUI_WINDOW_CLASS {
                restore_broken_topmost();
            }
        });
    });
}

fn restore_broken_topmost() {
    let mut pending: Vec<HWND> = get_app_handle()
        .webview_windows()
        .values()
        .filter_map(|webview| webview.hwnd().ok().map(|h| HWND(h.0)))
        .filter(|hwnd| {
            WindowsApi::is_window_visible(*hwnd)
                && WindowsApi::get_ex_styles(*hwnd).contains(WS_EX_TOPMOST)
        })
        .collect();

    if pending.is_empty() {
        crate::widgets::weg::dwm_thumbnails::restack_behind_preview_if_visible();
        return;
    }

    // Single walk of the z-order from top to bottom until all our topmost widgets are found.
    let mut ordered = Vec::with_capacity(pending.len());
    let mut current = unsafe { GetTopWindow(None) }.ok();
    while let Some(hwnd) = current {
        if hwnd.is_invalid() {
            break;
        }
        if let Some(idx) = pending.iter().position(|w| *w == hwnd) {
            pending.swap_remove(idx);
            ordered.push(hwnd);
            if pending.is_empty() {
                break;
            }
        }
        current = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
    }
    // Any remaining topmost widget missed by the walk still gets restored first (lowest).
    for hwnd in pending {
        ordered.push(hwnd);
    }

    log::debug!("WinUI 3 window created, restoring topmost widgets");
    // Bottom to top so the originally highest widget ends on top again.
    for hwnd in ordered.into_iter().rev() {
        WindowsApi::set_z_order(hwnd, HWND_TOPMOST).log_error();
    }

    // Keep `NaiDwmPreviewHost` topmost and directly behind `@seelen/weg-preview`.
    crate::widgets::weg::dwm_thumbnails::restack_behind_preview_if_visible();
}

/// Forces the WebView2 renderer to react as if the OS was under memory pressure,
/// via the same CDP call DevTools issues internally. Unlike `window.gc()`, this
/// actually makes V8/Blink release freed pages back to the OS, because real pressure
/// almost never reaches an individual background widget when the system overall has
/// plenty of RAM free.
pub fn simulate_memory_pressure(webview: &tauri::WebviewWindow) {
    if webview.is_focused().unwrap_or(false) {
        return;
    }

    webview
        .with_webview(|platform_webview| {
            let controller = platform_webview.controller();
            let core_webview = match unsafe { controller.CoreWebView2() } {
                Ok(core_webview) => core_webview,
                Err(err) => {
                    log::warn!("Failed to get ICoreWebView2 for memory pressure simulation: {err}");
                    return;
                }
            };

            // Fire-and-forget async CDP call: NEVER block the UI thread inside
            // `wait_for_async_operation` (nested `CoWaitForMultipleHandles`).
            // If the renderer crashes or hangs while the call is in flight, a
            // synchronous wait wedges the entire NAI OS main UI thread forever.
            // Must use webview2-com's own string helper (windows 0.61 vs 0.62).
            let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(
                Box::new(|error_code, _result| {
                    if let Err(err) = error_code {
                        log::debug!("Memory.simulatePressureNotification completed with error: {err:?}");
                    }
                    Ok(())
                }),
            );
            let method = webview2_com::CoTaskMemPWSTR::from("Memory.simulatePressureNotification");
            let params = webview2_com::CoTaskMemPWSTR::from(r#"{"level":"critical"}"#);
            if let Err(err) = unsafe {
                core_webview.CallDevToolsProtocolMethod(
                    *method.as_ref().as_pcwstr(),
                    *params.as_ref().as_pcwstr(),
                    &handler,
                )
            } {
                log::warn!("Memory.simulatePressureNotification dispatch failed: {err:?}");
            }
        })
        .log_error();
}

/// Auto-allow microphone for our own trusted widget webviews.
///
/// WebView2 asks the host for every `getUserMedia` origin unless the host
/// answers `PermissionRequested`. With no handler it shows a browser consent
/// prompt; the user's "Allow" is not a durable host grant, so the mic prompt
/// reappeared on every flyout/dock take. These webviews only load local NAI
/// assets (the trust boundary is the widget capability + CSP), so granting the
/// microphone here is the correct host-level answer. Camera and other
/// permission kinds are untouched.
pub(crate) fn install_media_permission_handler(window: &tauri::WebviewWindow, label: &str) {
    // `with_webview` requires a 'static callback; own the log label.
    let label = label.to_string();
    window
        .with_webview(move |platform_webview| {
            let controller = platform_webview.controller();
            let core = match unsafe { controller.CoreWebView2() } {
                Ok(core) => core,
                Err(err) => {
                    log::warn!("{label}: cannot install microphone permission handler: {err}");
                    return;
                }
            };
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
                COREWEBVIEW2_PERMISSION_STATE_ALLOW,
            };
            let handler = webview2_com::PermissionRequestedEventHandler::create(Box::new(
                |_sender, args| {
                    if let Some(args) = args {
                        // PermissionKind is an out-parameter in the WebView2 COM
                        // binding (it returns Result<()> and writes the kind).
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND(0);
                        if unsafe { args.PermissionKind(&mut kind as *mut _) }.is_ok()
                            && kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                        {
                            unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)? };
                        }
                    }
                    Ok(())
                },
            ));
            let mut token = 0i64;
            if let Err(err) = unsafe { core.add_PermissionRequested(&handler, &mut token) } {
                log::warn!("{label}: microphone permission handler not registered: {err}");
            }
        })
        .log_error();
}

/// Listen for WebView2 renderer / browser / GPU process failures and trigger
/// clean pod recreation off the UI thread.
///
/// Without this handler a dead WebView2 controller sits as a zombie: calling
/// `reload()` on a dead controller is a no-op, causing mount watchdogs to
/// exhaust retries and spuriously roll back healthy package overlays.
pub(crate) fn install_process_failed_handler(
    window: &tauri::WebviewWindow,
    label: WidgetWebviewLabel,
    pod_id: u64,
) {
    let log_label = label.decoded.clone();
    window
        .with_webview(move |platform_webview| {
            let controller = platform_webview.controller();
            let core = match unsafe { controller.CoreWebView2() } {
                Ok(core) => core,
                Err(err) => {
                    log::warn!("{log_label}: cannot install ProcessFailed handler: {err}");
                    return;
                }
            };
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                COREWEBVIEW2_PROCESS_FAILED_KIND,
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
                COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
                COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
            };
            let label_for_cb = label.clone();
            let handler = webview2_com::ProcessFailedEventHandler::create(Box::new(
                move |_sender, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
                    if let Some(args) = args {
                        let _ = unsafe { args.ProcessFailedKind(&mut kind as *mut _) };
                    }
                    let fatal_to_controller = matches!(
                        kind,
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED
                    );
                    log::warn!(
                        "{}: WebView2 ProcessFailed (kind={}, pod_id={}, recreate={})",
                        label_for_cb.decoded,
                        kind.0,
                        pod_id,
                        fatal_to_controller
                    );
                    if fatal_to_controller {
                        let label_bg = label_for_cb.clone();
                        let kind_code = kind.0;
                        std::thread::spawn(move || {
                            crate::widgets::loader::WidgetPod::recreate_after_process_failed(
                                &label_bg,
                                pod_id,
                                kind_code,
                            );
                        });
                    }
                    Ok(())
                },
            ));
            let mut token = 0i64;
            if let Err(err) = unsafe { core.add_ProcessFailed(&handler, &mut token) } {
                log::warn!("{log_label}: ProcessFailed handler not registered: {err}");
            }
        })
        .log_error();
}

impl Drop for WidgetWebview {
    fn drop(&mut self) {
        // Only destroy if Tauri's manager still holds the window. When
        // WindowEvent::Destroyed fires, Tauri has already removed it from the
        // manager (get_webview_window returns None), so calling destroy() again
        // would cause re-entrant ZwUserDestroyWindow → FATAL_USER_CALLBACK_EXCEPTION.
        let label = self.0.label().to_owned();
        if get_app_handle().get_webview_window(&label).is_some() {
            let _ = self.0.destroy();
        }
    }
}

// =============================================================================

#[derive(Debug, Clone)]
pub struct WidgetWebviewLabel {
    /// this should be used as the real webview label
    pub raw: String,
    /// this is the decoded label, useful for debugging and logging
    pub decoded: String,
    /// widget id from this label was created
    pub widget_id: WidgetId,
    pub monitor_id: Option<MonitorId>,
    pub instance_id: Option<uuid::Uuid>,
}

// Identity is the WIDGET INSTANCE, not the raw string. A recovered pod may run
// under a unique `?retry=` native label; commands that derive the label from
// the live webview must still resolve to the same pod (status, triggers,
// pending triggers). The raw string remains the native lookup key; the map key
// is the stable identity below.
impl PartialEq for WidgetWebviewLabel {
    fn eq(&self, other: &Self) -> bool {
        self.widget_id == other.widget_id
            && self.monitor_id == other.monitor_id
            && self.instance_id == other.instance_id
    }
}

impl Eq for WidgetWebviewLabel {}

impl std::hash::Hash for WidgetWebviewLabel {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.widget_id.hash(state);
        self.monitor_id.hash(state);
        self.instance_id.hash(state);
    }
}

impl WidgetWebviewLabel {
    pub fn new(
        widget_id: &WidgetId,
        monitor_id: Option<&str>,
        instance_id: Option<&uuid::Uuid>,
    ) -> Self {
        let mut label = widget_id.to_string();
        let with_monitor_id = monitor_id.is_some();
        let with_instance_id = instance_id.is_some();
        if with_monitor_id || with_instance_id {
            label.push('?');
        }

        if let Some(monitor_id) = monitor_id {
            label.push_str(&format!("monitorId={}", urlencoding::encode(monitor_id)));
        }

        if let Some(instance_id) = instance_id {
            if with_monitor_id {
                label.push('&');
            }
            label.push_str(&format!(
                "instanceId={}",
                urlencoding::encode(&instance_id.to_string())
            ));
        }

        Self {
            raw: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&label),
            decoded: label,
            widget_id: widget_id.clone(),
            monitor_id: monitor_id.map(MonitorId::from),
            instance_id: instance_id.cloned(),
        }
    }

    /// True when this window label belongs to the given widget (monitor /
    /// instance variants and `retry=` variants included).
    pub fn is_widget(&self, expected: &WidgetId) -> bool {
        &self.widget_id == expected
    }

    pub fn try_from_raw(raw: &str) -> Result<Self> {
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw)?;
        let decoded = String::from_utf8(decoded)?;

        let mut parts = decoded.splitn(2, '?');
        let widget_id = WidgetId::from(parts.next().expect("Invalid label"));

        let mut monitor_id = None;
        let mut instance_id = None;
        if let Some(query) = parts.next() {
            for param in query.split('&') {
                if let Some(value) = param.strip_prefix("monitorId=") {
                    let decoded_value = urlencoding::decode(value).unwrap_or_default();
                    monitor_id = Some(MonitorId::from(decoded_value.as_ref()));
                } else if let Some(value) = param.strip_prefix("instanceId=") {
                    let decoded_value = urlencoding::decode(value).unwrap_or_default();
                    instance_id = decoded_value.parse::<uuid::Uuid>().ok();
                }
            }
        }

        Ok(Self {
            raw: raw.to_string(),
            decoded,
            widget_id,
            monitor_id,
            instance_id,
        })
    }
}

impl std::fmt::Display for WidgetWebviewLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.decoded)
    }
}

// =============================================================================

pub struct WebviewArgs {
    args: Vec<String>,
    with_gpu: bool,
    unstable: bool,
}

impl WebviewArgs {
    const BASE_ARGS: &[&str] = &[
        // `UseEcoQoSForBackgroundProcess`: Chromium enables Windows 11 EcoQoS
        // (efficient cores + reduced clock) for every renderer below
        // `kUserBlocking`. Shell webviews are visible but never focused, so a
        // Dock/Fancy Toolbar renderer lands in `kUserVisible` and stays
        // EcoQoS-throttled for its whole life: on a loaded machine its clicks
        // are only serviced when the CPU is idle (>20 s stalls). Disable it so
        // shell renderers never enter the efficiency path.
        "--disable-features=translate,msWebOOUI,msPdfOOUI,msSmartScreenProtection,RendererAppContainer,BackForwardCache,InterestCohort,SharedArrayBuffer,CalculateNativeWinOcclusion,OptimizationHints,AutofillServerCommunication,PaintHolding,UseEcoQoSForBackgroundProcess",
        "--no-first-run",
        "--disable-site-isolation-trials",
        "--disk-cache-size=0",
        "--disable-application-cache",
        "--media-cache-size=0",
        "--disable-extensions",
        "--disable-component-extensions-with-background-pages",
        "--disable-ipc-flooding-protection",
        "--disable-breakpad",
        "--disable-crash-reporter",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        // prevents the browser from lowering the CPU priority of invisible windows, oposite of what we want
        // "--disable-renderer-backgrounding"
        "--disable-sync",
        "--no-pings",
        // maybe causes more resources than it reduces
        // "--aggressive-cache-discard",
    ];

    const GPU_ARGS: &[&str] = &[
        "--enable-gpu",
        "--enable-accelerated-video-decode",
        "--enable-gpu-rasterization",
        "--enable-zero-copy",
        "--enable-native-gpu-memory-buffers",
        "--enable-oop-rasterization",
        "--use-angle=d3d11", // Media Foundation + DXVA + D3D11 in windows is the most optimized
    ];

    const PERFORMANCE_ARGS: &[&str] = &[
        // unstable flag that causes more issues than it solves
        // "--enable-low-end-device-mode",
        // this completely removes the gpu process
        "--in-process-gpu",
        "--disable-gpu",
        "--disable-gpu-compositing",
        "--disable-gpu-shader-disk-cache",
        "--disable-accelerated-video-encode",
        "--disable-gpu-rasterization",
        "--disable-software-rasterizer",
    ];

    const UNSTABLE_OPTIMIZATIONS: &[&str] = &[
        // this reduces ram usage but if a widget crashes it will crash
        // all widgets with the same loader, so it's not worth it
        "--process-per-site",
    ];

    pub fn create(with_gpu: bool, unstable_optimizations: bool) -> Self {
        let mut args: Vec<String> = Self::BASE_ARGS.iter().map(|s| s.to_string()).collect();

        if with_gpu {
            args.extend(Self::GPU_ARGS.iter().map(|s| s.to_string()));
        } else {
            args.extend(Self::PERFORMANCE_ARGS.iter().map(|s| s.to_string()));
        };

        if unstable_optimizations {
            args.extend(Self::UNSTABLE_OPTIMIZATIONS.iter().map(|s| s.to_string()));
        }

        Self {
            args,
            with_gpu,
            unstable: unstable_optimizations,
        }
    }

    pub fn data_directory(&self) -> PathBuf {
        let foldername = match (self.with_gpu, self.unstable) {
            (true, true) => "gpu-unstable",
            (true, false) => "gpu",
            (false, true) => "no-gpu-unstable",
            (false, false) => "no-gpu",
        };

        SEELEN_COMMON.app_cache_dir().join(foldername)
    }
}

impl std::fmt::Display for WebviewArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.args.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared fixed vector with the frontend mirror of this encoding
    /// (`instanceWebviewLabel` in src/ui/svelte/weg/state/popupLabels.ts and its
    /// `popupLabels.test.ts`). The dock addresses context menu instances by this
    /// label from JavaScript (`emitTo(label, "close-context-menu-chain")`); if the
    /// label format changes here, the TS mirror and both tests must change too,
    /// otherwise hard-gated dock menus silently become uncloseable.
    #[test]
    fn widget_webview_label_matches_frontend_mirror() {
        let instance_id = uuid::Uuid::parse_str("6f1c2d3e-4a5b-4c6d-8e9f-0a1b2c3d4e5f").unwrap();
        let label = WidgetWebviewLabel::new(
            &WidgetId::from("@seelen/context-menu"),
            None,
            Some(&instance_id),
        );
        assert_eq!(
            label.decoded,
            "@seelen/context-menu?instanceId=6f1c2d3e-4a5b-4c6d-8e9f-0a1b2c3d4e5f"
        );
        assert_eq!(
            label.raw,
            "QHNlZWxlbi9jb250ZXh0LW1lbnU_aW5zdGFuY2VJZD02ZjFjMmQzZS00YTViLTRjNmQtOGU5Zi0wYTFiMmMzZDRlNWY"
        );
        // the raw label round-trips through the parser used for incoming webviews
        let parsed = WidgetWebviewLabel::try_from_raw(&label.raw).unwrap();
        assert_eq!(parsed.widget_id, label.widget_id);
        assert_eq!(parsed.instance_id, Some(instance_id));
        assert_eq!(parsed.monitor_id, None);
    }

    /// Regression guard for the shell-freeze fix: every widget WebView2
    /// environment must opt out of Chromium's Windows 11 EcoQoS downclocking.
    /// The Dock/Fancy Toolbar are visible but never focused (`kUserVisible`),
    /// so without this flag their renderers stay on efficient cores and their
    /// clicks stall for seconds while the machine is loaded.
    #[test]
    fn widget_webviews_disable_ecoos() {
        for with_gpu in [true, false] {
            let args = WebviewArgs::create(with_gpu, false).to_string();
            assert!(
                args.contains("UseEcoQoSForBackgroundProcess"),
                "widget webviews must disable Chromium EcoQoS (gpu={with_gpu})"
            );
        }
    }
}
