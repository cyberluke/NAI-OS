//! Exclusive popup session ownership for the "system panel" group and context menus.
//!
//! Ensures at most one system popup / toolbar context menu is visible at a time,
//! dismisses on the first outside click (`WH_MOUSE_LL`), and guarantees that clicking
//! the same toolbar module a second time deterministically closes the popup without
//! close-then-reopen races regardless of click hold duration or `customArgs`.

use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use seelen_core::{Point, handlers::SeelenEvent, resource::WidgetId};
use tauri::{Emitter, Manager};

use crate::{
    app::get_app_handle,
    error::ResultLogExt,
    utils::spawn_named_thread,
    windows_api::{event_window::IS_INTERACTIVE_SESSION, window::Window},
};

const SYSTEM_PANEL_IDS: &[&str] = &[
    "@seelen/system-tray",
    "@seelen/quick-settings",
    "@seelen/notifications",
    "@seelen/network-popup",
    "@seelen/bluetooth-popup",
    "@seelen/calendar-popup",
    "@seelen/power-menu",
    "@seelen/media-popup",
    "@seelen/keyboard-selector",
    "@seelen/user-menu",
    "@seelen/context-menu",
    "@seelen/download-manager",
];

/// Window after pointer button RELEASE during which the trailing DOM `onclick` /
/// `oncontextmenu` IPC from the very press that outside-dismissed the popup is
/// recognized as part of that dismissal and suppressed.
const POST_RELEASE_DEDUPE_WINDOW: Duration = Duration::from_millis(280);

/// Guard after opening a panel so the opening click itself never outside-dismisses it.
const OPEN_GUARD_WINDOW: Duration = Duration::from_millis(160);

static POINTER_BUTTON_HELD: AtomicBool = AtomicBool::new(false);

fn is_system_panel(id: &WidgetId) -> bool {
    SYSTEM_PANEL_IDS.iter().any(|s| *s == id.as_str())
}

#[derive(Clone)]
pub(crate) struct ActivePanel {
    widget_id: WidgetId,
    instance_id: Option<String>,
    label_raw: String,
    hwnd: Option<isize>,
    session: u64,
    opened_at: Instant,
}

#[derive(Clone)]
struct DismissedRecord {
    at: Instant,
    instance_id: Option<String>,
    while_button_held: bool,
}

pub enum Arbitration {
    NotOwned,
    Supersede(Box<ActivePanel>),
    Clear,
    Suppressed,
}

pub struct PopupSessionCoordinator {
    active: Mutex<Option<ActivePanel>>,
    recently_dismissed: Mutex<HashMap<WidgetId, DismissedRecord>>,
    session_counter: AtomicU64,
    started: Mutex<bool>,
}

pub static COORDINATOR: LazyLock<PopupSessionCoordinator> =
    LazyLock::new(PopupSessionCoordinator::new);

fn resolve_panel_hwnd(label_raw: &str, cached: Option<isize>) -> Option<isize> {
    if let Some(h) = cached
        && Window::from(h).is_window()
    {
        return Some(h);
    }
    get_app_handle()
        .get_webview_window(label_raw)
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as isize)
}

fn is_panel_currently_visible(panel: &ActivePanel) -> bool {
    if let Some(hwnd) = resolve_panel_hwnd(&panel.label_raw, panel.hwnd) {
        let w = Window::from(hwnd);
        if w.is_window() {
            return w.is_visible();
        }
    }
    get_app_handle()
        .get_webview_window(&panel.label_raw)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}

fn same_logical_target(
    prev_widget: &WidgetId,
    prev_instance: Option<&str>,
    next_widget: &WidgetId,
    next_instance: Option<&str>,
) -> bool {
    if prev_widget != next_widget {
        return false;
    }
    if next_widget.as_str() == "@seelen/context-menu" {
        return prev_instance == next_instance;
    }
    true
}

impl PopupSessionCoordinator {
    fn new() -> Self {
        Self {
            active: Mutex::new(None),
            recently_dismissed: Mutex::new(HashMap::new()),
            session_counter: AtomicU64::new(0),
            started: Mutex::new(false),
        }
    }

    fn next_session(&self) -> u64 {
        self.session_counter
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
    }

    fn on_pointer_released(&self) {
        let now = Instant::now();
        let mut recents = self
            .recently_dismissed
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for rec in recents.values_mut() {
            if rec.while_button_held {
                rec.at = now;
                rec.while_button_held = false;
            }
        }
    }

    pub fn arbitrate_trigger(
        &self,
        widget_id: &WidgetId,
        instance_id: Option<&str>,
        label_raw: &str,
        hwnd: Option<isize>,
    ) -> Arbitration {
        if !is_system_panel(widget_id) {
            return Arbitration::NotOwned;
        }

        // Suppress trailing DOM `onclick` / `oncontextmenu` of the exact click that
        // just outside-dismissed the same logical target (even if the user held the
        // mouse button down for >150ms before releasing).
        {
            let held = POINTER_BUTTON_HELD.load(Ordering::Acquire);
            let mut recents = self
                .recently_dismissed
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(rec) = recents.get(widget_id).cloned() {
                let within_window =
                    rec.while_button_held || held || rec.at.elapsed() < POST_RELEASE_DEDUPE_WINDOW;
                let same_target = same_logical_target(
                    widget_id,
                    rec.instance_id.as_deref(),
                    widget_id,
                    instance_id,
                );
                recents.remove(widget_id);
                if within_window && same_target {
                    return Arbitration::Suppressed;
                }
            }
        }

        let session = self.next_session();
        let existing = {
            let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };

        match existing {
            None => {
                let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(ActivePanel {
                    widget_id: widget_id.clone(),
                    instance_id: instance_id.map(str::to_string),
                    label_raw: label_raw.to_string(),
                    hwnd,
                    session,
                    opened_at: Instant::now(),
                });
                Arbitration::Clear
            }
            Some(prev) if prev.widget_id == *widget_id => {
                // If the popup already hid itself (Escape / menu item click), open fresh.
                let still_visible = is_panel_currently_visible(&prev);
                let same_inst = same_logical_target(
                    &prev.widget_id,
                    prev.instance_id.as_deref(),
                    widget_id,
                    instance_id,
                );
                if still_visible && same_inst {
                    // Deterministic second-click toggle: close it right here so popups
                    // carrying `customArgs` / `desiredPosition` / `instanceId` never stick!
                    self.dismiss_panel(&prev, "self-toggle");
                    Arbitration::Suppressed
                } else {
                    let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
                    *guard = Some(ActivePanel {
                        widget_id: widget_id.clone(),
                        instance_id: instance_id.map(str::to_string),
                        label_raw: label_raw.to_string(),
                        hwnd: hwnd.or(prev.hwnd),
                        session,
                        opened_at: Instant::now(),
                    });
                    Arbitration::Clear
                }
            }
            Some(prev) => {
                let prev_visible = is_panel_currently_visible(&prev);
                {
                    let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
                    *guard = Some(ActivePanel {
                        widget_id: widget_id.clone(),
                        instance_id: instance_id.map(str::to_string),
                        label_raw: label_raw.to_string(),
                        hwnd,
                        session,
                        opened_at: Instant::now(),
                    });
                }
                if prev_visible {
                    Arbitration::Supersede(Box::new(prev))
                } else {
                    Arbitration::Clear
                }
            }
        }
    }

    pub fn mark_closed(&self, label_raw: &str, session: u64) {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = guard.as_ref()
            && active.label_raw == label_raw
            && active.session == session
        {
            *guard = None;
        }
    }

    fn is_newer_session_active_on_label(&self, label_raw: &str, dismissed_session: u64) -> bool {
        let guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|a| a.label_raw == label_raw && a.session > dismissed_session)
    }

    fn panel_at_outside_point(&self, point: Point) -> Option<ActivePanel> {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let active = guard.as_mut()?;
        if !is_system_panel(&active.widget_id) {
            return None;
        }
        if active.opened_at.elapsed() < OPEN_GUARD_WINDOW {
            return None;
        }
        let hwnd = resolve_panel_hwnd(&active.label_raw, active.hwnd)?;
        active.hwnd = Some(hwnd);

        let window = Window::from(hwnd);
        if !window.is_window() || !window.is_visible() {
            let dead = active.clone();
            drop(guard);
            self.mark_closed(&dead.label_raw, dead.session);
            return None;
        }
        let Ok(rect) = window.outer_rect() else {
            return None;
        };
        if rect.contains(&point) {
            return None;
        }
        Some(active.clone())
    }

    pub fn dismiss_panel(&self, panel: &ActivePanel, reason: &str) {
        log::debug!(
            "[popup-coordinator] dismiss {} reason={reason} session={}",
            panel.widget_id,
            panel.session
        );

        if reason == "outside-click" {
            self.recently_dismissed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    panel.widget_id.clone(),
                    DismissedRecord {
                        at: Instant::now(),
                        instance_id: panel.instance_id.clone(),
                        while_button_held: POINTER_BUTTON_HELD.load(Ordering::Acquire),
                    },
                );
        }
        self.mark_closed(&panel.label_raw, panel.session);

        let app = get_app_handle();
        if let Some(window) = app.get_webview_window(&panel.label_raw) {
            let _ = window.emit(SeelenEvent::WidgetDismissed, reason.to_string());
        }

        let label_raw = panel.label_raw.clone();
        let session = panel.session;
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(220);
            while Instant::now() < deadline {
                if COORDINATOR.is_newer_session_active_on_label(&label_raw, session) {
                    return;
                }
                if let Some(window) = get_app_handle().get_webview_window(&label_raw)
                    && let Ok(visible) = window.is_visible()
                    && !visible
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(45));
            }
            if COORDINATOR.is_newer_session_active_on_label(&label_raw, session) {
                return;
            }
            if let Some(wnd) = get_app_handle().get_webview_window(&label_raw)
                && wnd.is_visible().unwrap_or(false)
            {
                let _ = wnd.hide();
            }
        });
    }

    fn ensure_pointer_observer_started(&self) {
        let mut started = self.started.lock().unwrap_or_else(|e| e.into_inner());
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let _tx = MouseHookEventBus::event_tx();
        MouseHookEventBus::subscribe(|ev| match ev {
            MouseHookEvent::Down(point) => {
                if let Some(panel) = COORDINATOR.panel_at_outside_point(point) {
                    COORDINATOR.dismiss_panel(&panel, "outside-click");
                }
            }
            MouseHookEvent::Up => {
                COORDINATOR.on_pointer_released();
            }
        });

        spawn_named_thread("PopupCoordinatorMouse", || {
            use windows::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, HHOOK, MSG, SetWindowsHookExW, TranslateMessage,
                UnhookWindowsHookEx, WH_MOUSE_LL,
            };
            use windows::Win32::{Foundation::HINSTANCE, System::LibraryLoader::GetModuleHandleW};

            crate::modules::power_optimization::responsiveness::pin_critical_input_thread();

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
                        Some(pointer_hook),
                        Some(HINSTANCE(module.0)),
                        0,
                    )
                })
            };
            let _hook = match hook {
                Ok(hook) => MouseHook(hook),
                Err(error) => {
                    log::error!("Could not install popup outside-click observer: {error}");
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
    }
}

#[derive(Clone)]
enum MouseHookEvent {
    Down(Point),
    Up,
}

struct MouseHookEventBus;
crate::event_manager!(MouseHookEventBus, MouseHookEvent);

unsafe extern "system" fn pointer_hook(
    code: i32,
    message: windows::Win32::Foundation::WPARAM,
    data: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, MSLLHOOKSTRUCT, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
        WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    if code >= 0 && IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
        let is_button_down = message.0 == WM_LBUTTONDOWN as usize
            || message.0 == WM_RBUTTONDOWN as usize
            || message.0 == WM_MBUTTONDOWN as usize;
        let is_button_up = message.0 == WM_LBUTTONUP as usize
            || message.0 == WM_RBUTTONUP as usize
            || message.0 == WM_MBUTTONUP as usize;

        if is_button_down {
            POINTER_BUTTON_HELD.store(true, Ordering::Release);
            let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
            crate::modules::power_optimization::responsiveness::on_low_level_pointer_event(
                true,
                event.pt.x,
                event.pt.y,
            );
            MouseHookEventBus::send(MouseHookEvent::Down(Point {
                x: event.pt.x,
                y: event.pt.y,
            }));
        } else if is_button_up {
            POINTER_BUTTON_HELD.store(false, Ordering::Release);
            MouseHookEventBus::send(MouseHookEvent::Up);
        } else if message.0 == WM_MOUSEMOVE as usize {
            let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
            crate::modules::power_optimization::responsiveness::on_low_level_pointer_event(
                false,
                event.pt.x,
                event.pt.y,
            );
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

pub fn ensure_pointer_observer() {
    COORDINATOR.ensure_pointer_observer_started();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_distinguishes_same_vs_different_instance_toggle() {
        let cm: WidgetId = "@seelen/context-menu".into();
        let qs: WidgetId = "@seelen/quick-settings".into();
        let dm: WidgetId = "@seelen/download-manager".into();

        assert!(is_system_panel(&cm));
        assert!(is_system_panel(&qs));
        assert!(is_system_panel(&dm));

        assert!(same_logical_target(&cm, Some("selfie"), &cm, Some("selfie")));
        assert!(!same_logical_target(&cm, Some("selfie"), &cm, Some("lattice")));
        assert!(same_logical_target(&qs, Some("a"), &qs, Some("b")));
    }
}
