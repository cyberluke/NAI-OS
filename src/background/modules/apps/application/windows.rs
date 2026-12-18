use std::{
    sync::atomic::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};

use seelen_core::{
    state::AppExtraFlag,
    system_state::{UserAppWindow, WindowAttention},
};
use windows::Win32::UI::WindowsAndMessaging::{
    WS_CHILD, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::{
    hook::HookManager,
    modules::apps::application::{USER_APPS_MANAGER, UserAppWinEvent, UserAppsManager},
    utils::spawn_named_thread,
    windows_api::{
        WindowEnumerator, WindowsApi,
        event_window::IS_INTERACTIVE_SESSION,
        window::{Window, event::WinEvent},
    },
};

pub(super) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl UserAppsManager {
    pub(super) fn init_listing_app_windows() -> Vec<UserAppWindow> {
        let mut initial = Vec::new();
        let _ = WindowEnumerator::new().for_each(|window| {
            if is_interactable_window(&window) {
                let mut data = window.to_serializable();
                super::enrich_identity(&mut data);
                initial.push(data);
            }
        });

        // The enumerator yields windows in z-order (top-most first). Stamp
        // last_foreground_at so that clients sorting by that field preserve
        // z-order on first load. Each item gets now - index, keeping relative
        // ordering without blocking any future foreground update.
        let now = now_millis();
        for (i, w) in initial.iter_mut().enumerate() {
            w.last_foreground_at = now - i as i64;
        }

        HookManager::subscribe(|(event, window)| Self::on_win_event(event, window));

        spawn_named_thread("InteractableWindowsRevalidator", || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(5000));

                // Pause when session is not interactive to reduce CPU usage
                if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                    continue;
                }

                Self::instance().interactable_windows.retain(|w| {
                    let window = Window::from(w.hwnd);
                    if window.is_interactable_and_not_hidden() {
                        true
                    } else {
                        Self::send(UserAppWinEvent::Removed(window.address()));
                        false
                    }
                });

                // Scan for windows that now qualify but were never tracked (e.g. style/frame
                // state was not settled at creation time).
                let _ = WindowEnumerator::new().for_each(|window| {
                    if is_interactable_window(&window) && USER_APPS_MANAGER.add_win(&window) {
                        Self::send(UserAppWinEvent::Added(window.address()));
                    }
                });
            }
        });

        initial
    }

    fn on_win_event(event: WinEvent, window: Window) {
        let mut is_interactable = USER_APPS_MANAGER.contains_win(&window);

        match event {
            WinEvent::ObjectCreate | WinEvent::ObjectShow => {
                if !is_interactable
                    && is_interactable_window(&window)
                    && USER_APPS_MANAGER.add_win(&window)
                {
                    Self::send(UserAppWinEvent::Added(window.address()));
                }
                if event == WinEvent::ObjectShow
                    && crate::state::application::FULL_STATE.load().is_weg_enabled()
                    && crate::windows_api::app_bar::needs_minimized_window_parking(window.hwnd())
                {
                    let raw_hwnd = window.address();
                    tauri::async_runtime::spawn(async move {
                        let _ = tauri::async_runtime::spawn_blocking(move || {
                            let hwnd = windows::Win32::Foundation::HWND(
                                raw_hwnd as *mut core::ffi::c_void,
                            );
                            crate::windows_api::app_bar::park_minimized_window_if_needed(hwnd);
                        })
                        .await;
                    });
                }
            }
            WinEvent::ObjectNameChange
            | WinEvent::ObjectParentChange
            | WinEvent::ObjectUncloaked
            | WinEvent::ObjectStateChange => {
                let was_interactable = is_interactable;
                is_interactable = is_interactable_window(&window);
                match (was_interactable, is_interactable) {
                    (false, true) => {
                        if USER_APPS_MANAGER.add_win(&window) {
                            Self::send(UserAppWinEvent::Added(window.address()));
                        }
                    }
                    (true, false) => {
                        USER_APPS_MANAGER.remove_win(&window);
                        Self::send(UserAppWinEvent::Removed(window.address()));
                    }
                    _ => {}
                }

                // re-check for UWP apps that on creation starts without a parent
                if event == WinEvent::ObjectParentChange
                    && let Some(parent) = window.parent()
                    && parent.is_interactable_and_not_hidden()
                    && USER_APPS_MANAGER.add_win(&parent)
                {
                    Self::send(UserAppWinEvent::Added(parent.address()));
                }
            }
            WinEvent::ObjectHide => {
                // UWP ApplicationFrameHosts are always hidden on minimize
                if is_interactable && !window.is_frame().unwrap_or(false) {
                    USER_APPS_MANAGER.remove_win(&window);
                    Self::send(UserAppWinEvent::Removed(window.address()));
                }
            }
            #[allow(clippy::collapsible_match)]
            WinEvent::ObjectDestroy => {
                if is_interactable {
                    USER_APPS_MANAGER.remove_win(&window);
                    Self::send(UserAppWinEvent::Removed(window.address()));
                }
            }
            WinEvent::SystemMinimizeStart => {
                if crate::state::application::FULL_STATE.load().is_weg_enabled() {
                    crate::windows_api::app_bar::enforce_arw_hide_minimized_windows();
                    let raw_hwnd = window.address();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                        let _ = tauri::async_runtime::spawn_blocking(move || {
                            let hwnd = windows::Win32::Foundation::HWND(
                                raw_hwnd as *mut core::ffi::c_void,
                            );
                            crate::windows_api::app_bar::park_minimized_window_if_needed(hwnd);
                        })
                        .await;
                        crate::windows_api::app_bar::enforce_arw_hide_minimized_windows();
                    });
                }
            }
            WinEvent::ObjectLocationChange | WinEvent::SynDebouncedRectChange => {
                if crate::state::application::FULL_STATE.load().is_weg_enabled() {
                    let mut is_iconic_tracked = false;
                    if is_interactable {
                        USER_APPS_MANAGER.interactable_windows.for_each(|entry| {
                            if entry.hwnd == window.address() && entry.is_iconic {
                                is_iconic_tracked = true;
                            }
                        });
                    }
                    if is_iconic_tracked || window.is_minimized() {
                        let hwnd = window.hwnd();
                        if crate::windows_api::app_bar::needs_minimized_window_parking(hwnd) {
                            let raw_hwnd = window.address();
                            tauri::async_runtime::spawn(async move {
                                let _ = tauri::async_runtime::spawn_blocking(move || {
                                    let hwnd = windows::Win32::Foundation::HWND(
                                        raw_hwnd as *mut core::ffi::c_void,
                                    );
                                    crate::windows_api::app_bar::park_minimized_window_if_needed(
                                        hwnd,
                                    );
                                })
                                .await;
                            });
                        }
                    }
                }
            }
            _ => {}
        }

        // update cases on UserAppWindow
        if is_interactable {
            let mut changed = false;
            USER_APPS_MANAGER.interactable_windows.for_each(|entry| {
                if entry.hwnd == window.address() {
                    changed = Self::update_window_data(entry, event);
                }
            });

            if changed {
                Self::send(UserAppWinEvent::Updated(window.address()));
            }
        }
    }

    fn update_window_data(data: &mut UserAppWindow, event: WinEvent) -> bool {
        match event {
            WinEvent::ObjectNameChange => {
                let window = Window::from(data.hwnd);
                data.title = window.title();

                // For tabled browser/Electron surfaces the OS title change also
                // carries a tab-title change. Refresh the per-tab title in the
                // same event so WEG / process-list surfaces never show a stale
                // tab label after a rename, without waiting for a restart.
                data.tab_name = window.tab_name();

                // Windows has no event for property-store changes, so we piggyback on the
                // name change event to re-check the umid. Some apps (e.g. Firefox PWAs) only
                // get their AppUserModelId assigned after the window is already created.
                let umid = window.app_user_model_id();
                data.app_name = window.app_display_name().unwrap_or_default();
                let (relaunch, prevent_pinning) = window.relaunch_info(&umid);
                data.relaunch = relaunch;
                data.prevent_pinning = prevent_pinning || window.is_uac_prompt();
                data.umid = umid.map(|umid| umid.to_string());
                super::enrich_identity(data);

                true
            }
            WinEvent::SynDebouncedRectChange => {
                let window = Window::from(data.hwnd);
                data.is_zoomed = window.is_maximized();
                data.is_fullscreen = window.is_fullscreen();
                data.rect = window.inner_rect().ok();
                data.monitor = window.monitor().stable_id().unwrap_or_default();
                true
            }
            WinEvent::SystemForeground => {
                let now = now_millis();
                data.last_foreground_at = now;
                data.attention = WindowAttention::None;
                true
            }
            WinEvent::SystemMinimizeStart => {
                data.is_iconic = true;
                true
            }
            WinEvent::SystemMinimizeEnd => {
                data.is_iconic = false;
                true
            }
            _ => false,
        }
    }
}

/// The idea with this module is contain all the logic under the filteriong of windows
/// that can be considered as applications windows, it means windows that are interactable
/// for the users.
///
/// As windows properties can change, this should be reevaluated on every change.
pub fn is_interactable_window(window: &Window) -> bool {
    // It must be a visible window and not cloaked. Cloaks done by transient buffered
    // animations (`SluCloaked`) must not hide the window.
    if !window.is_window()
        || !window.is_visible()
        || (window.is_cloaked() && !WindowsApi::has_prop(window.hwnd(), "SluCloaked"))
    {
        return false;
    }

    // Removed from the taskbar by the app itself via `ITaskbarList::DeleteTab`.
    if WindowsApi::has_prop(window.hwnd(), "ITaskList_Deleted") {
        return false;
    }

    // ignore windows without a title, these are not intended to be shown to users (comonly are invisible windows)
    let title = window.title();
    if title.is_empty() {
        return false;
    }

    if is_shell_tab_proxy_window(window) {
        return false;
    }

    // Shell surfaces are never applications the user switches to: they are
    // transient XAML chrome with no capturable pixels. Notably
    // `ShellExperienceHost`'s "New notification" toast passes every style
    // check (top-most, unowned, titled, `WS_EX_NOREDIRECTIONBITMAP`) and used
    // to be re-registered as a running app on each toast.
    if is_shell_auxiliary_surface(window) {
        return false;
    }

    let style = WindowsApi::get_styles(window.hwnd());
    let ex_style = WindowsApi::get_ex_styles(window.hwnd());

    if !ex_style.contains(WS_EX_APPWINDOW) {
        // It must not be owned by another window
        if style.contains(WS_CHILD) || window.owner().is_some() {
            return false;
        }

        // Discard tool windows without WS_EX_APPWINDOW
        if ex_style.contains(WS_EX_TOOLWINDOW) || ex_style.contains(WS_EX_NOACTIVATE) {
            return false;
        }
    }

    // consent.exe runs as SYSTEM, so it would fail the handle/elevation checks below
    if window.is_uac_prompt() {
        return true;
    }

    let process = window.process();
    // unmanageable window, these probably are system processes
    if process.open_limited_handle().is_err() {
        return false;
    }

    // The NAI OS service runs headless: even in debug/dev it gets a console or
    // taskbar window that would otherwise pass the interactable-window filter.
    // It must never appear in the dock — it belongs in the system tray / top
    // fancy bar only. Checked before the WS_MINIMIZEBOX rule below because a
    // dev console window *has* a minimize box and would bypass that guard.
    if process.is_nai_service() {
        return false;
    }

    // Internal behaviour for NAI OS widgets: none of NAI OS's own windows
    // (webview apps, popups, panels, …) are dock "apps" — they are shell chrome,
    // not things the user switches to from the taskbar. Surfacing them puts a
    // "Seelen UI — <app>" tooltip on the dock and clutters the running-app list.
    // Pinned config items are unaffected (their display name is set explicitly,
    // not derived from a live window).
    //
    // Exception: a hosted panel explicitly registered as a dock app (the Lattice
    // dashboard) is a real app window and MUST surface, with its own identity.
    if process.is_seelen()
        && !crate::windows_api::dock_apps::is_registered(window.address())
    {
        return false;
    }

    if process.is_frozen().unwrap_or(false) {
        return false;
    }

    let to_validate = match window.get_frame_creator() {
        Ok(None) => return false, // not found
        Ok(Some(creator)) => creator,
        Err(_) => *window, // window is not a frame
    };

    match to_validate.get_app_config() {
        Ok(Some(config)) => {
            if config.options.contains(&AppExtraFlag::NoInteractive) {
                return false;
            }
        }
        Ok(_) => {}
        Err(err) => {
            log::error!("Error getting app config: {err}");
            return false;
        }
    }

    true
}

/// Single classifier for shell "tab proxy" helper windows.
///
/// These are Explorer-owned representations of Edge tabs (shown as independent
/// entries in the native Alt+Tab list); they are not real browser windows, so
/// they must stay out of the semantic window registry. All proven proxy
/// classifications live here - do not scatter class-string checks elsewhere.
pub fn is_shell_tab_proxy_window(window: &Window) -> bool {
    // this class is used for edge tabs to be shown as independent windows on alt + tab
    // this only applies when the new tab is created it is binded to explorer.exe for some reason
    // fix: https://github.com/eythaann/Seelen-UI/issues/83
    matches!(
        window.class().as_str(),
        "Windows.Internal.Shell.TabProxyWindow"
    )
}

/// Shell host processes that never own a user application window.
///
/// Their top-level windows are XAML-composited shell chrome
/// (`WS_EX_NOREDIRECTIONBITMAP`), so they have no redirection surface to
/// capture, and they are transient by design. Verified on this machine:
/// the notification toast `hwnd=0x9088c title="New notification"` is
/// `ShellExperienceHost.exe` class `Windows.UI.Core.CoreWindow`.
const SHELL_HOST_EXECUTABLES: &[&str] = &[
    "ShellExperienceHost.exe", // notification toasts, Action Center, flyouts
    "ShellHost.exe",           // Windows 11 shell host islands (toasts/Center)
    "StartMenuExperienceHost.exe",
    "SearchHost.exe",
    "TextInputHost.exe", // touch keyboard / handwriting / input experience
    "LockApp.exe",       // lock screen
];

/// Top-level shell overlay classes that must never be treated as applications.
/// Some of them carry `WS_EX_APPWINDOW` (the Alt+Tab / task-view / overflow
/// islands do), which lets them slip through the style filters as fake apps.
const SHELL_OVERLAY_CLASSES: &[&str] = &[
    "XamlExplorerHostIslandWindow",
    "XamlExplorerHostIslandWindow_WASDK",
    "TopLevelWindowForOverflowXamlIsland",
    "MultitaskingViewFrame",
    "TaskSwitcherWnd",
    "ForegroundStaging",
];

/// Single classifier for shell UI surfaces that are not user application
/// windows and expose no capturable pixels.
///
/// Used both by [`is_interactable_window`] (no phantom running-app entries) and
/// by the preview capturer (no capture attempts, no blank-frame warnings for
/// surfaces that legitimately cannot be captured).
pub fn is_shell_auxiliary_surface(window: &Window) -> bool {
    if SHELL_OVERLAY_CLASSES.contains(&window.class().as_str()) {
        return true;
    }
    if window.process().program_exe_name().is_ok_and(|exe| {
        SHELL_HOST_EXECUTABLES
            .iter()
            .any(|host| host.eq_ignore_ascii_case(&exe))
            || (exe.eq_ignore_ascii_case("TheSelfie.exe")
                && window.title().to_ascii_lowercase().contains("region capture"))
    }) {
        return true;
    }
    false
}
