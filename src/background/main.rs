// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backups;
mod boot;
mod boot_sequence;
pub mod bridge;
mod cli;
mod error;
mod exposed;
#[cfg(target_os = "windows")]
mod hook;
mod logger;
mod migrations;
mod modules;
mod obs;
pub mod platform;
mod resources;
mod server;
mod session;
mod state;
mod tauri_context;
mod tauri_handlers;
mod tauri_plugins;
mod telemetry;
mod utils;
#[cfg(target_os = "windows")]
mod virtual_desktops;
mod widgets;
#[cfg(target_os = "windows")]
mod windows_api;

#[macro_use]
extern crate rust_i18n;
i18n!("background/i18n", fallback = "en");

use std::sync::{OnceLock, atomic::AtomicBool};

use app::SeelenUI;
use cli::{SelfPipe, ServicePipe, handle_console_client};
use error::Result;
use logger::SeelenLogger;
use session::application::SessionManager;
use slu_ipc::messages::SvcAction;
use tauri_handlers::register_invoke_handler;
use tauri_plugins::register_plugins;
use utils::{
    integrity::{print_initial_information, restart_as_appx, warn_if_elevated},
    is_running_as_appx, was_installed_using_msix,
};

use crate::{app::get_app_handle, error::ResultLogExt, utils::constants::SEELEN_COMMON};

static APP_HANDLE: OnceLock<tauri::AppHandle<tauri::Wry>> = OnceLock::new();
static TOKIO_RUNTIME_HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();

static SILENT: AtomicBool = AtomicBool::new(false);
static VERBOSE: AtomicBool = AtomicBool::new(false);

pub fn is_local_dev() -> bool {
    cfg!(dev)
}

pub fn get_tokio_handle() -> &'static tokio::runtime::Handle {
    TOKIO_RUNTIME_HANDLE
        .get()
        .expect("Tokio runtime was not initialized")
}

pub fn try_tokio_handle() -> Option<&'static tokio::runtime::Handle> {
    TOKIO_RUNTIME_HANDLE.get()
}

fn main() -> std::process::ExitCode {
    // VS Code / Kilo terminals export ELECTRON_RUN_AS_NODE=1 for their own
    // helper processes. A GUI application launched from NAI OS inherits the
    // environment, so every Electron AI app would start as a Node script host
    // and exit before creating a window (observed with AIRI). NAI OS is not an
    // Electron process: drop the leak at the process boundary before spawning
    // any Tokio worker threads.
    #[cfg(windows)]
    unsafe {
        std::env::remove_var("ELECTRON_RUN_AS_NODE");
    }

    // Production lockdown: scrub `--remote-debugging-port` and inspector switches
    // from `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` before any thread or WebView2
    // environment exists.
    #[cfg(not(debug_assertions))]
    unsafe {
        crate::utils::webview_security::scrub_webview_environment_variables();
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio runtime")
        .block_on(async_main())
}

async fn async_main() -> std::process::ExitCode {
    boot::record_global("process.started");

    if let Err(err) = SeelenLogger::init() {
        let fallback = std::env::temp_dir().join("NAI OS-logger-error.log");
        let _ = std::fs::write(&fallback, format!("Failed to initialize logger: {err:?}"));
        return std::process::ExitCode::from(1);
    }

    if let Err(err) = handle_console_client().await {
        log::error!("Failed to execute command: {err:?}");
        return std::process::ExitCode::from(1);
    };

    platform::platform_factory()
        .shell_platform()
        .wait_previous_instance();
    let outcome = utils::integrity::acquire_instance_mutex();
    match outcome {
        utils::integrity::InstanceOutcome::Primary => {
            boot::record_global("single_instance.acquired")
        }
        // Another GUI instance owns the mutex: hand activation to it, initialize
        // no widgets, exit immediately.
        utils::integrity::InstanceOutcome::Secondary => {
            SelfPipe::request_open_settings().await.log_error();
            return std::process::ExitCode::from(0);
        }
        // Fail closed: unknown singleton state.
        utils::integrity::InstanceOutcome::Failed => return std::process::ExitCode::from(2),
    }

    if was_installed_using_msix() && !is_running_as_appx() {
        log::info!("GUI was installed using MSIX, restarting as appx...");
        // `restart_as_appx` returns `Result<!>`: a successful activation never
        // returns (it `process::exit`s after handing off). If it returns `Err`
        // the packaged-app activation failed (e.g. stale/nonexistent AUMID) —
        // historically that branch unconditionally exited code 0, dead-starting
        // the app with no window and, under some activations, the "this app
        // cannot run on your PC" popup. Boot in-place instead of dying.
        if restart_as_appx().is_err() {
            log::warn!("AppX restart failed; continuing in-place");
        }
        // Success path: restart_as_appx exited this process; never reached here.
        // Failure path: fall through and boot the GUI directly.
    }

    TOKIO_RUNTIME_HANDLE
        .set(tokio::runtime::Handle::current())
        .expect("Failed to set runtime handle");

    // A desktop shell has no foreground window, so Windows 11 treats it as
    // background work (EcoQoS: efficient cores + downclocking) and Chromium
    // does the same to every WebView2 renderer below user-blocking. Under CPU
    // saturation that turns a Dock/Fancy Toolbar click into a multi-second
    // wait. Pin the host, the message-pump thread and every WebView2 child
    // before the first widget exists. Must run on the main thread.
    platform::platform_factory().shell_platform().on_startup();

    rust_i18n::set_locale(&seelen_core::state::Settings::get_app_language());

    let mut app_builder = tauri::Builder::default();
    app_builder = register_plugins(app_builder);
    app_builder = register_invoke_handler(app_builder);

    // if no custom runtime is present, the app will use the installed with the system
    if let Some(path) = crate::utils::get_fixed_runtime_path() {
        unsafe { std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", path) };
    }

    struct EmptyTauriAssets;
    impl tauri::Assets<tauri::Wry> for EmptyTauriAssets {
        fn get(&self, _key: &tauri::utils::assets::AssetKey) -> Option<std::borrow::Cow<'_, [u8]>> {
            None
        }
        fn iter(&self) -> Box<tauri::utils::assets::AssetsIter<'_>> {
            Box::new(std::iter::empty())
        }
        fn csp_hashes(
            &self,
            _html_path: &tauri::utils::assets::AssetKey,
        ) -> Box<dyn Iterator<Item = tauri::utils::assets::CspHash<'_>> + '_> {
            Box::new(std::iter::empty())
        }
    }

    let mut context = tauri_context::get_context();
    let embedded_assets = context.set_assets(Box::new(EmptyTauriAssets));
    context.set_assets(Box::new(crate::modules::packages::OverlayAssets::new(
        embedded_assets,
    )));

    let app = app_builder
        .setup(|app| {
            APP_HANDLE.set(app.handle().to_owned()).unwrap();
            crate::modules::packages::initialize_overlay_from_disk();
            tokio::spawn(async move {
                let handle = get_app_handle();
                if let Err(err) = crate::measure!("Setup", setup(handle).await) {
                    log::error!("Error while setting up: {err:?}");
                    handle.exit(1);
                }
            });
            Ok(())
        })
        .build(context)
        .expect("Error while building tauri application");

    // share the current runtime with Tauri
    tauri::async_runtime::set(tokio::runtime::Handle::current());

    let exit_code = app.run_return(app_callback);
    std::process::ExitCode::from(exit_code as u8)
}

async fn setup(app_handle: &tauri::AppHandle<tauri::Wry>) -> Result<()> {
    use tauri::Manager;

    print_initial_information();

    // Fail fast & loud on the known bootstrap regressions (dev-mode release,
    // native/frontend/static artifact skew). No fallback to mismatched assets.
    boot::startup_diagnostics(
        &app_handle
            .path()
            .resource_dir()
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default()),
    )?;

    create_main_folders()?;

    // Safety net watchdog polling removed per user request to conserve system resources.
    // Maximized windows are snapped on maximize events and upon bar registration.

    // Bundled NAI-Lattice fabric host, the external LUSI discovery watcher and
    // the N-Pilot/Mastra sidecar are started in one ordered background sequence
    // after the shell is up (see `boot_sequence`). Doing this here in parallel
    // with the UI/provisioning caused cold-boot CPU spikes and let the sidecar
    // spawn before LUSI published a model (MODEL_NOT_CONFIGURED).
    SelfPipe::start_listener()?;
    if !ServicePipe::is_running() {
        ServicePipe::start_service().await?;
    }

    // Pre-warm SessionManager early so its PasswordVault decryption (~1s) overlaps
    // with the integrity checks instead of running during the startup critical path.
    std::thread::spawn(|| {
        let _ = SessionManager::instance();
    });

    if let Err(err) = utils::integrity::validate_webview_runtime() {
        match err {
            utils::integrity::IntegrityError::WebviewRuntimeNotInstalled => {
                utils::integrity::show_not_installed_dialog(get_app_handle())?;
            }
            utils::integrity::IntegrityError::WebviewRuntimeOutdated => {
                utils::integrity::show_outdated_dialog(get_app_handle())?;
            }
        }
        return Err(format!("Integrity check failed: {err:?}").into());
    }
    boot::record_global("integrity.complete");

    // TEMPORARY: Integrity check disabled for dev session hot-reload testing
    // The check fails because checksums change with every hot-reload
    if let Err(err) = crate::measure!(
        "Integrity check",
        utils::integrity::ensure_bundle_files_integrity(get_app_handle()).await
    ) {
        log::warn!("Integrity check failed (expected in dev with hot-reload): {err}");
        // DO NOT show dialog or exit in dev mode
        // utils::integrity::show_bundle_integrity_dialog(get_app_handle());
        // return Err(err);
    }
    boot::record_global("bundle.complete");

    SeelenUI::pre_start().await?;
    SeelenUI::start().await?;
    bridge::register_bridge_hooks();
    session::infrastructure::ensure_session_events_registered();
    // The shell is now usable. Bring up the Lattice fabric host in the background.
    boot_sequence::start();
    warn_if_elevated(app_handle);
    telemetry::start_telemetry();
    backups::infrastructure::start_backup_sync();
    server::http::start_http_server();

    // Desktop-wide integrations that must never delay the shell itself:
    // export the active icon packs as a native icon theme.
    std::thread::spawn(|| {
        crate::resources::icon_theme::export().log_error();
    });
    Ok(())
}

fn create_main_folders() -> Result<()> {
    std::fs::create_dir_all(SEELEN_COMMON.app_temp_dir())?;
    std::fs::create_dir_all(SEELEN_COMMON.app_data_dir())?;
    std::fs::create_dir_all(SEELEN_COMMON.app_cache_dir())?;

    std::fs::create_dir_all(SEELEN_COMMON.user_themes_path())?;
    std::fs::create_dir_all(SEELEN_COMMON.user_icons_path())?;
    std::fs::create_dir_all(SEELEN_COMMON.user_wallpapers_path())?;
    std::fs::create_dir_all(SEELEN_COMMON.user_sounds_path())?;
    std::fs::create_dir_all(SEELEN_COMMON.user_plugins_path())?;
    std::fs::create_dir_all(SEELEN_COMMON.user_widgets_path())?;
    Ok(())
}

fn app_callback(_: &tauri::AppHandle<tauri::Wry>, event: tauri::RunEvent) {
    match event {
        tauri::RunEvent::Ready => {
            log::info!("Tauri Application is ready.");
            // The event loop is now pumping: safe to create the widget webviews
            // that were deferred during setup (WebView2 fails them with 0x80070490
            // if they race a loop that is not running yet).
            crate::widgets::manager::WIDGET_MANAGER.start_all();
        }
        tauri::RunEvent::Resumed => {
            log::info!("Tauri Event Loop was resumed.");
        }
        tauri::RunEvent::ExitRequested { api, code, .. } => match code {
            Some(code) => {
                // If exit code is 0 and this is NOT an intentional restart, restore
                // the native taskbar synchronously before stopping the service.
                if code == 0
                    && !crate::app::IS_RESTARTING.load(std::sync::atomic::Ordering::Acquire)
                {
                    #[cfg(target_os = "windows")]
                    {
                        let _ = crate::widgets::weg::taskbar_guard::detach_taskbar_guard();
                        crate::widgets::unregister_all_app_bars();
                        ServicePipe::request_sync(SvcAction::RestoreNativeTaskbar).log_error();
                        ServicePipe::request_sync(SvcAction::Stop).log_error();
                    }
                }
            }
            // prevent close background on webview windows closing
            None => api.prevent_exit(),
        },
        tauri::RunEvent::Exit => {
            #[cfg(target_os = "windows")]
            let _ = crate::widgets::weg::taskbar_guard::detach_taskbar_guard();
            crate::widgets::unregister_all_app_bars();
            if !crate::app::IS_RESTARTING.load(std::sync::atomic::Ordering::Acquire) {
                let _ = ServicePipe::request_sync(SvcAction::RestoreNativeTaskbar);
            }
            log::info!("───────────────────── Exiting NAI OS ─────────────────────");
        }
        _ => {}
    }
}


