use std::{collections::HashMap, os::windows::process::CommandExt, path::PathBuf};

use serde::{Deserialize, Serialize};

use seelen_core::system_state::{RelaunchArguments, StartMenuLayout, StartMenuLayoutItem};

use slu_ipc::{ServiceIpc, messages::SvcAction};
use tauri::WebviewWindow;
use tauri_plugin_shell::ShellExt;
use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

use crate::{
    app::{SeelenUI, get_app_handle},
    error::Result,
    utils::{
        self,
        constants::SEELEN_COMMON,
        icon_extractor::{request_icon_extraction_from_file, request_icon_extraction_from_umid},
        pwsh::PwshScript,
    },
    widgets::{
        permissions::{WidgetPerm, request_widget_permission},
        popups::shortcut_registering::REG_SHORTCUT_DATA,
    },
    windows_api::{WindowsApi, string_utils::WindowsString},
};

pub fn open_file_inner(path: String) -> Result<()> {
    std::process::Command::new("cmd")
        .raw_arg("/c")
        .raw_arg("start")
        .raw_arg("\"\"")
        .raw_arg(format!("\"{path}\""))
        .creation_flags(CREATE_NO_WINDOW.0 | CREATE_NEW_PROCESS_GROUP.0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}

/// A widget CTA may carry either a bare module type (`host`) or a dashboard
/// URL (`/lattice?panel=host`). Only the panel id is forwarded; the dashboard's
/// own `isModuleType` gate ignores anything unknown.
fn lattice_dashboard_panel_from_target(target: &str) -> Option<String> {
    let target = target.trim();
    let panel = target
        .strip_prefix("/lattice?panel=")
        .or_else(|| target.strip_prefix("?panel="))
        .or_else(|| target.strip_prefix("panel="))
        .unwrap_or(target);
    if panel.is_empty() || panel.len() > 48 {
        return None;
    }
    if !panel
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        return None;
    }
    Some(panel.to_string())
}

fn lattice_dashboard_url(port: u16, panel: Option<&str>) -> String {
    match panel {
        Some(panel) => format!("http://127.0.0.1:{port}/lattice?panel={panel}"),
        None => format!("http://127.0.0.1:{port}/lattice"),
    }
}

/// Candidate labels for the NAI Lattice observability panel, canonical first.
///
/// A Tauri window label whose build failed can stay registered forever, so the
/// panel must be able to move to a fresh label instead of dying on
/// `WindowLabelAlreadyExists` (same recovery the widget loader implements).
pub(crate) fn lattice_dashboard_labels() -> impl Iterator<Item = String> {
    std::iter::once("lattice-dashboard".to_string())
        .chain((2..=5).map(|attempt| format!("lattice-dashboard-{attempt}")))
}

impl crate::tauri_handlers::Handlers {
    pub fn log_from_webview(level: u8, message: String, location: String) {
        let level = match level {
            1 => log::Level::Trace,
            2 => log::Level::Debug,
            3 => log::Level::Info,
            4 => log::Level::Warn,
            _ => log::Level::Error,
        };
        log::log!(target: &location, level, "{message}");
    }

    pub fn open_file(webview: tauri::WebviewWindow, path: String) -> Result<()> {
        request_widget_permission(&webview, WidgetPerm::OpenFile)?;
        let target_monitor =
            crate::modules::weg_core::application::monitor_id_for_webview(&webview);
        let before_hwnds = if target_monitor.is_some() {
            crate::modules::weg_core::application::snapshot_visible_hwnds()
        } else {
            Default::default()
        };
        let hint_stem = if target_monitor.is_some() {
            crate::modules::weg_core::application::exe_stem_hint(&path)
        } else {
            None
        };
        open_file_inner(path)?;
        if let Some(monitor_id) = target_monitor {
            crate::modules::weg_core::application::spawn_monitor_relocation_for_launch(
                monitor_id,
                before_hwnds,
                None,
                hint_stem,
                std::time::Duration::from_secs(7),
            );
        }
        Ok(())
    }

    pub fn select_file_on_explorer(path: PathBuf) -> Result<()> {
        let path = path.to_string_lossy().to_string();
        get_app_handle()
            .shell()
            .command(SEELEN_COMMON.system_dir().join("explorer.exe"))
            .args(["/select,", &path])
            .spawn()?;
        Ok(())
    }

    pub fn run(
        webview: tauri::WebviewWindow,
        program: String,
        args: Option<RelaunchArguments>,
        working_dir: Option<PathBuf>,
        elevated: bool,
    ) -> Result<()> {
        request_widget_permission(&webview, WidgetPerm::Run)?;
        let target_monitor = crate::modules::weg_core::application::monitor_id_for_webview(&webview);
        let before_hwnds = crate::modules::weg_core::application::snapshot_visible_hwnds();
        let hint_stem = crate::modules::weg_core::application::exe_stem_hint(&program);
        let launch_program = program.clone();
        let launch_label = hint_stem.clone();
        let args = args.map(|args| args.to_string());
        let pid = WindowsApi::execute_tracked(program, args, working_dir, elevated)?;
        record_launch_recency_async(launch_program, launch_label, "launcher");
        if let Some(monitor_id) = target_monitor {
            crate::modules::weg_core::application::spawn_monitor_relocation_for_launch(
                monitor_id,
                before_hwnds,
                (pid != 0).then_some(pid),
                hint_stem,
                std::time::Duration::from_secs(7),
            );
        }
        Ok(())
    }

    /// Dock launch with an explicit monitor owner. Track the newly spawned
    /// process without blocking the Dock webview on startup/first paint.
    pub fn weg_run_on_monitor(
        webview: tauri::WebviewWindow,
        program: String,
        args: Option<RelaunchArguments>,
        working_dir: Option<PathBuf>,
        elevated: bool,
        monitor_id: seelen_core::system_state::MonitorId,
    ) -> Result<()> {
        request_widget_permission(&webview, WidgetPerm::Run)?;

        // Fail explicitly if a dock instance survived display disconnect:
        // never silently launch onto a different monitor.
        let connected = crate::modules::monitors::MonitorManager::instance()
            .get_cached_data()
            .iter()
            .any(|m| m.id == monitor_id);
        if !connected {
            return Err("Dock monitor disconnected before launch".into());
        }

        let before_hwnds = crate::modules::weg_core::application::snapshot_visible_hwnds();
        let hint_stem = crate::modules::weg_core::application::exe_stem_hint(&program);
        let launch_program = program.clone();
        let launch_label = hint_stem.clone();
        let pid = WindowsApi::execute_tracked(
            program,
            args.map(|a| a.to_string()),
            working_dir,
            elevated,
        )?;
        record_launch_recency_async(launch_program, launch_label, "dock");

        crate::modules::weg_core::application::spawn_monitor_relocation_for_launch(
            monitor_id,
            before_hwnds,
            (pid != 0).then_some(pid),
            hint_stem,
            std::time::Duration::from_secs(7),
        );
        Ok(())
    }

    pub fn is_dev_mode() -> bool {
        tauri::is_dev()
    }

    pub fn has_fixed_runtime() -> bool {
        crate::utils::has_fixed_runtime()
    }

    /// Path of the running executable. Resolved at runtime via `current_exe`
    /// so the shipped binary never embeds a build-machine absolute path (a
    /// compile-time `SUL_EXE_PATH` pointed at the workspace `target/` dir and
    /// broke the toolbar launcher icon on other machines).
    pub fn get_runtime_exe_path() -> String {
        std::env::current_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Open (or focus) the NAI Lattice observability dashboard in a framed webview
    /// panel, pointed at the fabric host's `/lattice` route (Bloomberg/ES style).
    /// Reuses the existing `lattice-dashboard` window if it's already open so
    /// clicking the Fancy toolbar button repeatedly never spawns duplicates.
    ///
    /// Three production rules live here, each learned from a real dead button:
    ///
    /// 1. A manager entry is not a window. A failed build can leave the Tauri
    ///    label registered while the native window is gone (the same zombie the
    ///    widget loader fights in `widgets/webview.rs`). `show()`/`set_focus()`
    ///    on it are silent no-ops, so the toolbar button appears to do nothing
    ///    forever. Liveness is proven by a native handle, never by `Some(..)`.
    /// 2. A WebView2 user data folder belongs to ONE set of browser options.
    ///    Creating a webview with the default folder/args while the widgets own a
    ///    differently-configured environment fails with 0x80070057/0x8007139F
    ///    and can stall the shell for a minute (observed 2026-11-22: click at
    ///    11:39:46, `failed to create webview 0x80070057` at 11:40:49, every
    ///    widget liveness probe failing in between). The panel therefore gets its
    ///    own stable cache folder and self-consistent args.
    /// 3. Never mutate `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` at runtime. The
    ///    browser process reads it once, so it is useless after the environment
    ///    exists, and mutating process env from a command races every other
    ///    thread. Loopback is allowed through this window's own arguments.
    pub fn open_lattice_dashboard(
        _webview: tauri::WebviewWindow,
        target: Option<String>,
    ) -> Result<()> {
        use tauri::Manager;
        let app = get_app_handle();
        let panel = target
            .as_deref()
            .and_then(lattice_dashboard_panel_from_target);

        // 1) Reuse only a LIVE panel; release any zombie label first.
        for label in lattice_dashboard_labels() {
            let Some(existing) = app.get_webview_window(&label) else {
                continue;
            };
            if existing.hwnd().is_ok() {
                log::info!("open lattice dashboard: reusing window {label}");
                let _ = Self::register_lattice_dashboard_dock_app(&existing);
                // A widget CTA is a navigation request, not just "bring the
                // panel forward". Reload the dashboard with the requested
                // panel; the dashboard deeplink handler activates it on mount.
                if let Some(panel) = panel.as_deref() {
                    let port = Self::endpoint_host_control_port().unwrap_or(8787);
                    let url = lattice_dashboard_url(port, Some(panel));
                    match url.parse() {
                        Ok(parsed) => {
                            if let Err(error) = existing.navigate(parsed) {
                                log::warn!(
                                    "open lattice dashboard: could not navigate {label} to {url}: {error}"
                                );
                            }
                        }
                        Err(error) => {
                            log::warn!("open lattice dashboard: bad navigation url {url}: {error}");
                        }
                    }
                }
                Self::raise_lattice_dashboard(&existing);
                return Ok(());
            }
            log::warn!(
                "open lattice dashboard: releasing zombie window {label} (no native handle)"
            );
            if let Ok(hwnd) = existing.hwnd() {
                crate::windows_api::dock_apps::unregister(hwnd.0 as isize);
            }
            let _ = existing.destroy();
        }

        if let Err(error) = crate::obs::lattice_host::wait_until_ready(std::time::Duration::from_secs(8)) {
            log::error!("open lattice dashboard: host is not ready: {error}");
            return Err(format!("NAI Lattice host is not ready: {error}").into());
        }
        let port = Self::endpoint_host_control_port().unwrap_or(8787);
        // A disconnected local host should be an explicit, instrumented failure,
        // not a blank WebView2 panel mistaken for a successful dashboard launch.
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        if let Err(error) =
            std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(250))
        {
            log::error!(
                "open lattice dashboard: NAI Lattice local control host unavailable on {addr}: {error}"
            );
            return Err(
                format!("NAI Lattice local control host unavailable on {addr}: {error}").into(),
            );
        }

        let url = lattice_dashboard_url(port, panel.as_deref());
        let parsed: tauri::Url = url
            .parse()
            .map_err(|e| format!("bad dashboard url {url}: {e}"))?;

        // 2) Dedicated, self-consistent WebView2 environment (see rule 2 above).
        let data_directory = SEELEN_COMMON.app_cache_dir().join("lattice-dashboard");
        let browser_args = format!(
            "--explicitly-allowed-ports={port} --no-first-run --disable-extensions --disable-features=translate,msSmartScreenProtection,UseEcoQoSForBackgroundProcess"
        );

        // Labels: the canonical one first, then collision-free retries for a
        // label Tauri refuses to free after a failed build.
        let mut last_error = String::from("no free window label for the lattice dashboard");
        for label in lattice_dashboard_labels() {
            if app.get_window(&label).is_some() || app.get_webview(&label).is_some() {
                log::warn!(
                    "open lattice dashboard: label {label} is still registered, trying next"
                );
                continue;
            }
            let result = tauri::WebviewWindowBuilder::new(
                app,
                &label,
                tauri::WebviewUrl::External(parsed.clone()),
            )
            .title("NAI Lattice · Observability")
            .devtools(crate::utils::webview_security::are_devtools_authorized())
            .inner_size(1280.0, 820.0)
            .min_inner_size(760.0, 520.0)
            .data_directory(data_directory.clone())
            .additional_browser_args(&browser_args)
            .build();
            match result {
                Ok(win) => {
                    // Same truth as the widget loader: no handle means the
                    // WebView2 controller never really came up.
                    if win.hwnd().is_err() {
                        let message = format!("window {label} was created without a native handle");
                        log::error!("open lattice dashboard: {message}");
                        let _ = win.destroy();
                        last_error = message;
                        continue;
                    }
                    crate::utils::webview_security::enforce_webview_inspector_policy(&win);
                    log::info!("open lattice dashboard: created window {label} for {url}");
                    if let Err(error) = Self::register_lattice_dashboard_dock_app(&win) {
                        log::warn!(
                            "open lattice dashboard: dock registration failed for {label}: {error}"
                        );
                    }
                    restore_lattice_window_geometry(&win);
                    attach_lattice_window_geometry(&win);
                    Self::raise_lattice_dashboard(&win);
                    // A toolbar click is a dashboard/navigation action only.
                    // The N-Pilot panel lives inside the dashboard and talks to
                    // the bridge explicitly; opening the dashboard must never
                    // also pop the N-Pilot flyout.
                    return Ok(());
                }
                Err(error) => {
                    // Must be diagnosable in the normal NAI OS log: the toolbar
                    // command is fire-and-forget, so this line is the only trace.
                    log::error!(
                        "OpenLatticeDashboard: window build failed for {url} (label {label}): {error}"
                    );
                    last_error = error.to_string();
                }
            }
        }
        Err(last_error.into())
    }

    /// Make the dashboard a real dock application.
    ///
    /// The dashboard is a WebView2 window owned by the NAI OS process, which
    /// the window collector normally filters out as shell chrome. Registering
    /// it here is the explicit opt-in: the collector lets it through, and the
    /// serialized window carries the Lattice display name + icon-pack identity
    /// so the dock renders a first-class app tile (focus/close behave like any
    /// other app; the registry entry is removed when the window is destroyed).
    fn register_lattice_dashboard_dock_app(win: &tauri::WebviewWindow) -> Result<()> {
        use tauri::Manager;
        let hwnd = win.hwnd()?.0 as isize;
        if crate::windows_api::dock_apps::is_registered(hwnd) {
            return Ok(());
        }
        let icon = get_app_handle()
            .path()
            .resource_dir()
            .ok()
            .map(|dir| {
                dir.join("static")
                    .join("plugins")
                    .join("tb_nai_lattice")
                    .join("lattice.png")
            })
            .filter(|path| path.is_file());
        let relaunch_command = std::env::current_exe()
            .ok()
            .map(|path| path.to_string_lossy().to_string());
        crate::windows_api::dock_apps::register(
            hwnd,
            crate::windows_api::dock_apps::DockApp {
                name: "NAI Lattice".to_string(),
                umid: Some("NAI.Lattice.Dashboard".to_string()),
                icon,
                relaunch_command,
            },
        );
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::Destroyed = event {
                crate::windows_api::dock_apps::unregister(hwnd);
            }
        });
        Ok(())
    }

    /// Bring the lattice dashboard window reliably to the FRONT of the screen.
    ///
    /// A freshly-created or re-shown window from a non-foreground process often
    /// lands BEHIND the active app: Windows' foreground-lock rule only lets the
    /// process that currently owns the foreground steal z-order, and NAI-OS is
    /// frequently not the foreground owner when the toolbar button is clicked.
    /// `set_focus()` alone is then a no-op at the OS level. The reliable recipe is
    /// to (1) unminimize, (2) float the window `always_on_top` so it acquires the
    /// top z-band and receives focus, and (3) drop the float once it has focus so
    /// the panel settles into normal stacking — but still IN FRONT of whatever was
    /// active. `set_focus` after the top-raise is required (the raise alone doesn't
    /// activate focus on some builds).
    fn raise_lattice_dashboard(win: &tauri::WebviewWindow) {
        let _ = win.unminimize();
        let _ = win.show();
        // Force it above the current top window so focus is actually granted.
        let _ = win.set_always_on_top(true);
        let _ = win.set_focus();
        // Drop the pin once focused so the user can still stack/cover it normally.
        let w = win.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _ = w.set_always_on_top(false);
            let _ = w.set_focus();
        });
    }

    /// The fabric host's declared control HTTP port (canonical, from the
    /// host-published endpoint manifest) — `control_http_port`, fallback
    /// `GASTOWN_CTRL_PORT`, then 8787.
    pub fn endpoint_host_control_port() -> Option<u16> {
        std::env::var_os("LOCALAPPDATA")
            .and_then(|root| {
                std::fs::read_to_string(
                    std::path::PathBuf::from(root).join("NAI").join("Lattice").join("v1").join("endpoint.json"),
                ).ok()
            })
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|j| j.get("control_http_port").and_then(|n| n.as_u64()))
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0)
    }

    pub fn is_appx_package() -> bool {
        crate::utils::is_running_as_appx()
    }

    pub fn get_user_envs() -> HashMap<String, String> {
        std::env::vars().collect::<HashMap<String, String>>()
    }

    pub fn set_auto_start(enabled: bool) -> Result<()> {
        SeelenUI::set_auto_start(enabled)
    }

    pub fn get_auto_start_status() -> Result<bool> {
        SeelenUI::is_auto_start_enabled()
    }

    // used to request icon extraction
    pub fn get_icon(path: Option<PathBuf>, umid: Option<String>) -> Result<()> {
        if let Some(umid) = umid {
            request_icon_extraction_from_umid(&umid.into());
        }
        if let Some(path) = path {
            request_icon_extraction_from_file(&path);
        }
        Ok(())
    }

    pub async fn check_for_updates() -> Result<bool> {
        Ok(utils::updater::check_for_updates().await?.is_some())
    }

    pub async fn install_last_available_update() -> Result<()> {
        let update = utils::updater::check_for_updates()
            .await?
            .ok_or("There is no update available")?;
        let is_nsis = matches!(update, utils::updater::PendingUpdate::Nsis(_));
        utils::updater::trace_update_intallation(update).await?;
        if is_nsis {
            crate::app::begin_app_restart();
        }
        #[allow(unreachable_code)]
        Ok(())
    }

    pub async fn get_native_start_menu() -> Result<StartMenuLayout> {
        let output_path = SEELEN_COMMON.app_cache_dir().join("start-layout.json");
        let output_path_str = output_path.to_string_lossy().to_string();

        let script = PwshScript::new(format!("Export-StartLayout -Path '{}'", output_path_str))
            .inline_command();
        script.execute().await?;

        let file = std::fs::File::open(&output_path)?;
        let mut layout: StartMenuLayout = serde_json::from_reader(file)?;

        for item in &mut layout.pinned_list {
            if let StartMenuLayoutItem::DesktopAppLink(path) = item {
                let source = WindowsString::from_str(path);
                let expanded = WindowsApi::resolve_environment_variables(&source)?;
                *item = StartMenuLayoutItem::DesktopAppLink(expanded.to_string());
            }
        }

        Ok(layout)
    }

    pub async fn request_to_user_input_shortcut(
        window: WebviewWindow,
        callback_event: String,
    ) -> Result<()> {
        ServiceIpc::send(SvcAction::StartShortcutRegistration).await?;

        let mut data = REG_SHORTCUT_DATA.lock();
        data.response_view_label = Some(window.label().to_string());
        data.response_event = Some(callback_event);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LatticeWindowGeometry {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct LatticeWindowState {
    monitors: HashMap<String, LatticeWindowGeometry>,
}

fn lattice_window_state_path() -> PathBuf {
    SEELEN_COMMON
        .app_data_dir()
        .join("lattice-dashboard-window.json")
}

fn read_lattice_window_state() -> LatticeWindowState {
    std::fs::read_to_string(lattice_window_state_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<LatticeWindowState>(&raw).ok())
        .unwrap_or_default()
}

fn monitor_identity(monitor: &crate::windows_api::monitor::Monitor) -> Option<String> {
    if let Ok((id, _)) = monitor.get_stable_info() {
        if !id.0.trim().is_empty() {
            return Some(id.0);
        }
    }
    let info = monitor.info().ok()?;
    let rect = info.monitorInfo.rcMonitor;
    Some(format!("monitor:{}:{}:{}x{}", rect.left, rect.top, rect.right, rect.bottom))
}

fn monitor_work_area(
    monitor: &crate::windows_api::monitor::Monitor,
) -> Option<windows::Win32::Foundation::RECT> {
    let info = monitor.info().ok()?;
    Some(info.monitorInfo.rcWork)
}

fn clamp_lattice_geometry(
    work: windows::Win32::Foundation::RECT,
    mut geometry: LatticeWindowGeometry,
) -> LatticeWindowGeometry {
    let work_width = (work.right - work.left).max(1) as u32;
    let work_height = (work.bottom - work.top).max(1) as u32;
    geometry.width = geometry.width.clamp(320, work_width);
    geometry.height = geometry.height.clamp(240, work_height);
    let max_x = work.right - geometry.width as i32;
    let max_y = work.bottom - geometry.height as i32;
    geometry.x = geometry.x.clamp(work.left, max_x.max(work.left));
    geometry.y = geometry.y.clamp(work.top, max_y.max(work.top));
    geometry
}

fn restore_lattice_window_geometry(win: &tauri::WebviewWindow) {
    let Some(monitor) = crate::modules::weg_core::application::cursor_monitor() else {
        return;
    };
    let Some(work) = monitor_work_area(&monitor) else {
        return;
    };
    let id = monitor_identity(&monitor).unwrap_or_else(|| "primary".to_string());
    let saved = read_lattice_window_state().monitors.get(&id).cloned();
    let current_size = win
        .outer_size()
        .unwrap_or(tauri::PhysicalSize::new(1280, 820));
    let geometry = saved.unwrap_or_else(|| {
        let width = current_size.width.min((work.right - work.left) as u32);
        let height = current_size.height.min((work.bottom - work.top) as u32);
        LatticeWindowGeometry {
            x: work.left + ((work.right - work.left - width as i32) / 2),
            y: work.top + ((work.bottom - work.top - height as i32) / 2),
            width,
            height,
        }
    });
    let geometry = clamp_lattice_geometry(work, geometry);
    let _ = win.set_size(tauri::PhysicalSize::new(geometry.width, geometry.height));
    let _ = win.set_position(tauri::PhysicalPosition::new(geometry.x, geometry.y));
}

fn persist_lattice_window_geometry(win: &tauri::WebviewWindow) {
    let Some(monitor) = win.current_monitor().ok().flatten() else {
        return;
    };
    let Ok(position) = win.outer_position() else {
        return;
    };
    let Ok(size) = win.outer_size() else {
        return;
    };
    let id = monitor
        .name()
        .cloned()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("monitor:{}:{}", position.x, position.y));
    let mut state = read_lattice_window_state();
    state.monitors.insert(
        id,
        LatticeWindowGeometry {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        },
    );
    let path = lattice_window_state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(raw) = serde_json::to_string_pretty(&state) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, raw).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

fn attach_lattice_window_geometry(win: &tauri::WebviewWindow) {
    let window = win.clone();
    let _ = win.on_window_event(move |event| {
        if matches!(
            event,
            tauri::WindowEvent::Moved(_)
                | tauri::WindowEvent::Resized(_)
                | tauri::WindowEvent::CloseRequested { .. }
        ) {
            persist_lattice_window_geometry(&window);
        }
    });
}

fn extract_launch_identity(program: &str) -> (Option<String>, Option<String>) {
    let trimmed = program.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    let prefix = "shell:AppsFolder\\";
    if trimmed.len() > prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix) {
        let aumid = trimmed[prefix.len()..].trim();
        if !aumid.is_empty() {
            return (None, Some(aumid.to_string()));
        }
    }
    (Some(trimmed.to_string()), None)
}

fn record_launch_recency_async(program: String, hint_stem: Option<String>, source: &'static str) {
    struct LaunchRecencyEvent {
        program: String,
        hint_stem: Option<String>,
        source: &'static str,
    }

    static TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<LaunchRecencyEvent>> =
        std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<LaunchRecencyEvent>(32);
        crate::utils::spawn_named_thread("NaiLaunchRecencyWorker", move || {
            while let Ok(item) = rx.recv() {
                let (path, umid) = extract_launch_identity(&item.program);
                if path.is_none() && umid.is_none() {
                    continue;
                }
                if path
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().ends_with("nai-os.exe"))
                {
                    continue;
                }
                let _ = crate::bridge::extension_registry::NaiExtensionRegistry::instance()
                    .call_port_raw(
                        crate::bridge::extension_registry::ExtensionPortKind::Workspace,
                        "workspace.record_native_launch",
                        serde_json::json!({
                            "path": path,
                            "umid": umid,
                            "label": item.hint_stem,
                            "source": item.source,
                        }),
                    );
            }
        });
        tx
    });

    let _ = tx.try_send(LaunchRecencyEvent {
        program,
        hint_stem,
        source,
    });
}


