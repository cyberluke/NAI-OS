use std::sync::{LazyLock, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

use slu_ipc::{AppIpc, IPC, messages::AppMessage};
use sysinfo::ProcessesToUpdate;

use crate::{
    enviroment::was_installed_using_msix,
    error::Result,
    exit,
    power::PowerState,
    shutdown::{hide_native_taskbar, restore_native_taskbar, visible_native_taskbars},
    string_utils::WindowsString,
    windows_api::com::Com,
};

/// How long to wait for the app to establish its IPC connection after an accepted
/// launch request. Explorer/AppX activation is asynchronous and cold starts (Tauri +
/// WebView2 setup) can take several seconds before opening the IPC pipe.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// Widget-readiness grace: the app can hold its IPC pipe open while every widget
/// webview failed to create (transient boot-time WebView2 failure) — a zombie
/// with the native taskbar already hidden and no dock. Widgets self-heal through
/// bounded creation retries + 30s cooldowns, so a real boot mounts within ~2 min;
/// 3 minutes is a generous grace before the service restores the taskbar and
/// restarts the app (bounded by `MAX_CRASHES`).
const HEALTH_GRACE: Duration = Duration::from_secs(180);

/// Hard timeout for one widget-readiness probe round-trip (local pipe).
const HEALTH_QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// How long to wait for a killed app and its WebView2 profile processes to
/// release the shared user-data folder before activating a replacement.
///
/// `kill()` only requests termination. A replacement activated 500 ms later can
/// attach to `%LOCALAPPDATA%\com.naios.nai-os\{gpu,no-gpu}\EBWebView` while the
/// previous browser process is still shutting down. Observed live on
/// 2026-12-01 (12:39:51 and 12:52:47 service kills): the replacement's
/// `@seelen/wallpaper-manager`, `@seelen/fancy-toolbar` and `@seelen/weg`
/// webviews fetched their entry bundle but never evaluated it, so the loader
/// logged `Mount prove failed ... frontend never reached Ready` and reloaded
/// them until the 180 s zombie restart. Poll the actual processes instead of
/// guessing a delay; the bound only keeps a wedged WebView2 from blocking the
/// supervisor.
const APP_TEARDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const APP_TEARDOWN_POLL: Duration = Duration::from_millis(250);

/// Cadence of the post-boot dock-window supervisor. Pod readiness is not
/// window visibility; a dock whose window vanished while its pod stayed Ready
/// used to leave the native taskbar hidden forever.
const DOCK_PROBE_INTERVAL: Duration = Duration::from_secs(3);

/// IPC timeout for one dock-window probe (local pipe).
const DOCK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Consecutive failed IPC probes required before killing an app whose
/// `NAI-OS.exe` process is still alive. Prevents a single 1-second
/// `ERROR_PIPE_BUSY` spike (e.g., tray icon burst) from killing a healthy shell
/// while keeping immediate recovery when `NAI-OS.exe` actually exited.
const CONSECUTIVE_DISCONNECT_THRESHOLD: u32 = 3;

/// Grace window given to child WebView2 processes to exit cleanly after
/// `NAI-OS.exe` is terminated before force-killing orphaned profile processes.
const WEBVIEW_GRACEFUL_EXIT_WAIT: Duration = Duration::from_millis(1500);

static RESTART_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
static RESTART_GRACE_DEADLINE_MS: AtomicU64 = AtomicU64::new(0);

fn restart_monotonic_ms() -> u64 {
    RESTART_EPOCH.elapsed().as_millis() as u64 + 1
}

/// Called over IPC right before `NAI-OS` executes an intentional restart:
/// immediately restores the native taskbar (reviving Explorer shell if missing)
/// and arms a full startup grace window so the monitor waits cleanly instead
/// of killing the newly spawned `NAI-OS` process mid-boot.
pub fn notify_restarting() {
    let deadline_ms = restart_monotonic_ms().saturating_add(STARTUP_TIMEOUT.as_millis() as u64);
    RESTART_GRACE_DEADLINE_MS.store(deadline_ms, Ordering::Release);
    crate::log_error!(restore_native_taskbar());
    if visible_native_taskbars()
        .map(|bars| bars.is_empty())
        .unwrap_or(true)
    {
        crate::log_error!(crate::shutdown::force_restore_native_taskbar());
    }
    log::info!(
        "NAI OS restart notified — native taskbar restored and {}s restart grace armed",
        STARTUP_TIMEOUT.as_secs()
    );
}

fn take_restart_grace(now: Instant) -> Option<Instant> {
    let deadline_ms = RESTART_GRACE_DEADLINE_MS.swap(0, Ordering::AcqRel);
    if deadline_ms == 0 {
        return None;
    }
    let remaining_ms = deadline_ms.saturating_sub(restart_monotonic_ms());
    Some(now + Duration::from_millis(remaining_ms.max(5_000)))
}

/// Payload of the app's `AppMessage::HealthQuery` response.
#[derive(serde::Deserialize)]
struct HealthReport {
    #[serde(rename = "widgetsReady")]
    widgets_ready: bool,
    #[serde(default, rename = "dockVisible")]
    dock_visible: bool,
    #[serde(default, rename = "wegEnabled")]
    weg_enabled: bool,
}

/// One app health probe (widget readiness + real dock-window visibility).
fn probe_health(timeout: Duration) -> Option<HealthReport> {
    AppIpc::send_sync_for_payload(&AppMessage::HealthQuery, timeout)
        .ok()
        .and_then(|payload| {
            payload
                .as_deref()
                .and_then(|raw| serde_json::from_str::<HealthReport>(raw).ok())
        })
}

/// Current MSIX family (`Publisher` = `CN="Borpas, s.r.o.", O="Borpas, s.r.o.", L=Ostrava, S=Moravia-Silesia, C=CZ`).
/// Used only when this process is not running inside the package.
const PACKAGED_APP_AUMID: &str = "NAI.NAIOS_0kmxdvg8axcr2!App";

/// How long to wait for the app to restore its IPC pipe after a system resume.
/// Tauri's async runtime can take several seconds to fully re-initialize.
const RESUME_GRACE: Duration = Duration::from_secs(10);

/// Max consecutive failures before giving up and stopping the service.
/// Debug builds allow a few failures too: under heavy dev load the app can
/// legitimately freeze for a few seconds (capture storms, CPU starvation),
/// which a single 1s IPC poll misreads as a crash. Stopping the service on
/// the first hiccup turns a transient freeze into a full widget reload
/// cascade, so debug tolerates a small run. Release keeps the strict five.
const MAX_CRASHES: u32 = if cfg!(debug_assertions) { 3 } else { 5 };

static POWER_STATE: LazyLock<PowerState> = LazyLock::new(PowerState::default);

pub fn on_system_suspend() {
    log::info!("System suspending — pausing app health checks.");
    POWER_STATE.suspend();
}

pub fn on_system_resume() {
    log::info!("System resuming — will restore app health checks after grace window.");
    POWER_STATE.resume();
}

/// Requests an app launch and reports whether the shell/activator accepted it.
pub fn request_app_launch() -> bool {
    launch_seelen_ui()
        .inspect_err(|err| log::error!("Failed to request NAI OS launch: {err:?}"))
        .is_ok()
}

#[derive(Debug, PartialEq, Eq)]
enum ConnectionStatus {
    Connected,
    Waiting,
    Missing,
}

impl ConnectionStatus {
    fn observe(connected: bool, grace_until: &mut Option<Instant>, now: Instant) -> Self {
        if connected {
            *grace_until = None;
            Self::Connected
        } else if grace_until.is_some_and(|deadline| now < deadline) {
            Self::Waiting
        } else {
            Self::Missing
        }
    }
}

/// Widget-health grace for a monitor that may start against an app that is
/// already connected and still mounting.
///
/// Always `Some`: correctness must not depend on whether THIS monitor launched
/// the app. The service is also started under an already-running app at logon,
/// by an installer, or by a manual service restart.
fn initial_health_grace(now: Instant) -> Option<Instant> {
    Some(now + HEALTH_GRACE)
}

/// A connected app that has never mounted a widget is a zombie boot only after
/// the full grace has expired. `health_grace_until == None` means "no grace" and
/// is never used for a freshly started monitor.
fn is_widgetless_zombie(
    app_ever_ready: bool,
    widgets_ready: bool,
    health_grace_until: Option<Instant>,
    now: Instant,
) -> bool {
    !app_ever_ready && !widgets_ready && health_grace_until.is_none_or(|deadline| now >= deadline)
}

/// Starts monitoring the NAI OS app for the current session and restarts it automatically
/// when it crashes or fails to start.
///
/// `app_just_launched` should be `true` when the caller already launched the app so that the
/// monitor gives it a startup grace window before counting a failure.
pub fn start_app_monitoring(app_just_launched: bool) {
    std::thread::spawn(move || {
        let mut crash_count = 0u32;
        // Reflect reality, not "assume connected": if the service starts before
        // the app's IPC pipe exists, the first successful connection must take
        // the reconnected branch below and grant a fresh health grace. Assuming
        // `true` here would keep an old (possibly expired) deadline and could
        // kill a freshly launched app on its first probe.
        let mut app_was_connected = AppIpc::can_stablish_connection();
        // Absolute deadline until which IPC failures are ignored (startup / resume grace).
        let mut grace_until: Option<Instant> =
            app_just_launched.then(|| Instant::now() + STARTUP_TIMEOUT);
        let mut last_awake = 0u64;
        // Widget-readiness health: the app can be connected over IPC while every
        // widget webview failed to create (transient boot-time WebView2 failure,
        // native taskbar already hidden). `health_grace_until` bounds how long an
        // app may stay widget-less before it is treated as a zombie;
        // `app_ever_ready` latches the first successful mount so
        // reloads/slow per-widget recovery are never misjudged.
        //
        // Always grant the grace, even when `app_just_launched` is false. The
        // service regularly starts while NAI OS is already connected (logon
        // starts both; an installer or `service force-restart` relaunches the
        // service under a running app) and the app may still be mounting its
        // first webviews. With no deadline, the first 1 s probe below declares
        // "no widget reached Ready within 180s" for an app that has been up for
        // one second and kills a healthy boot. Live evidence 2026-12-01
        // 12:39:49/12:52:46: every service start killed the app mid-mount; the
        // 500 ms replacement launch then left wallpaper-manager/fancy-toolbar/weg
        // stuck before `Widget.self.init` ("Mount prove failed ... attempt N").
        let mut health_grace_until: Option<Instant> = initial_health_grace(Instant::now());
        let mut app_ever_ready = false;
        // Dock-window supervisor state: transition-only, so it never fights a
        // legitimate fullscreen/auto-hide change.
        let mut last_dock_visible: Option<bool> = None;
        let mut last_dock_probe = Instant::now();
        let mut restart_floor_until: Option<Instant> = None;
        let mut consecutive_disconnects: u32 = 0;

        loop {
            std::thread::sleep(Duration::from_secs(1));

            if crate::EXITING.load(Ordering::SeqCst) {
                return;
            }

            // ── Suspend / resume handling ─────────────────────────────────────────────

            let Some(awake) = POWER_STATE.awake_generation() else {
                continue;
            };

            if last_awake != awake {
                // First iteration after waking up: reset failure state and grant a generous
                // grace window so the app has time to restore its IPC pipe.
                last_awake = awake;
                crash_count = 0;
                consecutive_disconnects = 0;
                app_was_connected = true;
                grace_until = Some(Instant::now() + RESUME_GRACE);
                health_grace_until = initial_health_grace(Instant::now());
                last_dock_visible = None;
                last_dock_probe = Instant::now();
                log::info!(
                    "Resumed from sleep — crash counter reset, granting {}s grace window.",
                    RESUME_GRACE.as_secs()
                );
                continue;
            }

            let now = Instant::now();
            if let Some(deadline) = take_restart_grace(now) {
                crash_count = 0;
                consecutive_disconnects = 0;
                app_ever_ready = false;
                app_was_connected = false;
                last_dock_visible = None;
                grace_until = Some(deadline);
                health_grace_until = initial_health_grace(now);
                restart_floor_until = Some(now + Duration::from_secs(3));
                log::info!("Supervisor entered intentional restart grace window.");
                continue;
            }

            // ── Normal health check ───────────────────────────────────────────────────

            let mut health_failed = false;
            let connected = AppIpc::can_stablish_connection();
            if restart_floor_until.is_some_and(|floor| now < floor) {
                if !connected {
                    // Old process finished tearing down; transition cleanly to waiting.
                    restart_floor_until = None;
                }
                continue;
            }
            restart_floor_until = None;
            match ConnectionStatus::observe(connected, &mut grace_until, Instant::now()) {
                ConnectionStatus::Connected => {
                    consecutive_disconnects = 0;
                    if !app_was_connected {
                        log::info!("NAI OS reconnected successfully, resetting crash counter.");
                        crash_count = 0;
                        // The app was just (re)launched or connected on its own; we
                        // do not know how old it is, so grant a full health grace
                        // before judging widget readiness.
                        health_grace_until = initial_health_grace(Instant::now());
                    }
                    app_was_connected = true;

                    if app_ever_ready {
                        // Mounted once — per-widget watchdogs handle reloads/hangs.
                        // The service also supervises the ONE invariant that a
                        // per-widget watchdog cannot see: the dock WINDOW. If it
                        // vanishes while its pod stays Ready, the native taskbar
                        // must come back; if it returns, the taskbar is handed back.
                        if last_dock_probe.elapsed() >= DOCK_PROBE_INTERVAL {
                            last_dock_probe = Instant::now();
                            if let Some(report) = probe_health(DOCK_PROBE_TIMEOUT) {
                                if report.weg_enabled {
                                    if !report.dock_visible {
                                        if last_dock_visible != Some(false)
                                            || visible_native_taskbars().is_ok_and(|bars| bars.is_empty())
                                        {
                                            log::warn!(
                                                "NAI OS dock window is not visible — ensuring native taskbar is visible"
                                            );
                                            crate::log_error!(restore_native_taskbar());
                                            if visible_native_taskbars().is_ok_and(|bars| bars.is_empty()) {
                                                crate::log_error!(crate::shutdown::force_restore_native_taskbar());
                                            }
                                        }
                                        last_dock_visible = Some(false);
                                    } else {
                                        if last_dock_visible == Some(false) {
                                            log::info!(
                                                "NAI OS dock window is visible again — hiding the native taskbar"
                                            );
                                            hide_native_taskbar();
                                        } else if matches!(
                                            visible_native_taskbars(),
                                            Ok(ref bars) if !bars.is_empty()
                                        ) {
                                            // Explorer can recreate Shell_TrayWnd without the dock
                                            // ever losing visibility (shell recovery/restart). The
                                            // transition above would miss that new taskbar and it
                                            // would sit above the dock until the next cycle.
                                            log::info!(
                                                "Native taskbar reappeared while the dock is visible — hiding it again"
                                            );
                                            hide_native_taskbar();
                                        }
                                        last_dock_visible = Some(true);
                                    }
                                } else {
                                    last_dock_visible = Some(true);
                                }
                            }
                        }
                        continue;
                    }

                    // Probe actual widget readiness. Any error/timeout is "not ready yet".
                    let widgets_ready = probe_health(HEALTH_QUERY_TIMEOUT)
                        .map(|report| report.widgets_ready)
                        .unwrap_or(false);

                    if widgets_ready {
                        log::info!("NAI OS widgets are ready, clearing health grace.");
                        app_ever_ready = true;
                        health_grace_until = None;
                        continue;
                    }

                    // Still within the boot grace (creation retries + cooldowns): wait.
                    if !is_widgetless_zombie(
                        app_ever_ready,
                        widgets_ready,
                        health_grace_until,
                        Instant::now(),
                    ) {
                        continue;
                    }

                    // Connected, but no widget ever reached Ready within the grace
                    // window: zombie boot. The native taskbar is already hidden, so
                    // fall through to the failure path to restore it and restart.
                    log::warn!(
                        "NAI OS is connected but no widget reached Ready within {:.0}s — treating as failed boot.",
                        HEALTH_GRACE.as_secs_f64()
                    );
                    health_failed = true;
                }
                ConnectionStatus::Waiting => {
                    consecutive_disconnects = 0;
                    continue;
                }
                ConnectionStatus::Missing => {
                    if app_was_connected {
                        let host_alive = has_live_nai_os_host();
                        if !should_trigger_disconnect_recovery(
                            &mut consecutive_disconnects,
                            host_alive,
                        ) {
                            log::warn!(
                                "NAI OS IPC probe missed ({consecutive_disconnects}/{CONSECUTIVE_DISCONNECT_THRESHOLD}) while host process is still alive; deferring recovery."
                            );
                            continue;
                        }
                    }
                    consecutive_disconnects = 0;
                }
            }

            // ── App is not reachable via IPC (or failed zombie health) ───────────────

            // IPC probes can fail or time out because a suspend started while the probe
            // was in flight; never count or recover across a power transition.
            if !POWER_STATE.still_awake(awake) {
                continue;
            }

            // Failure: either the app was connected and just disappeared (runtime crash),
            // or a grace window expired without the app establishing IPC, or the app is
            // connected but never mounted a single widget (zombie boot).
            app_was_connected = false;
            crash_count += 1;
            if health_failed {
                log::warn!(
                    "NAI OS is a widget-less zombie (failure #{crash_count}/{MAX_CRASHES})."
                );
            } else {
                log::warn!("NAI OS is not running (failure #{crash_count}/{MAX_CRASHES}).");
            }

            // Safety net: the app hides the native Windows taskbar while it runs. If the
            // app crashed/hung, that hidden taskbar would leave the user with no taskbar
            // at all until the app restarts AND its widgets come back up. Restore it now
            // so the desktop is never left unusable mid-restart; the app re-hides it on
            // its next successful start.
            crate::log_error!(restore_native_taskbar());

            if crash_count > MAX_CRASHES {
                log::error!("NAI OS failed {crash_count} times in a row, stopping service.");
                break;
            }

            crate::log_error!(kill_all_seelen_ui_processes());
            if !wait_for_app_teardown(APP_TEARDOWN_TIMEOUT) {
                log::warn!(
                    "Previous NAI OS/WebView2 processes still present after {}s; relaunching anyway.",
                    APP_TEARDOWN_TIMEOUT.as_secs()
                );
            }

            // Linear back-off: 500 ms, 1000 ms, 1500 ms, …
            let backoff = Duration::from_millis(500 * crash_count as u64);
            log::info!("Restarting NAI OS in {}ms…", backoff.as_millis());
            std::thread::sleep(backoff);
            if !POWER_STATE.still_awake(awake) {
                continue;
            }
            grace_until = request_app_launch().then(|| Instant::now() + STARTUP_TIMEOUT);
            health_grace_until = initial_health_grace(Instant::now());
            app_ever_ready = false;
            last_dock_visible = None;
            last_dock_probe = Instant::now();
        }

        log::error!("NAI OS monitoring stopped after repeated failures.");
        exit(1);
    });
}

/// Start the app on the interactive (unelevated) session.
///
/// Never go through `explorer.exe <target>`: a missing/stale `shell:AppsFolder`
/// AUMID or a bare file path makes Explorer open This PC / Home / Documents
/// instead of the app (observed as ~6 folder windows per crash-restart cycle).
pub fn launch_seelen_ui() -> Result<()> {
    if was_installed_using_msix() {
        let aumid = packaged_app_aumid();
        log::info!("Activating packaged NAI OS ({aumid})");
        activate_packaged_app(&aumid)
    } else {
        let path = std::env::current_exe()?
            .with_file_name("NAI-OS.exe")
            .to_string_lossy()
            .to_string();
        log::info!("Launching NAI OS unelevated via shell: {path}");
        shell_execute_unelevated(&path)
    }
}

fn packaged_app_aumid() -> String {
    current_package_family_name()
        .filter(|family| !family.is_empty())
        .map(|family| format!("{family}!App"))
        .unwrap_or_else(|| PACKAGED_APP_AUMID.to_string())
}

fn current_package_family_name() -> Option<String> {
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;
    use windows::core::PWSTR;

    let mut len = 0u32;
    let _ = unsafe { GetCurrentPackageFamilyName(&mut len, None) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) }
        .ok()
        .ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let name = String::from_utf16_lossy(&buf[..end]);
    (!name.is_empty()).then_some(name)
}

fn activate_packaged_app(aumid: &str) -> Result<()> {
    use windows::Win32::UI::Shell::{
        AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
    };
    Com::run_with_context(|| unsafe {
        let activator: IApplicationActivationManager =
            Com::create_instance(&ApplicationActivationManager)?;
        let app = WindowsString::from_str(aumid);
        let args = WindowsString::from_str("");
        activator.ActivateApplication(app.as_pcwstr(), args.as_pcwstr(), AO_NONE)?;
        Ok(())
    })
}

/// Launch as the current interactive user, borrowing the existing shell's
/// medium-integrity token when this scheduled-task service is elevated.
/// WTSQueryUserToken is deliberately not used: this is not a LocalSystem service.
fn shell_execute_unelevated(path: &str) -> Result<()> {
    use windows::Win32::{
        Foundation::HANDLE,
        Security::{
            DuplicateTokenEx, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
            IsValidSid, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
            TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation,
            TokenIntegrityLevel, TokenPrimary, TokenSessionId,
        },
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            Threading::{
                CREATE_PROCESS_LOGON_FLAGS, CREATE_UNICODE_ENVIRONMENT, CreateProcessWithTokenW,
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_INFORMATION,
                PROCESS_QUERY_LIMITED_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
            },
        },
        UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId, SW_SHOWNORMAL},
    };
    use windows::core::Owned;

    struct Environment(*mut core::ffi::c_void);
    impl Drop for Environment {
        fn drop(&mut self) {
            if let Err(error) = unsafe { DestroyEnvironmentBlock(self.0) } {
                log::warn!("Could not release child environment: {error}");
            }
        }
    }

    fn is_elevated(token: HANDLE) -> Result<bool> {
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut size,
            )?;
        }
        Ok(elevation.TokenIsElevated != 0)
    }

    unsafe {
        let executable = std::path::Path::new(path);
        if !executable.is_absolute() || path.contains('\0') || path.contains('"') {
            return Err("GUI executable must be an absolute, unquoted path".into());
        }
        let directory = executable.parent().ok_or("GUI path has no directory")?;
        let mut own_token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own_token)?;
        let own_token = Owned::new(own_token);
        if !is_elevated(*own_token)? {
            std::process::Command::new(path)
                .current_dir(directory)
                .spawn()?;
            return Ok(());
        }

        let mut shell = GetShellWindow();
        if shell.0.is_null() {
            crate::shutdown::ensure_native_desktop_shell();
            shell = GetShellWindow();
        }
        if shell.0.is_null() {
            return Err("interactive shell is not ready".into());
        }
        let mut shell_pid = 0;
        if GetWindowThreadProcessId(shell, Some(&mut shell_pid)) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        let shell_process = Owned::new(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            shell_pid,
        )?);
        let mut shell_token = HANDLE::default();
        OpenProcessToken(
            *shell_process,
            TOKEN_QUERY | TOKEN_DUPLICATE,
            &mut shell_token,
        )?;
        let shell_token = Owned::new(shell_token);

        let mut session_id = 0u32;
        let mut size = 0;
        GetTokenInformation(
            *shell_token,
            TokenSessionId,
            Some((&mut session_id as *mut u32).cast()),
            std::mem::size_of::<u32>() as u32,
            &mut size,
        )?;
        if session_id != crate::windows_api::WindowsApi::current_session_id()
            || is_elevated(*shell_token)?
        {
            return Err("no unelevated shell in the service session".into());
        }

        size = 0;
        let _ = GetTokenInformation(*shell_token, TokenIntegrityLevel, None, 0, &mut size);
        if size < std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
            return Err("shell integrity level is unavailable".into());
        }
        let mut label = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        GetTokenInformation(
            *shell_token,
            TokenIntegrityLevel,
            Some(label.as_mut_ptr().cast()),
            size,
            &mut size,
        )?;
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if !IsValidSid(sid).as_bool() {
            return Err("invalid shell integrity SID".into());
        }
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 || !(0x2000..0x3000).contains(&*GetSidSubAuthority(sid, u32::from(count) - 1))
        {
            return Err("shell token is not medium integrity".into());
        }

        let mut primary = HANDLE::default();
        DuplicateTokenEx(
            *shell_token,
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        )?;
        let primary = Owned::new(primary);
        let mut environment = std::ptr::null_mut();
        CreateEnvironmentBlock(&mut environment, Some(*primary), false)?;
        let environment = Environment(environment);

        let app = WindowsString::from_str(path);
        let mut cmdline = WindowsString::from_str(format!("\"{path}\""));
        let directory = WindowsString::from_os_string(directory);
        let mut desktop = WindowsString::from_str(r"winsta0\default");
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_pwstr(),
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: SW_SHOWNORMAL.0 as u16,
            ..Default::default()
        };
        let mut proc_info = PROCESS_INFORMATION::default();
        CreateProcessWithTokenW(
            *primary,
            CREATE_PROCESS_LOGON_FLAGS(0),
            app.as_pcwstr(),
            Some(cmdline.as_pwstr()),
            CREATE_UNICODE_ENVIRONMENT,
            Some(environment.0.cast_const()),
            directory.as_pcwstr(),
            &startup,
            &mut proc_info,
        )?;
        let _process = Owned::new(proc_info.hProcess);
        let _thread = Owned::new(proc_info.hThread);
        Ok(())
    }
}

/// True for the NAI OS host or a WebView2 process attached to its profile.
/// Only used to wait for teardown after `kill_all_seelen_ui_processes`; the
/// host executable name and the profile path are the identity, not a guessed
/// process-tree shape.
fn is_nai_os_process(exe: &std::path::Path, cmd: &[std::ffi::OsString]) -> bool {
    let is_named = |name: &str| {
        exe.file_name()
            .is_some_and(|file| file.eq_ignore_ascii_case(name))
    };
    if is_named("NAI-OS.exe") {
        return true;
    }
    is_named("msedgewebview2.exe")
        && cmd.iter().any(|arg| {
            let arg = arg.to_string_lossy();
            arg.contains("--webview-exe-name=NAI-OS.exe")
                || (arg.starts_with("--user-data-dir=") && arg.contains("com.naios.nai-os"))
        })
}

/// Wait (bounded) until no NAI OS host/WebView2 process remains in this
/// session. Returns `false` when the bound expired first.
fn wait_for_app_teardown(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let session = crate::windows_api::WindowsApi::current_session_id();
    let mut sys = sysinfo::System::new();
    loop {
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing()
                .with_exe(sysinfo::UpdateKind::Always)
                .with_cmd(sysinfo::UpdateKind::Always),
        );
        let still_alive = sys.processes().values().any(|process| {
            process
                .session_id()
                .is_some_and(|id| id.as_u32() == session)
                && process
                    .exe()
                    .is_some_and(|exe| is_nai_os_process(exe, process.cmd()))
        });
        if !still_alive {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(APP_TEARDOWN_POLL);
    }
}

fn should_trigger_disconnect_recovery(consecutive_misses: &mut u32, host_alive: bool) -> bool {
    if !host_alive {
        *consecutive_misses = 0;
        return true;
    }
    *consecutive_misses = consecutive_misses.saturating_add(1);
    *consecutive_misses >= CONSECUTIVE_DISCONNECT_THRESHOLD
}

fn has_live_nai_os_host() -> bool {
    let current_session = crate::windows_api::WindowsApi::current_session_id();
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::Always),
    );
    sys.processes().values().any(|p| {
        p.session_id()
            .is_some_and(|id| id.as_u32() == current_session)
            && p.exe().is_some_and(|exe| {
                exe.file_name()
                    .is_some_and(|file| file.eq_ignore_ascii_case("NAI-OS.exe"))
            })
    })
}

pub fn kill_all_seelen_ui_processes() -> Result<()> {
    log::info!("Killing all NAI OS processes in current session");
    let current_session = crate::windows_api::WindowsApi::current_session_id();

    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing()
            .with_exe(sysinfo::UpdateKind::Always)
            .with_cmd(sysinfo::UpdateKind::Always),
    );
    let mut killed_hosts = 0usize;
    for process in sys.processes().values() {
        let in_session = process
            .session_id()
            .is_some_and(|id| id.as_u32() == current_session);
        let is_host = process.exe().is_some_and(|exe| {
            exe.file_name()
                .is_some_and(|file| file.eq_ignore_ascii_case("NAI-OS.exe"))
        });
        if in_session && is_host {
            process.kill();
            killed_hosts += 1;
        }
    }

    // Give WebView2 children a short grace window to exit on their own after the
    // host dies, then terminate any wedged/orphaned msedgewebview2.exe processes
    // still holding the NAI OS EBWebView user-data lock.
    if killed_hosts > 0 && wait_for_app_teardown(WEBVIEW_GRACEFUL_EXIT_WAIT) {
        return Ok(());
    }

    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing()
            .with_exe(sysinfo::UpdateKind::Always)
            .with_cmd(sysinfo::UpdateKind::Always),
    );
    let mut killed_orphans = 0usize;
    for process in sys.processes().values() {
        let in_session = process
            .session_id()
            .is_some_and(|id| id.as_u32() == current_session);
        if in_session
            && process
                .exe()
                .is_some_and(|exe| is_nai_os_process(exe, process.cmd()))
        {
            process.kill();
            killed_orphans += 1;
        }
    }
    if killed_orphans > 0 {
        log::warn!(
            "Terminated {killed_orphans} orphaned NAI OS / WebView2 process(es) still holding profile locks"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::Path;

    #[test]
    fn monitor_start_always_grants_widget_health_grace() {
        let now = Instant::now();
        let deadline =
            initial_health_grace(now).expect("a fresh monitor must have a grace deadline");
        assert!(deadline > now);
        // Regression: `app_just_launched == false` used to yield no deadline,
        // and the first probe killed a healthy boot with "no widget reached
        // Ready within 180s" one second after the service started.
        assert!(!is_widgetless_zombie(false, false, Some(deadline), now));
    }

    #[test]
    fn disconnect_recovery_debounces_transient_pipe_busy_when_host_is_alive() {
        let mut misses = 0;
        assert!(!should_trigger_disconnect_recovery(&mut misses, true));
        assert_eq!(misses, 1);
        assert!(!should_trigger_disconnect_recovery(&mut misses, true));
        assert_eq!(misses, 2);
        assert!(should_trigger_disconnect_recovery(&mut misses, true));
        assert_eq!(misses, 3);
    }

    #[test]
    fn disconnect_recovery_triggers_immediately_when_host_exited() {
        let mut misses = 0;
        assert!(should_trigger_disconnect_recovery(&mut misses, false));
        assert_eq!(misses, 0);
    }

    #[test]
    fn widgetless_boot_is_a_zombie_only_after_the_grace() {
        let now = Instant::now();
        let expired = now - Duration::from_secs(1);
        assert!(is_widgetless_zombie(false, false, Some(expired), now));
        // One mounted widget, or a previously mounted shell, is not a zombie.
        assert!(!is_widgetless_zombie(false, true, Some(expired), now));
        assert!(!is_widgetless_zombie(true, false, Some(expired), now));
        // `None` means there is no grace at all; never used for a fresh monitor.
        assert!(is_widgetless_zombie(false, false, None, now));
    }

    #[test]
    fn nai_os_host_and_webview_profile_processes_are_recognized() {
        assert!(is_nai_os_process(
            Path::new(
                r"C:\Program Files\WindowsApps\NAI.NAIOS_2.8.194.0_x64__w1kma8hx1t516\NAI-OS.exe"
            ),
            &[],
        ));

        let browser = [OsString::from("--webview-exe-name=NAI-OS.exe")];
        assert!(is_nai_os_process(Path::new("msedgewebview2.exe"), &browser));

        let renderer = [OsString::from(
            r"--user-data-dir=C:\Users\x\AppData\Local\com.naios.nai-os\gpu\EBWebView",
        )];
        assert!(is_nai_os_process(
            Path::new("msedgewebview2.exe"),
            &renderer
        ));

        let foreign = [OsString::from(
            r"--user-data-dir=C:\Users\x\AppData\Local\Packages\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\LocalState",
        )];
        assert!(!is_nai_os_process(
            Path::new("msedgewebview2.exe"),
            &foreign
        ));
        assert!(!is_nai_os_process(Path::new("explorer.exe"), &[]));
        assert!(!is_nai_os_process(Path::new("nai-os-service.exe"), &[]));
    }

    #[test]
    fn slow_cold_start_connects_and_subsequent_disconnect_is_immediate() {
        let start = Instant::now();
        let ready = start + Duration::from_secs(10);
        let mut deadline = Some(start + STARTUP_TIMEOUT);
        assert_eq!(
            ConnectionStatus::observe(false, &mut deadline, ready),
            ConnectionStatus::Waiting
        );
        assert_eq!(
            ConnectionStatus::observe(true, &mut deadline, ready),
            ConnectionStatus::Connected
        );
        assert_eq!(
            ConnectionStatus::observe(false, &mut deadline, ready + Duration::from_secs(1)),
            ConnectionStatus::Missing
        );
    }

    #[test]
    fn missing_ipc_is_reported_at_deadline_or_without_a_launch_request() {
        let now = Instant::now();
        let mut deadline = Some(now);
        assert_eq!(
            ConnectionStatus::observe(false, &mut deadline, now),
            ConnectionStatus::Missing
        );
        assert_eq!(
            ConnectionStatus::observe(false, &mut None, now),
            ConnectionStatus::Missing
        );
    }

    #[test]
    fn restart_grace_arms_deadline_and_consumes_once() {
        let now = Instant::now();
        let deadline_ms = restart_monotonic_ms().saturating_add(STARTUP_TIMEOUT.as_millis() as u64);
        RESTART_GRACE_DEADLINE_MS.store(deadline_ms, Ordering::Release);
        let consumed = take_restart_grace(now).expect("restart grace must be armed");
        assert!(consumed >= now + Duration::from_secs(5));
        assert!(take_restart_grace(now).is_none());
    }
}
