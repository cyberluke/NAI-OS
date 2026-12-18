use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::FOLDERID_LocalAppData,
        WindowsAndMessaging::{
            ARW_HIDE, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW,
            GetShellWindow, IsWindowVisible, MINIMIZEDMETRICS, MINIMIZEDMETRICS_ARRANGE, MSG,
            PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SMTO_ABORTIFHUNG, SMTO_NORMAL,
            SPI_GETMINIMIZEDMETRICS, SPI_SETMINIMIZEDMETRICS, SPIF_SENDCHANGE, SW_HIDE,
            SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW,
            SystemParametersInfoW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROY,
            WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
        },
    },
};

use crate::{
    error::Result,
    string_utils::WindowsString,
    windows_api::{
        WindowsApi,
        app_bar::{AppBarData, AppBarDataState},
        iterator::WindowEnumerator,
    },
};

/// Tracks whether we actually hid the native taskbar, so we only restore it
/// when it was hidden by us (avoids unnecessary restores on settings changes/shutdown).
static NATIVE_TASKBAR_HIDDEN: AtomicBool = AtomicBool::new(false);

/// Guards against a thread storm: the shell emits `EVENT_OBJECT_SHOW` for the
/// same taskbar several times while it is being hidden (secondary monitors,
/// Explorer restarts), and every event used to spawn another 10-attempt hide
/// thread. One in-flight hide loop is enough — it re-hides every taskbar window
/// it knows about for its whole duration.
static HIDE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// Original `MINIMIZEDMETRICS.iArrange` captured before applying `ARW_HIDE`,
/// so restoring the native taskbar restores Windows' prior minimized-window arrangement.
static ORIGINAL_MINIMIZED_ARRANGE_SAVED: AtomicBool = AtomicBool::new(false);
static ORIGINAL_MINIMIZED_ARRANGE: AtomicI32 = AtomicI32::new(0);

static SHELL_REVIVAL_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
static LAST_SHELL_REVIVAL_MS: AtomicU64 = AtomicU64::new(0);
static UPGRADE_HOLD_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
const SHELL_REVIVAL_COOLDOWN_MS: u64 = 15_000;
const UPGRADE_HOLD_TTL_MS: u64 = 30_000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

pub fn set_upgrade_hold(active: bool) {
    if active {
        let now_ms = SHELL_REVIVAL_EPOCH.elapsed().as_millis() as u64 + 1;
        UPGRADE_HOLD_UNTIL_MS.store(now_ms.saturating_add(UPGRADE_HOLD_TTL_MS), Ordering::Release);
        log::info!("Service armed 30s seamless upgrade work-area hold");
    } else {
        UPGRADE_HOLD_UNTIL_MS.store(0, Ordering::Release);
    }
}

pub fn is_upgrade_hold_active() -> bool {
    let until_ms = UPGRADE_HOLD_UNTIL_MS.load(Ordering::Acquire);
    if until_ms == 0 {
        return false;
    }
    let now_ms = SHELL_REVIVAL_EPOCH.elapsed().as_millis() as u64 + 1;
    if now_ms >= until_ms {
        UPGRADE_HOLD_UNTIL_MS.store(0, Ordering::Release);
        return false;
    }
    true
}

pub fn has_native_desktop_shell() -> bool {
    let shell_hwnd = unsafe { GetShellWindow() };
    !shell_hwnd.0.is_null() || !get_taskbars_handles().unwrap_or_default().is_empty()
}

/// Revives the Windows Desktop Shell (`explorer.exe` owning `Progman` and
/// `Shell_TrayWnd`) ONLY when both `GetShellWindow()` and `Shell_TrayWnd` are
/// completely absent (e.g. Explorer crashed and only `/factory -Embedding` file
/// windows remain). Never spawns when a shell already exists or during OS exit.
pub fn ensure_native_desktop_shell() -> bool {
    if has_native_desktop_shell() {
        return true;
    }
    if crate::EXITING.load(Ordering::Acquire) {
        return false;
    }

    let now_ms = SHELL_REVIVAL_EPOCH.elapsed().as_millis() as u64 + 1;
    let prev_ms = LAST_SHELL_REVIVAL_MS.load(Ordering::Acquire);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < SHELL_REVIVAL_COOLDOWN_MS {
        return has_native_desktop_shell();
    }
    if LAST_SHELL_REVIVAL_MS
        .compare_exchange(prev_ms, now_ms, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return has_native_desktop_shell();
    }

    let explorer_path = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("explorer.exe");

    log::warn!(
        "Windows Desktop Shell is missing (GetShellWindow=null, Shell_TrayWnd=0); launching {}",
        explorer_path.display()
    );

    if let Err(err) = std::process::Command::new(&explorer_path)
        .creation_flags(DETACHED_PROCESS)
        .spawn()
    {
        log::error!("Failed to start Windows Desktop Shell: {err:?}");
        return false;
    }

    for _ in 0..40 {
        if has_native_desktop_shell() {
            log::info!("Windows Desktop Shell recovered (Shell_TrayWnd/Progman alive)");
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    has_native_desktop_shell()
}

/// Durable record of "the shell layer hid the native taskbar and has not
/// restored it yet". The window state alone cannot survive a process that never
/// reaches its shutdown path (crash, `taskkill`, an MSIX update that kills the
/// package), so the intent is persisted *before* the first `SW_HIDE` and is
/// cleared only after every taskbar window has been shown again.
const TASKBAR_MARKER_NAME: &str = "native-taskbar-hidden";

fn taskbar_marker_path() -> Option<PathBuf> {
    let local = WindowsApi::known_folder(FOLDERID_LocalAppData)
        .ok()
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))?;
    Some(
        local
            .join("NAI")
            .join("OS")
            .join("state")
            .join(TASKBAR_MARKER_NAME),
    )
}

fn taskbar_marker_exists() -> bool {
    taskbar_marker_path().is_some_and(|path| path.is_file())
}

fn write_taskbar_marker() {
    let Some(path) = taskbar_marker_path() else {
        log::warn!("Could not resolve %LOCALAPPDATA%; native taskbar hide state is not durable");
        return;
    };
    let hidden_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let record = format!(
        "pid={} version={} hidden_at_unix_ms={hidden_at}\n",
        std::process::id(),
        env!("CARGO_PKG_VERSION")
    );
    if let Some(dir) = path.parent()
        && let Err(err) = std::fs::create_dir_all(dir)
    {
        log::warn!(
            "Could not create native taskbar state directory {}: {err}",
            dir.display()
        );
        return;
    }
    if let Err(err) = std::fs::write(&path, record) {
        log::warn!(
            "Could not persist native taskbar hide state at {}: {err}",
            path.display()
        );
    }
}

fn clear_taskbar_marker() {
    let Some(path) = taskbar_marker_path() else {
        return;
    };
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => log::warn!(
            "Could not clear native taskbar hide state at {}: {err}",
            path.display()
        ),
    }
}

pub fn get_taskbars_handles() -> Result<Vec<HWND>> {
    let mut founds = Vec::new();
    WindowEnumerator::new().for_each(|hwnd| {
        let class = WindowsApi::get_class(hwnd);
        if (class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd")
            && WindowsApi::get_title(hwnd).is_empty()
        {
            founds.push(hwnd);
        }
    })?;
    Ok(founds)
}

/// Native taskbar windows that are genuinely hidden with `SW_HIDE`.
///
/// Auto-hide is *not* this state: Windows keeps an auto-hidden taskbar window
/// visible and slides it off screen, so `IsWindowVisible` stays `true`. A
/// `Shell_TrayWnd` whose window is not visible can only have been hidden by a
/// third-party process (us), which makes this a reliable recovery signal even
/// when the durable marker was lost.
pub fn hidden_native_taskbars() -> Result<Vec<HWND>> {
    Ok(get_taskbars_handles()?
        .into_iter()
        .filter(|hwnd| !unsafe { IsWindowVisible(*hwnd).as_bool() })
        .collect())
}

/// Native taskbar windows the Shell currently shows.
///
/// Explorer can recreate `Shell_TrayWnd` while the dock stays visible (shell
/// recovery, Explorer restart). The hand-over is transition-based, so that new
/// taskbar would otherwise sit above the dock until the next hide/show cycle —
/// exactly the "original taskbar leaks through under the dock" report.
pub fn visible_native_taskbars() -> Result<Vec<HWND>> {
    Ok(get_taskbars_handles()?
        .into_iter()
        .filter(|hwnd| unsafe { IsWindowVisible(*hwnd).as_bool() })
        .collect())
}

fn detach_taskbar_guard(hwnd: HWND) {
    let msg = unsafe {
        let name = WindowsString::from_str(slu_ipc::taskbar_guard::DETACH_MESSAGE);
        RegisterWindowMessageW(name.as_pcwstr())
    };
    if msg == 0 {
        return;
    }
    let res = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            1500,
            None,
        )
    };
    if res.0 == 0 {
        log::debug!("TaskbarGuard detach did not acknowledge for hwnd={hwnd:?}");
    }
}

/// Shows every native taskbar (primary and secondary monitors) and leaves the
/// shell in the "always on top" state (auto-hide cleared). Errors on one window
/// never prevent the others from being restored.
fn show_native_taskbars() -> Result<usize> {
    let mut handles = get_taskbars_handles()?;
    if handles.is_empty() && !crate::EXITING.load(Ordering::Acquire) && ensure_native_desktop_shell() {
        handles = get_taskbars_handles()?;
    }
    let mut shown = 0usize;
    for hwnd in &handles {
        // Detach any sluhk.dll TaskbarGuard subclass and clear DWMWA_CLOAK before
        // showing the native taskbar so SW_SHOWNORMAL is never suppressed.
        detach_taskbar_guard(*hwnd);
        AppBarData::from_handle(*hwnd).set_state(AppBarDataState::AlwaysOnTop);
        match WindowsApi::show_window_async(hwnd.0 as isize, SW_SHOWNORMAL.0) {
            Ok(()) => shown += 1,
            Err(err) => log::warn!("Could not restore native taskbar hwnd={hwnd:?}: {err:?}"),
        }
    }
    Ok(shown)
}

pub fn ensure_minimized_windows_hidden() {
    let size = std::mem::size_of::<MINIMIZEDMETRICS>() as u32;
    let mut mm = MINIMIZEDMETRICS {
        cbSize: size,
        ..Default::default()
    };
    if let Err(err) = unsafe {
        SystemParametersInfoW(
            SPI_GETMINIMIZEDMETRICS,
            size,
            Some(&mut mm as *mut MINIMIZEDMETRICS as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    } {
        log::warn!("Could not read MINIMIZEDMETRICS: {err:?}");
        return;
    }

    if ORIGINAL_MINIMIZED_ARRANGE_SAVED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        ORIGINAL_MINIMIZED_ARRANGE.store(mm.iArrange.0, Ordering::Release);
    }

    if mm.iArrange.0 == ARW_HIDE {
        return;
    }

    mm.cbSize = size;
    mm.iArrange = MINIMIZEDMETRICS_ARRANGE(ARW_HIDE);
    if let Err(err) = unsafe {
        SystemParametersInfoW(
            SPI_SETMINIMIZEDMETRICS,
            size,
            Some(&mut mm as *mut MINIMIZEDMETRICS as *mut core::ffi::c_void),
            SPIF_SENDCHANGE,
        )
    } {
        log::warn!("Could not apply ARW_HIDE to MINIMIZEDMETRICS: {err:?}");
    }
}

pub fn restore_minimized_windows_arrangement() {
    if !ORIGINAL_MINIMIZED_ARRANGE_SAVED.swap(false, Ordering::AcqRel) {
        return;
    }

    let original = ORIGINAL_MINIMIZED_ARRANGE.load(Ordering::Acquire);
    let size = std::mem::size_of::<MINIMIZEDMETRICS>() as u32;
    let mut mm = MINIMIZEDMETRICS {
        cbSize: size,
        ..Default::default()
    };
    if let Err(err) = unsafe {
        SystemParametersInfoW(
            SPI_GETMINIMIZEDMETRICS,
            size,
            Some(&mut mm as *mut MINIMIZEDMETRICS as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    } {
        log::warn!("Could not read MINIMIZEDMETRICS before restore: {err:?}");
        return;
    }

    if mm.iArrange.0 == original {
        return;
    }

    mm.cbSize = size;
    mm.iArrange = MINIMIZEDMETRICS_ARRANGE(original);
    if let Err(err) = unsafe {
        SystemParametersInfoW(
            SPI_SETMINIMIZEDMETRICS,
            size,
            Some(&mut mm as *mut MINIMIZEDMETRICS as *mut core::ffi::c_void),
            SPIF_SENDCHANGE,
        )
    } {
        log::warn!("Could not restore MINIMIZEDMETRICS iArrange={original}: {err:?}");
    }
}

pub fn hide_native_taskbar() {
    // Persist the intent BEFORE the first SW_HIDE: a force-kill between the two
    // leaves a hidden taskbar that the next process can find and restore.
    write_taskbar_marker();
    NATIVE_TASKBAR_HIDDEN.store(true, Ordering::Release);
    ensure_minimized_windows_hidden();

    if HIDE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        let mut attempts = 0;
        while attempts < 10 && NATIVE_TASKBAR_HIDDEN.load(Ordering::Acquire) {
            match get_taskbars_handles() {
                Ok(handles) => {
                    for hwnd in &handles {
                        AppBarData::from_handle(*hwnd).set_state(AppBarDataState::AutoHide);
                    }
                    for hwnd in &handles {
                        let _ = WindowsApi::show_window_async(hwnd.0 as isize, SW_HIDE.0);
                    }
                }
                Err(err) => {
                    log::error!("Failed to get taskbars handles: {err:?}");
                    break;
                }
            }
            attempts += 1;
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        HIDE_IN_FLIGHT.store(false, Ordering::Release);
    });
}

pub fn restore_native_taskbar() -> Result<()> {
    if is_upgrade_hold_active() {
        log::debug!("Skipping native taskbar un-hide while seamless upgrade hold is active");
        return Ok(());
    }
    if NATIVE_TASKBAR_HIDDEN
        .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok(());
    }

    let shown = show_native_taskbars()?;
    restore_minimized_windows_arrangement();
    clear_taskbar_marker();
    log::info!("Restored native taskbar ({shown} window(s))");
    Ok(())
}

/// Unconditional restore for processes that did not hide the taskbar
/// themselves: `uninstall`, the release script before it force-kills the
/// running shell, and the service boot reconciler. Idempotent.
pub fn force_restore_native_taskbar() -> Result<usize> {
    set_upgrade_hold(false);
    NATIVE_TASKBAR_HIDDEN.store(false, Ordering::Release);
    let shown = show_native_taskbars()?;
    restore_minimized_windows_arrangement();
    clear_taskbar_marker();
    Ok(shown)
}

/// Adopt or heal the native-taskbar state left by a previous process.
///
/// Called once at service startup, before a shell app is launched. Two
/// independent signals are used because either one alone can be missing: the
/// durable marker (written before every hide) and the live window state.
///
/// - No marker and no hidden window: nothing to do.
/// - The app is already running (the service was restarted under it): the
///   taskbar SHOULD stay hidden, but this process must *own* that knowledge —
///   otherwise the crash-recovery path would later no-op and leave the desktop
///   with no taskbar.
/// - Otherwise a previous NAI OS process died without restoring: show the
///   taskbars now so the desktop is never left unusable.
pub fn reconcile_native_taskbar_at_boot(app_running: bool) {
    let hidden = match hidden_native_taskbars() {
        Ok(hidden) => hidden,
        Err(err) => {
            log::warn!("Could not inspect the native taskbar state: {err:?}");
            Vec::new()
        }
    };
    let marker = taskbar_marker_exists();
    if !marker && hidden.is_empty() {
        if !app_running && !has_native_desktop_shell() {
            log::warn!("No active NAI OS and no Windows Desktop Shell at boot; reviving native taskbar");
            ensure_native_desktop_shell();
        }
        return;
    }

    if app_running {
        NATIVE_TASKBAR_HIDDEN.store(true, Ordering::Release);
        write_taskbar_marker();
        ensure_minimized_windows_hidden();
        log::info!(
            "Adopted hidden native taskbar state from the running NAI OS (marker={marker}, hidden={})",
            hidden.len()
        );
        return;
    }

    log::warn!(
        "Recovering native taskbar left hidden by a previous NAI OS process (marker={marker}, hidden={})",
        hidden.len()
    );
    crate::log_error!(force_restore_native_taskbar());
}

unsafe extern "system" fn shutdown_window_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            // sent by the OS when it wants to shut down/log off/quiesce the process
            // (system shutdown, user logoff, or a package update needing us to exit).
            // Reacting here lets us call `exit()` promptly instead of idling in the
            // exit channel wait until the OS times out and force-kills us.
            WM_QUERYENDSESSION | WM_ENDSESSION => {
                log::info!("Received shutdown/quiesce request (msg={msg}), exiting service");
                crate::exit(0);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w_param, l_param)
    }
}

/// will lock until the window is closed
unsafe fn create_shutdown_window(done: &crossbeam_channel::Sender<()>) -> Result<()> {
    unsafe {
        let title = WindowsString::from_str("NAI OS Service Shutdown Window");
        let class = WindowsString::from_str("NaiOsServiceShutdownWindow");

        let h_module = GetModuleHandleW(None)?;

        let wnd_class = WNDCLASSW {
            lpfnWndProc: Some(shutdown_window_proc),
            hInstance: h_module.into(),
            lpszClassName: class.as_pcwstr(),
            ..Default::default()
        };

        RegisterClassW(&wnd_class);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class.as_pcwstr(),
            title.as_pcwstr(),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(wnd_class.hInstance),
            None,
        )?;

        done.send(())?;
        let mut msg = MSG::default();

        // GetMessageW will run until PostQuitMessage(0) is called
        while GetMessageW(&mut msg, Some(hwnd), 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}

/// Spawns a hidden top-level window on its own thread whose only purpose is receiving
/// `WM_QUERYENDSESSION`/`WM_ENDSESSION`, so the service can gracefully exit when the OS
/// tries to quiesce it (shutdown, logoff, package update) instead of being force-killed
/// while idling and reported as a hang.
pub fn start_shutdown_listener() -> Result<()> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::Builder::new()
        .name("Shutdown Window".to_string())
        .spawn(move || {
            if let Err(err) = unsafe { create_shutdown_window(&tx) } {
                log::error!("Shutdown window thread failed: {err:?}");
            }
        })?;
    rx.recv()?;
    Ok(())
}
