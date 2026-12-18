use std::sync::atomic::Ordering;

use slu_ipc::messages::SvcAction;
use tauri::{AppHandle, Emitter, Manager, Wry};

use seelen_core::state::shortcuts::resolve_shortcuts;

#[cfg(target_os = "windows")]
use crate::{
    hook::register_win_hook,
    windows_api::{
        Com,
        event_window::{IS_INTERACTIVE_SESSION, create_background_window},
    },
};
use crate::{
    APP_HANDLE,
    cli::ServicePipe,
    error::{Result, ResultLogExt},
    migrations::Migrations,
    modules::{
        clipboard::infrastructure::init_clipboard_manager, start::application::StartMenuManager,
        user::infrastructure::reemit_user,
    },
    platform::platform_factory,
    resources::RESOURCES,
    session::infrastructure::reemit_session,
    state::application::{AppSettings, FULL_STATE, initialize_user_resources_watcher},
    utils::discord::{start_discord_rpc, update_discord_rpc},
    widgets::{manager::WIDGET_MANAGER, popups::shortcut_conflicts::show_shortcut_conflict_popup},
};

fn is_interactive_session() -> bool {
    #[cfg(target_os = "windows")]
    {
        IS_INTERACTIVE_SESSION.load(Ordering::Acquire)
    }
    #[cfg(not(target_os = "windows"))]
    {
        true
    }
}

/// Tauri app handle
pub fn get_app_handle<'a>() -> &'a AppHandle<Wry> {
    APP_HANDLE
        .get()
        .expect("get_app_handle called but app is still not initialized")
}

/// While the WEG dock's webview WINDOW is missing/hidden the native taskbar
/// must stay visible; the WinEvent hook must not hide it again.
static DOCK_HIDE_SUPPRESSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Set immediately before an intentional `AppHandle::restart()` so
/// `RunEvent::ExitRequested` preserves `nai-os-service` and `NotifyRestarting`
/// arms a restart grace window.
pub static IS_RESTARTING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn begin_app_restart() {
    IS_RESTARTING.store(true, Ordering::Release);
    #[cfg(target_os = "windows")]
    {
        let _ = crate::widgets::weg::taskbar_guard::detach_taskbar_guard();
        crate::widgets::unregister_all_app_bars();
        if let Err(err) = ServicePipe::request_sync(SvcAction::NotifyRestarting) {
            log::warn!("Could not notify service of restart: {err}");
            platform_factory().shell_platform().restore_native_taskbar();
        }
    }
    get_app_handle().restart();
}

pub fn is_dock_hide_suppressed() -> bool {
    DOCK_HIDE_SUPPRESSED.load(Ordering::Acquire)
}

/// True only when EVERY WEG dock webview WINDOW is visible. A single visible
/// dock is not enough: on a multi-monitor desktop one hidden dock monitor would
/// keep both native taskbars hidden and leave that monitor with nothing. The
/// window label is base64url-encoded (`WidgetWebviewLabel`), not the decoded
/// `@seelen/weg?monitorId=…` text from the logs.
fn dock_window_visible() -> bool {
    use crate::widgets::webview::WidgetWebviewLabel;
    use seelen_core::resource::WidgetId;

    let weg = WidgetId::known_weg();
    let windows: Vec<_> = get_app_handle()
        .webview_windows()
        .into_iter()
        .filter(|(label, _)| {
            WidgetWebviewLabel::try_from_raw(label).is_ok_and(|parsed| parsed.is_widget(&weg))
        })
        .collect();
    !windows.is_empty()
        && windows
            .iter()
            .all(|(_, window)| window.is_visible().unwrap_or(false))
}

pub fn emit_to_webviews<S>(event: &str, payload: S)
where
    S: serde::Serialize + Clone,
{
    // log::trace!("Emitting {event} to webviews");
    if !is_interactive_session() {
        // log::debug!("Skipping event {event} because session is not active");
        return;
    }
    get_app_handle().emit(event, payload).log_error();
}

/// Emit an arbitrary dynamic event from an extension daemon to all active
/// webviews. Safe to call in headless/test contexts where `APP_HANDLE` is unset.
pub fn emit_raw_webview_event(event: &str, payload: serde_json::Value) {
    if !is_interactive_session() {
        return;
    }
    let Some(app_handle) = APP_HANDLE.get() else {
        return;
    };
    app_handle.emit(event, payload).log_error();
}

pub struct SeelenUI {}

/* ============== Methods ============== */
impl SeelenUI {
    /// this fn prepares the app loading assets and settings in memory parallelly
    pub async fn pre_start() -> Result<()> {
        Migrations::run_all()?;
        crate::utils::default_wallpaper::initialize().log_error();

        // Heavy first-touch initializations are warmed in the background BEFORE
        // any widget frontend can block on them:
        // - UserAppsManager + WinPreviewManager enumerate EVERY window on first
        //   access (seconds to tens of seconds on loaded sessions) and the
        //   toolbar/dock frontends await them on their first paint — the two
        //   ~20 s boot gaps on fresh installs.
        // - StartMenuManager scans shortcuts + the packaged catalog (WinRT),
        //   equally heavy; launcher/settings get the data via ItemsRefreshed.
        std::thread::spawn(|| {
            crate::measure!("APPS WARMUP", {
                crate::modules::apps::application::UserAppsManager::instance();
                crate::modules::apps::application::previews::WinPreviewManager::instance();
            });
        });
        std::thread::spawn(|| {
            crate::measure!("START_MENU", StartMenuManager::initialize().log_error());
        });

        // AppBar watchdog polling disabled per user request: polling every 3 seconds
        // eats system resources. Registration is handled directly and via Settings restart.

        // Spawned early so the probe overlaps with resource/state loading.
        let webview_check = tokio::task::spawn(async {
            crate::measure!(
                "Webview optimal state",
                crate::utils::integrity::check_for_webview_optimal_state().await
            )
        });

        // RESOURCES and FULL_STATE have no mutual dependency at init time;
        // load them in parallel then run the RESOURCES-dependent FULL_STATE steps.
        // SessionManager is pre-warmed in setup() so its PasswordVault cost is already
        // paid by this point; accessing it here is a fast LazyLock hit.
        tokio::join!(
            async {
                crate::measure!("RESOURCES", RESOURCES.initialize().await);
                crate::boot::record_global("resources.complete");
            },
            async {
                tokio::task::spawn_blocking(|| {
                    crate::measure!("APP SETTINGS", FULL_STATE.load());
                    crate::boot::record_global("state.complete");
                })
                .await
                .log_error();
            }
        );

        if !webview_check.await.unwrap_or(false) {
            return Err("Webview optimal state check failed".into());
        }

        FULL_STATE.rcu(|state| {
            let mut state = state.cloned();
            state.complete_initialization(&RESOURCES);
            state
        });

        Ok(())
    }

    pub async fn start() -> Result<()> {
        let state = FULL_STATE.load();
        rust_i18n::set_locale(state.locale());

        if state.is_weg_enabled() {
            #[cfg(target_os = "windows")]
            crate::windows_api::app_bar::enforce_arw_hide_minimized_windows();

            // Hand the taskbar over only once the NAI OS dock can actually
            // replace it. Hiding here (before any widget webview mounts) is the
            // "the update left me with no taskbar" experience: every MSIX
            // update restarts the shell, WebView2 cold-start can fail and retry
            // for up to a minute, and the native taskbar was already gone. The
            // service restores it if the app dies; this covers the app being
            // alive while the dock is not up yet (or failed to mount at all).
            std::thread::spawn(hand_over_taskbar_when_dock_ready);
        }

        // Dock-window watchdog runs for the whole process lifetime; it no-ops
        // while WEG is disabled and starts its visibility latch on the first
        // visible dock window.
        std::thread::spawn(monitor_dock_window);

        // The widget webviews are created immediately (on a background thread)
        // inside `WIDGET_MANAGER.reconcile()`. Some widgets pass the background
        // window as their native owner / parent (e.g. the window-manager overlay),
        // and WebView2 also wants a valid parent HWND to host its controller in.
        // When `reconcile()` runs before the background window exists, the first
        // widget creation fails with HRESULT 0x80070490 ("Element not found") →
        // `RawHandleError(Unavailable)`. Create the background window FIRST so a
        // cold-start widget creation never races the shell infrastructure being
        // established.
        #[cfg(target_os = "windows")]
        {
            create_background_window()?;
            register_win_hook()?;

            // Keep-hot: pin the last few user-activated apps out of Windows'
            // background sleep (EcoQoS throttling / memory trimming) so a dock
            // click wakes them instantly instead of taking seconds.
            crate::modules::power_optimization::application::KeepHotManager::instance();
        }

        WIDGET_MANAGER.reconcile()?;
        crate::boot::record_global("widget.reconcile.complete");
        crate::measure!("reconcile", ());

        std::thread::spawn(init_clipboard_manager);

        start_discord_rpc()?;

        initialize_user_resources_watcher()?;

        let widgets = RESOURCES.widgets();
        let widget_refs: Vec<_> = widgets.iter().map(|w| w.as_ref()).collect();
        let (resolved, _) = resolve_shortcuts(&state.settings, &widget_refs);

        if !crate::cli::shortcuts::SHORTCUTS_PAUSED.load(std::sync::atomic::Ordering::Acquire) {
            ServicePipe::request(SvcAction::SetShortcuts(resolved))?;
        }

        Ok(())
    }

    pub fn on_settings_change(state: &AppSettings) -> Result<()> {
        update_discord_rpc(state.settings.drpc).log_error();
        rust_i18n::set_locale(state.locale());

        let widgets = RESOURCES.widgets();
        let widget_refs: Vec<_> = widgets.iter().map(|w| w.as_ref()).collect();
        let (resolved, has_conflicts) = resolve_shortcuts(&state.settings, &widget_refs);
        if has_conflicts {
            show_shortcut_conflict_popup().log_error();
        }
        if !crate::cli::shortcuts::SHORTCUTS_PAUSED.load(std::sync::atomic::Ordering::Acquire) {
            ServicePipe::request(SvcAction::SetShortcuts(resolved))?;
        }

        if state.is_weg_enabled() {
            // Same hand-over rule as startup: never hide the native taskbar
            // before a dock pod is actually ready.
            std::thread::spawn(hand_over_taskbar_when_dock_ready);
        } else {
            platform_factory().shell_platform().restore_native_taskbar();
        }

        // Re-emit user and session so streaming mode redaction takes effect immediately.
        reemit_user();
        reemit_session();

        // `activeIconPacks` may have changed: refresh the exported icon theme.
        crate::resources::icon_theme::request_export();
        Ok(())
    }

    pub fn is_auto_start_enabled() -> Result<bool> {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::System::TaskScheduler::{ITaskService, TaskScheduler};
            Com::run_with_context(|| unsafe {
                let task_service: ITaskService = Com::create_instance(&TaskScheduler)?;
                task_service.Connect(
                    &Default::default(),
                    &Default::default(),
                    &Default::default(),
                    &Default::default(),
                )?;
                let is_task_enabled = task_service
                    .GetFolder(&"\\NAI OS".into())
                    .and_then(|folder| folder.GetTask(&"NAI OS Service".into()))
                    .and_then(|task| task.Definition())
                    .and_then(|definition| definition.Triggers())
                    .and_then(|triggers| triggers.get_Item(1))
                    .is_ok();
                Ok(is_task_enabled)
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            Ok(false)
        }
    }

    pub fn set_auto_start(enabled: bool) -> Result<()> {
        ServicePipe::request(SvcAction::SetStartup(enabled))
    }
}

/// Hide the native Windows taskbar only after the NAI OS dock (`@seelen/weg`)
/// has at least one ready pod.
///
/// Hiding it before the dock can replace it is the "the update left me with no
/// taskbar" experience: an MSIX update restarts the shell, WebView2 cold-start
/// can fail and retry for up to a minute, and the native taskbar was already
/// gone. If the dock never mounts, the native taskbar simply stays — a usable
/// desktop beats a duplicate one — and the service watchdog (which requires a
/// ready dock when WEG is enabled) restarts the shell.
/// Keeps the desktop usable when the dock's WINDOW disappears while the app is
/// alive. Pod readiness alone kept the shell "healthy" with the native taskbar
/// hidden and no dock (observed twice live). Once the dock was visible, losing
/// every dock window restores the native taskbar AND suppresses the WinEvent
/// hook's hide so the restore sticks; when the dock is visible again the
/// taskbar is handed back. Transition-only, 2 s cadence.
fn monitor_dock_window() {
    use std::time::Duration;

    let mut ever_visible = false;
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if !FULL_STATE.load().is_weg_enabled() {
            ever_visible = false;
            DOCK_HIDE_SUPPRESSED.store(false, Ordering::Release);
            continue;
        }
        // Do not enumerate windows while the dock pod is still mounting: the
        // Tauri manager lock is held by the creation and this 2s watcher would
        // block the boot's ready handshake.
        if !WIDGET_MANAGER.is_widget_ready(&seelen_core::resource::WidgetId::known_weg()) {
            continue;
        }
        if dock_window_visible() {
            ever_visible = true;
            if DOCK_HIDE_SUPPRESSED.swap(false, Ordering::AcqRel) {
                log::info!("NAI OS dock window returned — handing the native taskbar back");
                platform_factory().shell_platform().hide_native_taskbar();
                #[cfg(target_os = "windows")]
                crate::windows_api::app_bar::schedule_heal();
            }
        } else if ever_visible && !DOCK_HIDE_SUPPRESSED.swap(true, Ordering::AcqRel) {
            log::warn!(
                "NAI OS dock window is not visible — restoring the native taskbar (hook hide suppressed)"
            );
            platform_factory().shell_platform().restore_native_taskbar();
        }
    }
}

fn hand_over_taskbar_when_dock_ready() {
    use seelen_core::resource::WidgetId;
    use std::time::{Duration, Instant};

    const POLL: Duration = Duration::from_millis(50);
    /// WebView2 cold-start retries can legitimately take a minute on a loaded
    /// machine; this only bounds the watcher thread's lifetime.
    const DEADLINE: Duration = Duration::from_secs(300);

    let started = Instant::now();
    while started.elapsed() < DEADLINE {
        if !FULL_STATE.load().is_weg_enabled() {
            // The settings handler owns hide/restore from this point on.
            return;
        }
        // Hand over as soon as the dock is Ready or visible so RegisterAppBar
        // does not race an unhidden native taskbar, then heal any bar that raced.
        if WIDGET_MANAGER.is_widget_ready(&WidgetId::known_weg()) || dock_window_visible() {
            platform_factory().shell_platform().hide_native_taskbar();
            #[cfg(target_os = "windows")]
            crate::windows_api::app_bar::schedule_heal();
            return;
        }
        std::thread::sleep(POLL);
    }
    log::warn!("NAI OS dock never became ready; keeping the native taskbar visible");
}
