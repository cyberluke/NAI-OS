use std::{collections::HashMap, sync::Once};

use slu_ipc::messages::SvcAction;
use windows::Win32::UI::WindowsAndMessaging::SW_NORMAL;

use crate::{
    app::emit_to_webviews,
    cli::ServicePipe,
    error::Result,
    state::application::{FULL_STATE, performance::PERFORMANCE_MODE},
    widgets::window_manager::state_v2::{TwmState, WM_STATE},
    windows_api::{WindowsApi, window::Window},
};
use seelen_core::{
    handlers::SeelenEvent,
    rect::Rect,
    state::{PerformanceMode, TwmGlobalRuntimeTree},
};

/// Adds the shadow offset to `rect`, unmaximizing `window` first if needed. Returns `None` if
/// the window is currently in a state that shouldn't be repositioned (closed, minimized, or
/// being dragged by the user).
fn desired_rect_for(window: &Window, rect: &Rect) -> Result<Option<Rect>> {
    if !window.is_window() || window.is_minimized() || window.is_dragging() {
        return Ok(None);
    }

    if window.is_maximized() {
        window.show_window(SW_NORMAL)?; // unmaximize
    }

    if window.is_frame().unwrap_or(false) {
        return Ok(Some(rect.clone()));
    }

    let shadow = WindowsApi::shadow_rect(window.hwnd())?;
    Ok(Some(Rect {
        top: rect.top + shadow.top,
        left: rect.left + shadow.left,
        right: rect.right + shadow.right,
        bottom: rect.bottom + shadow.bottom,
    }))
}

/// Immediately requests `window` be moved to `rect`, bypassing the batched layout-render path
/// used by `set_app_windows_positions`. Each window now animates independently on the service
/// side, so there is no longer a need to defer/batch a single ad-hoc reposition (e.g. floating
/// a window) until the next full layout render.
///
/// Does not touch `WM_STATE`, unlike `set_app_windows_positions` — this is called from places
/// that may already be holding the (non-reentrant) `WM_STATE` lock (e.g. `TwmState` methods).
pub fn set_app_window_position(window: &Window, rect: Rect) -> Result<()> {
    let Some(desired_rect) = desired_rect_for(window, &rect)? else {
        return Ok(());
    };

    let state = FULL_STATE.load();
    let perf_mode = PERFORMANCE_MODE.load();
    let place_animated =
        state.settings.by_widget.wm.animations.enabled && perf_mode == PerformanceMode::Disabled;

    let mut list = HashMap::new();
    list.insert(window.address(), desired_rect);

    ServicePipe::request(SvcAction::DeferWindowPositions {
        list,
        animated: place_animated,
        animation_duration: state.settings.by_widget.wm.animations.duration_ms,
        easing: state.settings.by_widget.wm.animations.ease_function.clone(),
    })?;
    Ok(())
}

impl crate::tauri_handlers::Handlers {
    pub fn wm_get_render_tree() -> TwmGlobalRuntimeTree {
        static TAURI_EVENT_REGISTRATION: Once = Once::new();
        TAURI_EVENT_REGISTRATION.call_once(|| {
            TwmState::subscribe(|_event| {
                let guard = WM_STATE.lock();
                guard.restore_stacks();
                emit_to_webviews(SeelenEvent::WMTreeChanged, &guard.state);
            });
        });

        WM_STATE.lock().state.clone()
    }

    pub fn set_app_windows_positions(positions: HashMap<isize, Rect>) -> Result<()> {
        log::trace!(
            "set_app_windows_positions called with {} positions",
            positions.len()
        );

        let mut list = HashMap::new();

        for (hwnd, rect) in &positions {
            let window = Window::from(*hwnd);
            if let Some(desired_rect) = desired_rect_for(&window, rect)? {
                list.insert(*hwnd, desired_rect);
            }
        }

        let state = FULL_STATE.load();
        let perf_mode = PERFORMANCE_MODE.load();
        let place_animated = state.settings.by_widget.wm.animations.enabled
            && perf_mode == PerformanceMode::Disabled;

        // Store inner (pre-shadow) rects — must match Window::inner_rect() used in comparisons.
        {
            let mut state = WM_STATE.lock();
            for hwnd in list.keys() {
                if let Some(rect) = positions.get(hwnd) {
                    state.set_cached_node_rect(*hwnd, rect.clone());
                }
            }
        }

        ServicePipe::request(SvcAction::DeferWindowPositions {
            list,
            animated: place_animated,
            animation_duration: state.settings.by_widget.wm.animations.duration_ms,
            easing: state.settings.by_widget.wm.animations.ease_function.clone(),
        })?;
        Ok(())
    }

    pub fn wm_set_stack_active_window(hwnd: isize) -> Result<()> {
        let window = Window::from(hwnd);
        if !window.is_window() {
            return Ok(());
        }
        WM_STATE.lock().set_stack_active_window(&window)?;
        Ok(())
    }

    /// TODO delete this is used only by webview, but this should use self_focus command.
    pub fn request_focus(hwnd: isize) -> Result<()> {
        let window = Window::from(hwnd);
        if !window.is_window() {
            return Ok(());
        }
        window.focus()?;
        Ok(())
    }

    /// Give a window genuine OS keyboard focus. Overlay/Desktop widgets are
    /// created `WS_EX_NOACTIVATE` (see `webview.rs` `focusable(false)`), so a
    /// plain `request_focus` can activate them visually but they can never
    /// become the keyboard-focus target — clicks show a focus border but typed
    /// keystrokes go elsewhere (the N-Pilot "field never accepts typing" bug).
    /// This clears the no-activate style then focuses, so the widget's inputs
    /// can actually receive typing. Used only by surfaces that demand input
    /// (N-Pilot flyout), never by hover popups (which must not steal focus).
    ///
    /// The HWND is validated against the live widget registry first (review
    /// P1): keyboard focus is only granted to an actual N-Pilot flyout pod's
    /// window, never to an arbitrary HWND the renderer happens to pass in.
    pub fn request_keyboard_focus(hwnd: isize) -> Result<()> {
        let window = Window::from(hwnd);
        if !window.is_window() {
            return Ok(());
        }
        // Confirm the HWND really belongs to a live input-demanding widget pod
        // (N-Pilot flyout, Weg Dock N-Pilot composer, Apps Launcher start menu)
        // before clearing WS_EX_NOACTIVATE and granting keyboard focus.
        let mut matched_label: Option<String> = None;
        super::super::manager::WIDGET_MANAGER
            .deployments
            .for_each(|(_widget_id, deploy)| {
                if matched_label.is_some() {
                    return;
                }
                deploy.pods.for_each(|(label, pod)| {
                    if matched_label.is_none()
                        && pod.hwnd() == Some(hwnd)
                        && (label.widget_id
                            == seelen_core::resource::WidgetId::known_npilot_flyout()
                            || label.widget_id == "@seelen/apps-menu".into())
                    {
                        matched_label = Some(pod.native_raw_label());
                    }
                });
            });
        let Some(label) = matched_label else {
            return Ok(());
        };
        WindowsApi::set_window_focusable(window.hwnd(), true)?;
        WindowsApi::switch_to_window(window.hwnd());
        let _ = window.focus();
        // If Windows Foreground Lock Timeout still kept another window (e.g. VS Code)
        // in foreground, escalate via our privileged service so keyboard input genuinely
        // lands inside the overlay instead of leaking into the previous foreground app.
        if WindowsApi::get_foreground_window() != window.hwnd() {
            let _ = ServicePipe::request_sync(SvcAction::SetForeground(window.address()));
            WindowsApi::switch_to_window(window.hwnd());
        }
        if let Some(app) = crate::APP_HANDLE.get() {
            let app_clone = app.clone();
            let label_clone = label.clone();
            let hwnd_raw = window.address();
            let _ = app.run_on_main_thread(move || {
                let native = windows::Win32::Foundation::HWND(hwnd_raw as *mut std::ffi::c_void);
                let _ = WindowsApi::set_window_focusable(native, true);
                WindowsApi::switch_to_window(native);
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow(native);
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(native));
                }
                if let Some(wv) = tauri::Manager::get_webview_window(&app_clone, &label_clone) {
                    let _ = wv.set_focus();
                }
            });
            if let Some(wv) = tauri::Manager::get_webview_window(app, &label) {
                let _ = wv.set_focus();
            }
        }
        Ok(())
    }
}
