use std::path::PathBuf;
use std::time::Duration;

use seelen_core::{handlers::SeelenEvent, state::WegItemData};
use tauri_plugin_shell::ShellExt;

use crate::{
    app::{emit_to_webviews, get_app_handle},
    error::Result,
    state::application::WEG_ITEMS_MANAGER,
    windows_api::{WindowsApi, window::Window},
};
use windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE;

/// In-flight Dock relocations are refcounted per HWND: a minimized window
/// can emit SystemMinimizeEnd *before* its async cross-monitor placement, and
/// the generic VD follower would otherwise move it BACK to the old monitor.
/// Refcounts (rather than a boolean) survive overlapping rapid Dock clicks.
static DOCK_RELOCATIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<isize, usize>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

pub fn is_dock_relocating(hwnd: isize) -> bool {
    DOCK_RELOCATIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(&hwnd)
}

pub(crate) struct DockRelocationGuard(isize);

impl DockRelocationGuard {
    pub(crate) fn new(hwnd: isize) -> Self {
        let mut pending = DOCK_RELOCATIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *pending.entry(hwnd).or_default() += 1;
        Self(hwnd)
    }
}

impl Drop for DockRelocationGuard {
    fn drop(&mut self) {
        let mut pending = DOCK_RELOCATIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(count) = pending.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                pending.remove(&self.0);
            }
        }
    }
}

fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c == '"') {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
            out.push('"');
            backslashes = 0;
        } else {
            out.extend(std::iter::repeat_n('\\', backslashes));
            out.push(ch);
            backslashes = 0;
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Bounded wait for a window to enter its minimized (iconic) state after
/// `ShowWindowAsync(SW_MINIMIZE)` so stubborn/elevated windows can fall back to
/// `WM_SYSCOMMAND` (`SC_MINIMIZE`).
fn wait_until_minimized(window: &Window, max_retries: u32) -> bool {
    for _ in 0..max_retries {
        if window.is_minimized() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    window.is_minimized()
}

fn is_live_foreground_root(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetForegroundWindow};
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    if fg == hwnd {
        return true;
    }
    unsafe { GetAncestor(fg, GA_ROOT) == hwnd }
}

/// Bounded wait for a window to leave its minimized (iconic) state. Restoring a
/// minimized app is posted asynchronously (`ShowWindowAsync` returns at once),
/// so polling here lets the restore land before we try to focus it. Returns
/// true once the window is no longer minimized.
fn wait_until_restored(window: &Window, max_retries: u32) -> bool {
    for _ in 0..max_retries {
        if !window.is_minimized() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    !window.is_minimized()
}

impl crate::tauri_handlers::Handlers {
    pub fn weg_close_app(hwnd: isize) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
        let window = Window::from(hwnd);
        // Route through the elevated-aware helper so elevated windows (admin
        // "Run as admin" instances) can actually be closed from the dock; a
        // direct PostMessage from this unelevated process is blocked by UIPI.
        window.post_message(WM_CLOSE, 0, 0)?;
        Ok(())
    }

    pub fn weg_kill_app(hwnd: isize) -> Result<()> {
        let window = Window::from(hwnd);
        get_app_handle()
            .shell()
            .command("taskkill.exe")
            .args(["/F", "/PID", &window.process().id().to_string()])
            .spawn()?;
        Ok(())
    }

    pub fn weg_toggle_window_state(
        hwnd: isize,
        was_focused: bool,
        monitor_id: Option<seelen_core::system_state::MonitorId>,
    ) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowPlacement, SC_MINIMIZE, SC_RESTORE, SW_RESTORE, WINDOWPLACEMENT,
            WM_SYSCOMMAND, WPF_RESTORETOMAXIMIZED,
        };
        let window = Window::from(hwnd);
        if !window.is_window() {
            return Ok(());
        }

        // UAC interim stand-in (`consent.exe` running as SYSTEM): UIPI blocks ShowWindow/
        // SetForeground, so activate via SwitchToThisWindow like Alt+Tab to surface the prompt.
        if WindowsApi::is_uac_prompt_window(window.hwnd()) {
            WindowsApi::switch_to_window(window.hwnd());
            return Ok(());
        }

        let _interaction_guard =
            crate::modules::power_optimization::responsiveness::InteractionThreadGuard::enter(
                "dock-toggle-window",
            );

        // Do not infer the destination from the cursor's latest position:
        // webview clicks already carry the stable ID of their own Dock monitor.
        // Preserve legacy cursor-based behavior for older command callers.
        let destination = monitor_id.or_else(|| {
            crate::modules::weg_core::application::cursor_monitor()
                .and_then(|m| m.stable_id().ok())
        });
        let already_on_target = destination
            .as_ref()
            .is_none_or(|id| crate::modules::weg_core::application::is_hwnd_on_monitor(hwnd, id));
        // Keep the VD automatic follower from stealing ownership back during
        // the asynchronous SW_RESTORE -> SetWindowPos -> SW_MAXIMIZE transition.
        let relocation = (!already_on_target).then(|| DockRelocationGuard::new(hwnd));

        // Clicking a focused app on another monitor is a MOVE, never MINIMIZE.
        if already_on_target
            && !window.is_minimized()
            && (was_focused || is_live_foreground_root(window.hwnd()))
        {
            let minimize_res = window.show_window_async(SW_MINIMIZE);
            let minimized = minimize_res.is_ok() && wait_until_minimized(&window, 15);
            if !minimized {
                window.post_message(WM_SYSCOMMAND, SC_MINIMIZE as usize, 0)?;
            }
            return Ok(());
        }

        // Pre-activation wake: lift target process & UI thread out of EcoQoS
        // onto P-cores *before* asking Windows to restore/focus it.
        crate::modules::power_optimization::application::boost_window_before_focus(window.hwnd());

        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let was_minimized_from_maximized = window.is_minimized()
            && unsafe { GetWindowPlacement(window.hwnd(), &mut placement).is_ok() }
            && (placement.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0;

        if let Some(id) = &destination {
            // Move workspace ownership before the restored HWND emits minimize-
            // end/rect-change events. Otherwise the VD manager may reactivate
            // the old monitor's workspace and WM can re-tile the old display.
            let desktops = crate::virtual_desktops::SluWorkspacesManager2::instance();
            if let Some(target_ws) = desktops
                .monitors
                .get(id, |m| m.active_workspace_id().clone())
            {
                // send_to always removes/re-adds and emits WindowMoved. A
                // redundant call on every same-monitor Dock click would
                // thrash the WM tree, repaint and compositor. Avoid it.
                if window.workspace_id().as_ref() != Some(&target_ws) {
                    desktops.send_to(&window, &target_ws)?;
                }
            }
        }

        if window.is_minimized() {
            window.show_window_async(SW_RESTORE)?;
            if !wait_until_restored(&window, 25) {
                // Tray applications that ignore ordinary restore can require
                // the window's standard SC_RESTORE system command or Alt+Tab SwitchToThisWindow.
                let _ = WindowsApi::post_message(window.hwnd(), WM_SYSCOMMAND, SC_RESTORE as usize, 0);
                if !wait_until_restored(&window, 25) {
                    WindowsApi::switch_to_window(window.hwnd());
                    wait_until_restored(&window, 25);
                }
            }
        }

        if let Some(id) = &destination {
            // Non-maximized windows retain their size; maximized windows return
            // to maximized state using the *target* monitor's work area. For
            // managed windows the WM receives WindowMoved and owns final tiling.
            let moved = crate::modules::weg_core::application::move_hwnd_to_monitor(hwnd, id)?;
            // Release WM_STATE before emitting; subscribers can reacquire it.
            let managed = {
                crate::widgets::window_manager::state_v2::WM_STATE.lock().is_managed(&window)
            };
            if moved && managed {
                // A minimized window may have missed the original tree render
                // while it was iconic. Explicitly replay the target layout.
                crate::widgets::window_manager::state_v2::TwmState::send(
                    crate::widgets::window_manager::state_v2::TwmStateEvent::Changed,
                );
            } else if was_minimized_from_maximized && !managed {
                if let Some(target) = crate::modules::monitors::MonitorManager::instance()
                    .get_cached_data()
                    .into_iter()
                    .find(|m| &m.id == id)
                {
                    let center = seelen_core::Point {
                        x: target.rect.left + (target.rect.right - target.rect.left) / 2,
                        y: target.rect.top + (target.rect.bottom - target.rect.top) / 2,
                    };
                    let display = crate::windows_api::monitor::Monitor::at_point(&center);
                    if WindowsApi::is_zoomed(window.hwnd()) {
                        WindowsApi::snap_maximized_to_work_area(window.hwnd(), display.handle());
                    }
                }
            }
            log::trace!("Dock activate HWND={hwnd:x}: target={id}, relocated={moved}");
        }

        window.focus()?;

        // Keep DockRelocationGuard active past return so delayed SW_MAXIMIZE /
        // SynDebouncedRectChange events don't bounce the window back to the old workspace.
        if let Some(guard) = relocation {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(600));
                drop(guard);
            });
        }
        Ok(())
    }

    pub fn weg_sync_preview_thumbnails(
        webview: tauri::WebviewWindow,
        slots: Vec<seelen_core::system_state::DwmPreviewSlot>,
    ) -> Result<Vec<isize>> {
        let hwnd = webview.hwnd()?.0 as isize;
        Ok(crate::widgets::weg::dwm_thumbnails::sync_thumbnails(
            hwnd, slots,
        ))
    }

    pub fn weg_clear_preview_thumbnails() -> Result<()> {
        crate::widgets::weg::dwm_thumbnails::clear_thumbnails();
        Ok(())
    }

    pub fn weg_open_files_with_app(
        app_path: String,
        args: Option<Vec<String>>,
        working_dir: Option<PathBuf>,
        paths: Vec<String>,
    ) -> Result<()> {
        let app = app_path.trim();
        if app.is_empty() || paths.is_empty() {
            return Ok(());
        }
        let mut combined = Vec::new();
        if let Some(extra) = args {
            combined.extend(extra.into_iter().map(|a| quote_win_arg(&a)));
        }
        combined.extend(paths.iter().map(|p| quote_win_arg(p)));
        let arg_line = (!combined.is_empty()).then(|| combined.join(" "));
        crate::utils::process::launch_gui_application(app, arg_line, working_dir, false)
            .map_err(|error| {
                crate::error::AppError::from(format!(
                    "failed to open files with {app}: {error}"
                ))
            })?;
        Ok(())
    }

    pub fn weg_pin_item(path: PathBuf, umid: Option<String>) -> Result<()> {
        let umid_clean = umid.filter(|u| !u.trim().is_empty());
        if path.as_os_str().is_empty() || !path.exists() || path.is_dir() {
            let Some(app_umid) = umid_clean else {
                return Err("Invalid path".into());
            };
            let display_name = crate::modules::start::application::StartMenuManager::instance()
                .get_all()
                .into_iter()
                .find(|entry| entry.umid.as_deref() == Some(app_umid.as_str()))
                .map(|entry| entry.display_name.clone())
                .unwrap_or_else(|| app_umid.clone());
            let item = WegItemData {
                id: uuid::Uuid::new_v4(),
                display_name,
                umid: Some(app_umid),
                path: PathBuf::new(),
                pinned: true,
                prevent_pinning: false,
                relaunch: None,
                app_key: None,
            };
            emit_to_webviews(SeelenEvent::WegAddItem, &item);
            return Ok(());
        }

        let resolved_umid = umid_clean.or_else(|| WindowsApi::get_file_umid(&path).ok());
        let display_name = WindowsApi::get_executable_display_name(&path).unwrap_or_else(|_| {
            path.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Unknown".to_string())
        });

        let item = WegItemData {
            id: uuid::Uuid::new_v4(),
            display_name,
            umid: resolved_umid,
            path,
            pinned: true,
            prevent_pinning: false,
            relaunch: None,
            app_key: None,
        };

        emit_to_webviews(SeelenEvent::WegAddItem, &item);
        Ok(())
    }

    pub fn weg_import_pinned_taskbar_items() -> Result<usize> {
        let count = WEG_ITEMS_MANAGER.import_from_windows_taskbar()?;

        // Emit event to notify all webviews about the updated items
        if count > 0 {
            let items = WEG_ITEMS_MANAGER.get();
            emit_to_webviews(SeelenEvent::WegItemsChanged, items);
        }

        Ok(count)
    }
}
