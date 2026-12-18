use seelen_core::system_state::AppBarEdge;
use std::collections::HashSet;
use std::sync::{
    LazyLock, Mutex,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, RECT},
    Graphics::Gdi::HMONITOR,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Shell::{
            ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
            ABM_SETPOS, ABM_SETSTATE, ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
        },
        WindowsAndMessaging::{
            ARW_HIDE, EnumWindows, FindWindowExW, GetSystemMetrics, GetWindowRect, IsIconic,
            IsWindow, IsWindowVisible, MINIMIZEDMETRICS, MINIMIZEDMETRICS_ARRANGE, SM_CXMINIMIZED,
            SM_CYMINIMIZED, SPI_GETMINIMIZEDMETRICS, SPI_SETMINIMIZEDMETRICS, SPIF_SENDCHANGE,
            SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, SystemParametersInfoW,
        },
    },
};
use windows_core::w;

use crate::{error::Result, utils::lock_free::TracedMutex};

/// The last position every bar of THIS process asked for.
///
/// The Shell is allowed to forget a bar while the app keeps running: after a
/// dock webview reload the AppBar engine no longer listed the dock's HWND
/// (`ABM_NEW` answered "new") and the bottom work-area reservation silently
/// disappeared, so every maximized window slid under the dock. The registry is
/// both the live-bar bookkeeping for shutdown and the source of truth for the
/// watchdog, which re-applies the exact request when the Shell drifted.
#[derive(Debug, Clone, Copy)]
struct RegisteredBar {
    addr: isize,
    edge: u32,
    rect: RECT,
}

static REGISTERED_BARS: LazyLock<TracedMutex<Vec<RegisteredBar>>> =
    LazyLock::new(|| TracedMutex::new(Vec::new()));

const RESERVATION_ATTEMPTS: usize = 6;
const RESERVATION_DELAY_MS: u64 = 40;

fn addr_of(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

fn hwnd_of(addr: isize) -> HWND {
    HWND(addr as *mut core::ffi::c_void)
}

fn appbar_data(addr: isize, edge: u32, rect: RECT) -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd_of(addr),
        uEdge: edge,
        rc: rect,
        ..Default::default()
    }
}

fn is_outer_edge_clamped(edge: u32, requested: RECT, queried: RECT) -> bool {
    match edge {
        e if e == ABE_BOTTOM => queried.bottom < requested.bottom,
        e if e == ABE_TOP => queried.top > requested.top,
        e if e == ABE_LEFT => queried.left > requested.left,
        e if e == ABE_RIGHT => queried.right < requested.right,
        _ => false,
    }
}

fn query_bar_clamped(addr: isize, edge: u32, requested: RECT) -> bool {
    let mut data = appbar_data(addr, edge, requested);
    unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) };
    is_outer_edge_clamped(edge, requested, data.rc)
}

fn set_bar_pos(addr: isize, edge: u32, requested: RECT, monitor: HMONITOR) -> Option<RECT> {
    let mut data = appbar_data(addr, edge, requested);
    unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) };

    let query_clamped = is_outer_edge_clamped(edge, requested, data.rc);
    if query_clamped {
        log::warn!(
            "AppBar ABM_QUERYPOS clamped outer edge: hwnd={addr} edge={edge} \
             requested={},{},{},{} queried={},{},{},{}",
            requested.left,
            requested.top,
            requested.right,
            requested.bottom,
            data.rc.left,
            data.rc.top,
            data.rc.right,
            data.rc.bottom
        );
    }

    let height = (requested.bottom - requested.top).max(1);
    let width = (requested.right - requested.left).max(1);
    match edge {
        e if e == ABE_BOTTOM => data.rc.top = data.rc.bottom - height,
        e if e == ABE_TOP => data.rc.bottom = data.rc.top + height,
        e if e == ABE_LEFT => data.rc.right = data.rc.left + width,
        e if e == ABE_RIGHT => data.rc.left = data.rc.right - width,
        _ => {}
    }

    // When Windows Explorer's hidden native taskbar (e.g. Shell_SecondaryTrayWnd)
    // clamps ABM_QUERYPOS, calling ABM_SETPOS physically pushes/blinks the Dock
    // HWND to the clamped band (e.g. y=1948). Return the clamped rect directly so
    // the caller switches cleanly to SPI_SETWORKAREA fallback without moving the bar.
    if query_clamped && !native_taskbar_visible_on_monitor(monitor) {
        return Some(data.rc);
    }

    if rect_is_degenerate(data.rc) {
        log::warn!(
            "AppBar ABM_QUERYPOS produced inverted/degenerate rect; skipping ABM_SETPOS: \
             hwnd={addr} edge={edge} requested={},{},{},{} adjusted={},{},{},{}",
            requested.left,
            requested.top,
            requested.right,
            requested.bottom,
            data.rc.left,
            data.rc.top,
            data.rc.right,
            data.rc.bottom
        );
        return Some(data.rc);
    }

    if unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) } == 0 {
        None
    } else {
        Some(data.rc)
    }
}

/// Strict edge-alignment check proving the monitor's work area matches this
/// bar's requested strip (`rcWork` is the Shell's live answer).
///
/// Checking exact alignment (within 2px for DPI rounding) rejects both
/// unreserved strips AND cases where a bar shrank (e.g. DPI 2.25 -> 2.0) or
/// was temporarily shifted away from the monitor edge by a hiding native taskbar.
fn strip_matches_exactly(work: RECT, edge: u32, rect: RECT) -> bool {
    match edge {
        e if e == ABE_TOP => {
            let horizontal_overlap = rect.left < work.right && rect.right > work.left;
            horizontal_overlap && (work.top - rect.bottom).abs() <= 2
        }
        e if e == ABE_BOTTOM => {
            let horizontal_overlap = rect.left < work.right && rect.right > work.left;
            horizontal_overlap && (work.bottom - rect.top).abs() <= 2
        }
        e if e == ABE_LEFT => {
            let vertical_overlap = rect.top < work.bottom && rect.bottom > work.top;
            vertical_overlap && (work.left - rect.right).abs() <= 2
        }
        e if e == ABE_RIGHT => {
            let vertical_overlap = rect.top < work.bottom && rect.bottom > work.top;
            vertical_overlap && (work.right - rect.left).abs() <= 2
        }
        _ => false,
    }
}

fn rects_intersect(a: RECT, b: RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn query_work_area(monitor: HMONITOR) -> Option<RECT> {
    crate::windows_api::WindowsApi::monitor_work_area(monitor).ok()
}

/// The Shell applies ABM_SETPOS asynchronously; poll briefly instead of
/// sleeping once and reading a pre-bar answer.
fn compute_composite_work_area(mon_rect: RECT, bars: &[RegisteredBar]) -> seelen_core::Rect {
    let mut work = seelen_core::Rect {
        left: mon_rect.left,
        top: mon_rect.top,
        right: mon_rect.right,
        bottom: mon_rect.bottom,
    };
    for b in bars {
        match b.edge {
            e if e == ABE_TOP => work.top = work.top.max(b.rect.bottom),
            e if e == ABE_BOTTOM => work.bottom = work.bottom.min(b.rect.top),
            e if e == ABE_LEFT => work.left = work.left.max(b.rect.right),
            e if e == ABE_RIGHT => work.right = work.right.min(b.rect.left),
            _ => {}
        }
    }
    work
}

fn native_taskbar_visible_on_monitor(monitor: HMONITOR) -> bool {
    for cls in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut prev = HWND::default();
        while let Ok(hwnd) = unsafe { FindWindowExW(None, Some(prev), cls, None) } {
            if hwnd.0.is_null() {
                break;
            }
            if unsafe { IsWindowVisible(hwnd) }.as_bool()
                && crate::windows_api::WindowsApi::monitor_from_window(hwnd).0 == monitor.0
            {
                return true;
            }
            prev = hwnd;
        }
    }
    false
}

/// Monitors where Windows Explorer's hidden native taskbar (`Shell_SecondaryTrayWnd`)
/// keeps clamping `ABM_QUERYPOS`, so `SPI_SETWORKAREA` owns the composite work area
/// directly without fighting Explorer's AppBar clamping loop.
static FALLBACK_MONITORS: LazyLock<Mutex<HashSet<isize>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn is_fallback_monitor(monitor: HMONITOR) -> bool {
    FALLBACK_MONITORS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(monitor.0 as isize))
}

fn mark_fallback_monitor(monitor: HMONITOR, enabled: bool) {
    let mut set = FALLBACK_MONITORS.lock().unwrap_or_else(|e| e.into_inner());
    if enabled {
        set.insert(monitor.0 as isize);
    } else {
        set.remove(&(monitor.0 as isize));
    }
}

fn work_area_matches(work: RECT, expected: &seelen_core::Rect) -> bool {
    (work.left - expected.left).abs() <= 2
        && (work.top - expected.top).abs() <= 2
        && (work.right - expected.right).abs() <= 2
        && (work.bottom - expected.bottom).abs() <= 2
}

fn live_bars_on_monitor(monitor: HMONITOR, mon_rect: RECT) -> Vec<RegisteredBar> {
    snapshot_bars()
        .into_iter()
        .filter(|b| {
            let hwnd = hwnd_of(b.addr);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                return false;
            }
            let bar_mon = crate::windows_api::WindowsApi::monitor_from_window(hwnd);
            bar_mon.0 == monitor.0 || rects_intersect(b.rect, mon_rect)
        })
        .collect()
}

/// Fallback when Windows Explorer's hidden `Shell_SecondaryTrayWnd` still
/// clamps `ABM_QUERYPOS` (e.g. Explorer keeps secondary taskbar rect at
/// `bottom - 108` even when `SW_HIDE` + `ABS_AUTOHIDE`), shifting `ABM_SETPOS`
/// upward and leaving a 108px dead zone above the Dock.
///
/// Removes ALL NAI-OS AppBars on `monitor` from Explorer's AppBar table (so
/// Explorer doesn't immediately recalculate and overwrite `SPI_SETWORKAREA` on
/// sibling bars like Fancy Toolbar) while keeping them in `REGISTERED_BARS`,
/// and sets the composite work area directly via `SPI_SETWORKAREA`.
fn enforce_monitor_work_area_fallback(monitor: HMONITOR) -> bool {
    let _workarea_guard = InternalWorkAreaGuard::enter();
    if native_taskbar_visible_on_monitor(monitor) {
        mark_fallback_monitor(monitor, false);
        return false;
    }
    let Ok(mon_rect) = crate::windows_api::WindowsApi::monitor_rect(monitor) else {
        return false;
    };

    let bars_on_monitor = live_bars_on_monitor(monitor, mon_rect);
    for b in &bars_on_monitor {
        let mut remove = appbar_data(b.addr, b.edge, b.rect);
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut remove) };
    }

    let expected_work = compute_composite_work_area(mon_rect, &bars_on_monitor);
    if expected_work.right <= expected_work.left || expected_work.bottom <= expected_work.top {
        return false;
    }

    mark_fallback_monitor(monitor, !bars_on_monitor.is_empty());

    if let Some(current) = query_work_area(monitor)
        && work_area_matches(current, &expected_work)
    {
        return true;
    }

    if let Err(error) = crate::windows_api::WindowsApi::set_work_area(expected_work.clone()) {
        log::warn!(
            "AppBar SPI_SETWORKAREA fallback failed for monitor {:?}: {error}",
            monitor.0
        );
        return false;
    }

    let mut settled = false;
    for _ in 0..RESERVATION_ATTEMPTS {
        if let Some(work) = query_work_area(monitor)
            && work_area_matches(work, &expected_work)
        {
            log::info!(
                "AppBar SPI_SETWORKAREA fallback enforced composite work area on monitor {:?}: work={},{},{},{}",
                monitor.0,
                expected_work.left,
                expected_work.top,
                expected_work.right,
                expected_work.bottom
            );
            settled = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(RESERVATION_DELAY_MS));
    }
    enforce_arw_hide_minimized_windows();
    settled
}

/// When a monitor fell back to `SPI_SETWORKAREA` because `Shell_SecondaryTrayWnd`
/// had not yet finished switching to `ABS_AUTOHIDE`, Explorer will wipe bare
/// `SPI_SETWORKAREA` reservations ~1s later unless real Shell AppBars exist.
/// Once `ABM_QUERYPOS` stops clamping, promote every live bar on `monitor`
/// back to native `ABM_NEW` + `ABM_SETPOS`.
fn try_promote_fallback_monitor(monitor: HMONITOR, mon_rect: RECT) -> bool {
    if native_taskbar_visible_on_monitor(monitor) {
        mark_fallback_monitor(monitor, false);
        return false;
    }
    let bars_on_mon = live_bars_on_monitor(monitor, mon_rect);
    if bars_on_mon.is_empty()
        || bars_on_mon
            .iter()
            .any(|b| query_bar_clamped(b.addr, b.edge, b.rect))
    {
        return false;
    }

    let _workarea_guard = InternalWorkAreaGuard::enter();
    mark_fallback_monitor(monitor, false);

    let reset = seelen_core::Rect {
        left: mon_rect.left,
        top: mon_rect.top,
        right: mon_rect.right,
        bottom: mon_rect.bottom,
    };
    let _ = crate::windows_api::WindowsApi::set_work_area(reset);

    for b in &bars_on_mon {
        let mut recreate = appbar_data(b.addr, b.edge, b.rect);
        unsafe { SHAppBarMessage(ABM_NEW, &mut recreate) };
        set_bar_pos(b.addr, b.edge, b.rect, monitor);
    }

    let all_reserved = (0..RESERVATION_ATTEMPTS).any(|attempt| {
        if let Some(work) = query_work_area(monitor)
            && bars_on_mon
                .iter()
                .all(|b| strip_matches_exactly(work, b.edge, b.rect))
        {
            return true;
        }
        if attempt + 1 < RESERVATION_ATTEMPTS {
            std::thread::sleep(Duration::from_millis(RESERVATION_DELAY_MS));
        }
        false
    });

    if all_reserved {
        log::info!(
            "AppBar promoted monitor {:?} from SPI_SETWORKAREA fallback to native Shell AppBars ({} bar(s))",
            monitor.0,
            bars_on_mon.len()
        );
        return true;
    }

    mark_fallback_monitor(monitor, true);
    false
}

fn reservation_settled(monitor: HMONITOR, edge: u32, rect: RECT) -> bool {
    for _ in 0..RESERVATION_ATTEMPTS {
        if let Some(work) = query_work_area(monitor)
            && strip_matches_exactly(work, edge, rect)
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(RESERVATION_DELAY_MS));
    }
    false
}

/// The Shell may answer SETPOS with a rect it clamped to a stale work area.
/// A valid-but-wrong rect is just as fatal as a zero-sized one.
fn rect_was_clamped(returned: RECT, requested: RECT, edge: u32) -> bool {
    match edge {
        e if e == ABE_TOP as u32 || e == ABE_BOTTOM as u32 => {
            (returned.top - requested.top).abs() > 1
                || (returned.bottom - requested.bottom).abs() > 1
        }
        e if e == ABE_LEFT as u32 || e == ABE_RIGHT as u32 => {
            (returned.left - requested.left).abs() > 1
                || (returned.right - requested.right).abs() > 1
        }
        _ => false,
    }
}

fn rect_is_degenerate(rect: RECT) -> bool {
    rect.right <= rect.left || rect.bottom <= rect.top
}

/// One-pixel inward move, then the real rect. The Shell recomputes the work
/// area when a bar's rect changes; re-sending an unchanged rect after the dock
/// reload was a no-op and kept the reservation missing.
fn nudge_bar(addr: isize, edge: u32, rect: RECT) {
    let mut nudged = rect;
    match edge {
        e if e == ABE_TOP as u32 => {
            nudged.top += 1;
            nudged.bottom += 1;
        }
        e if e == ABE_BOTTOM as u32 => {
            nudged.top -= 1;
            nudged.bottom -= 1;
        }
        e if e == ABE_LEFT as u32 => {
            nudged.left += 1;
            nudged.right += 1;
        }
        e if e == ABE_RIGHT as u32 => {
            nudged.left -= 1;
            nudged.right -= 1;
        }
        _ => return,
    }
    set_bar_pos(addr, edge, nudged, monitor_of_bar(addr));
    std::thread::sleep(Duration::from_millis(30));
    set_bar_pos(addr, edge, rect, monitor_of_bar(addr));
}

fn monitor_of_bar(addr: isize) -> HMONITOR {
    crate::windows_api::WindowsApi::monitor_from_window(hwnd_of(addr))
}

fn snapshot_bars() -> Vec<RegisteredBar> {
    REGISTERED_BARS.lock().clone()
}

fn upsert_bar(entry: RegisteredBar) {
    let mut guard = REGISTERED_BARS.lock();
    if let Some(existing) = guard.iter_mut().find(|bar| bar.addr == entry.addr) {
        *existing = entry;
    } else {
        guard.push(entry);
    }
}

fn forget_bar(addr: isize) {
    REGISTERED_BARS.lock().retain(|bar| bar.addr != addr);
}

static INTERNAL_WORKAREA_DEPTH: AtomicUsize = AtomicUsize::new(0);
static INTERNAL_WORKAREA_DEADLINE_MS: AtomicU64 = AtomicU64::new(0);
static MONOTONIC_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
static HEAL_GENERATION: AtomicU64 = AtomicU64::new(0);
/// Serializes AppBar mutations (`apply_bar`, `heal_bars`, `unregister_*`) so
/// overlapping `schedule_heal` or multi-monitor widget registrations cannot
/// race `SHAppBarMessage` / `SPI_SETWORKAREA`.
static APPBAR_OP_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn monotonic_ms() -> u64 {
    MONOTONIC_EPOCH.elapsed().as_millis() as u64
}

fn extend_internal_workarea_grace(grace_ms: u64) {
    let target = monotonic_ms().saturating_add(grace_ms);
    let _ = INTERNAL_WORKAREA_DEADLINE_MS.fetch_max(target, Ordering::AcqRel);
}

struct InternalWorkAreaGuard;
impl InternalWorkAreaGuard {
    fn enter() -> Self {
        INTERNAL_WORKAREA_DEPTH.fetch_add(1, Ordering::AcqRel);
        Self
    }
}
impl Drop for InternalWorkAreaGuard {
    fn drop(&mut self) {
        // Keep the guard active just long enough for the synchronous/immediate
        // WM_SETTINGCHANGE broadcast from SPI_SETWORKAREA/ABM_SETPOS to drain,
        // without swallowing Explorer's ~1000ms asynchronous work-area reset.
        extend_internal_workarea_grace(250);
        INTERNAL_WORKAREA_DEPTH.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn is_internal_workarea_update() -> bool {
    INTERNAL_WORKAREA_DEPTH.load(Ordering::Acquire) > 0
        || monotonic_ms() < INTERNAL_WORKAREA_DEADLINE_MS.load(Ordering::Acquire)
}

/// Reset a monitor's work area to its full `rcMonitor` bounds (clearing a stale
/// reservation left by a force-killed process or racing native taskbar), then
/// re-register every live bar on that monitor. `SPI_SETWORKAREA` updates the
/// work area of whichever monitor contains the passed `RECT`.
fn reset_monitor_work_area(monitor: HMONITOR) {
    let _guard = InternalWorkAreaGuard::enter();
    let Ok(mon_rect) = crate::windows_api::WindowsApi::monitor_rect(monitor) else {
        return;
    };

    let bars_on_monitor: Vec<RegisteredBar> = snapshot_bars()
        .into_iter()
        .filter(|entry| {
            let hwnd = hwnd_of(entry.addr);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                return false;
            }
            let bar_mon = crate::windows_api::WindowsApi::monitor_from_window(hwnd);
            bar_mon.0 == monitor.0 || rects_intersect(entry.rect, mon_rect)
        })
        .collect();

    // Temporarily remove our live bars on this monitor so Explorer doesn't
    // clamp against stale entries of our own bars.
    for entry in &bars_on_monitor {
        let mut remove = appbar_data(entry.addr, entry.edge, entry.rect);
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut remove) };
    }

    let reset = seelen_core::Rect {
        left: mon_rect.left,
        top: mon_rect.top,
        right: mon_rect.right,
        bottom: mon_rect.bottom,
    };
    if let Err(error) = crate::windows_api::WindowsApi::set_work_area(reset) {
        log::warn!(
            "AppBar work-area reset failed for monitor {:?}: {error}",
            monitor.0
        );
    }

    for entry in &bars_on_monitor {
        let mut recreate = appbar_data(entry.addr, entry.edge, entry.rect);
        unsafe { SHAppBarMessage(ABM_NEW, &mut recreate) };
        set_bar_pos(entry.addr, entry.edge, entry.rect, monitor);
    }

    let any_reserved = query_work_area(monitor).is_some_and(|work| {
        bars_on_monitor
            .iter()
            .any(|b| strip_matches_exactly(work, b.edge, b.rect))
    });
    if any_reserved {
        crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
    }
    enforce_arw_hide_minimized_windows();
}

/// Register/re-position one bar and PROVE the reservation exists.
fn apply_bar(entry: RegisteredBar) -> Result<()> {
    let _op_guard = APPBAR_OP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    apply_bar_locked(entry, true)
}

fn apply_bar_locked(entry: RegisteredBar, spawn_followup_remax: bool) -> Result<()> {
    let _workarea_guard = InternalWorkAreaGuard::enter();
    let RegisteredBar { addr, edge, rect } = entry;
    let monitor = crate::windows_api::WindowsApi::monitor_from_window(hwnd_of(addr));
    upsert_bar(entry);

    // If this monitor was temporarily placed in SPI_SETWORKAREA fallback while
    // Shell_SecondaryTrayWnd settled ABS_AUTOHIDE, promote back to native Shell
    // AppBars as soon as ABM_QUERYPOS stops clamping.
    if is_fallback_monitor(monitor) {
        if let Ok(mon_rect) = crate::windows_api::WindowsApi::monitor_rect(monitor)
            && try_promote_fallback_monitor(monitor, mon_rect)
        {
            crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
            return Ok(());
        }
        if !native_taskbar_visible_on_monitor(monitor) {
            if enforce_monitor_work_area_fallback(monitor) {
                crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
            }
            if spawn_followup_remax {
                schedule_heal();
            }
            return Ok(());
        }
        mark_fallback_monitor(monitor, false);
    }

    let mut data = appbar_data(addr, edge, rect);
    let created = unsafe { SHAppBarMessage(ABM_NEW, &mut data) };
    if created == 0 {
        // False only means the Shell still lists this hwnd; SETPOS is still
        // required to re-assert a rect after a reload/flush.
        log::debug!("AppBar hwnd={addr} already listed by the Shell; re-applying position");
    }

    log::info!(
        "AppBar SETPOS request: hwnd={addr} edge={edge} rect={},{},{},{}",
        rect.left,
        rect.top,
        rect.right,
        rect.bottom
    );
    let Some(positioned_rc) = set_bar_pos(addr, edge, rect, monitor) else {
        if !native_taskbar_visible_on_monitor(monitor) {
            log::warn!(
                "AppBar SETPOS failed for hwnd={addr} edge={edge} (native shell/taskbar absent);                  falling back to SPI_SETWORKAREA reservation"
            );
            if enforce_monitor_work_area_fallback(monitor) {
                crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
            }
            enforce_arw_hide_minimized_windows();
            if spawn_followup_remax {
                schedule_heal();
            }
            return Ok(());
        }
        return Err(format!(
            "Failed to set App Bar position (hwnd={addr}, edge={edge}, rect={},{},{},{})",
            rect.left, rect.top, rect.right, rect.bottom
        )
        .into());
    };

    let clamped = rect_was_clamped(positioned_rc, rect, edge) || rect_is_degenerate(positioned_rc);
    if clamped {
        let already_reserved = query_work_area(monitor)
            .map(|work| strip_matches_exactly(work, edge, rect))
            .unwrap_or(false);
        if already_reserved {
            log::debug!(
                "AppBar hwnd={addr} edge={edge} is already reserved; accepting the duplicate \
                 registration without resetting the work area"
            );
        } else if !native_taskbar_visible_on_monitor(monitor) {
            // Hidden native taskbar (Shell_SecondaryTrayWnd) clamped ABM_QUERYPOS:
            // switch this monitor cleanly to composite SPI_SETWORKAREA without
            // resetting Fancy Toolbar's strip or nudging/blinking the Dock HWND.
            log::warn!(
                "AppBar hwnd={addr} edge={edge} was clamped against hidden native taskbar: \
                 requested={},{},{},{} returned={},{},{},{}; switching monitor to SPI_SETWORKAREA fallback",
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                positioned_rc.left,
                positioned_rc.top,
                positioned_rc.right,
                positioned_rc.bottom
            );
            if enforce_monitor_work_area_fallback(monitor) {
                crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
            }
            if spawn_followup_remax {
                schedule_heal();
            }
            return Ok(());
        } else {
            log::warn!(
                "AppBar hwnd={addr} edge={edge} was clamped: requested={},{},{},{} returned={},{},{},{}; \
                 resetting monitor work area and re-applying live bars on this monitor",
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                positioned_rc.left,
                positioned_rc.top,
                positioned_rc.right,
                positioned_rc.bottom
            );
            reset_monitor_work_area(monitor);
        }
    }

    let mut settled = reservation_settled(monitor, edge, rect);
    if !settled {
        log::warn!("AppBar hwnd={addr} edge={edge} did not reserve the work area; nudging the bar");
        nudge_bar(addr, edge, rect);
        settled = reservation_settled(monitor, edge, rect);
        if !settled {
            let mut remove = appbar_data(addr, edge, rect);
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut remove) };
            let mut recreate = appbar_data(addr, edge, rect);
            unsafe { SHAppBarMessage(ABM_NEW, &mut recreate) };
            set_bar_pos(addr, edge, rect, monitor);
            settled = reservation_settled(monitor, edge, rect);
        }
        if !settled {
            if !native_taskbar_visible_on_monitor(monitor) {
                settled = enforce_monitor_work_area_fallback(monitor);
            }
            if !settled {
                reset_monitor_work_area(monitor);
                settled = reservation_settled(monitor, edge, rect);
            }
            if !settled {
                settled = enforce_monitor_work_area_fallback(monitor);
            }
        }
    }

    if !settled {
        if spawn_followup_remax {
            log::warn!(
                "AppBar hwnd={addr} edge={edge} did not settle immediately \
                 (requested={},{},{},{}); scheduling AppBar heal",
                rect.left,
                rect.top,
                rect.right,
                rect.bottom
            );
            schedule_heal();
        } else {
            log::error!(
                "AppBar hwnd={addr} edge={edge} still does not reserve the work area \
                 (requested={},{},{},{}); skipping re-maximize against unreserved rcWork",
                rect.left,
                rect.top,
                rect.right,
                rect.bottom
            );
        }
        return Ok(());
    }

    log::info!(
        "AppBar positioned and reserved: hwnd={addr} edge={edge} rect={},{},{},{}",
        rect.left,
        rect.top,
        rect.right,
        rect.bottom
    );

    crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
    if spawn_followup_remax {
        // The Shell settles the work area slightly after SETPOS returns. Sweep the
        // already-maximized windows again so none stays at the pre-bar rect.
        let mon_addr = monitor.0 as isize;
        std::thread::spawn(move || {
            for delay_ms in [250u64, 1000] {
                std::thread::sleep(Duration::from_millis(delay_ms));
                let hmon = HMONITOR(mon_addr as *mut core::ffi::c_void);
                crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(hmon);
            }
        });
    }
    Ok(())
}

/// Re-register every live bar whose strip the Shell no longer excludes.
///
/// This heals the exact failure seen on 2026-11-27: the dock's HWND was alive,
/// the toolbar reservation existed, but the dock's bar had been dropped by the
/// Shell and the primary work area ended at the monitor bottom. ABM_NEW is the
/// only API that tells us the bar is missing; a nonzero answer re-adds it.
pub fn heal_bars() {
    let _op_guard = APPBAR_OP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut touched_monitors = HashSet::new();
    for mut entry in snapshot_bars() {
        let hwnd = hwnd_of(entry.addr);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            let mut remove = appbar_data(entry.addr, entry.edge, entry.rect);
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut remove) };
            forget_bar(entry.addr);
            continue;
        }
        let monitor = crate::windows_api::WindowsApi::monitor_from_window(hwnd);
        let Ok(mon_rect) = crate::windows_api::WindowsApi::monitor_rect(monitor) else {
            continue;
        };
        let rect_on_monitor = rects_intersect(entry.rect, mon_rect);
        if !rect_on_monitor {
            // After a primary-monitor switch, entry.rect may still hold pre-switch
            // coordinates until @seelen/weg finishes its display-change debounce.
            // If the window's outer rect already moved onto this monitor AND matches
            // the bar's strip thickness (strip-sized bars such as fancy-toolbar or
            // touch dock), adopt it immediately; otherwise keep the entry alive in
            // REGISTERED_BARS and wait for SystemMonitorsChanged to update it.
            let thickness = match entry.edge {
                e if e == ABE_TOP || e == ABE_BOTTOM => entry.rect.bottom - entry.rect.top,
                e if e == ABE_LEFT || e == ABE_RIGHT => entry.rect.right - entry.rect.left,
                _ => 0,
            };
            let adopted = crate::windows_api::WindowsApi::get_outer_window_rect(hwnd)
                .ok()
                .filter(|outer| {
                    rects_intersect(*outer, mon_rect)
                        && match entry.edge {
                            e if e == ABE_TOP || e == ABE_BOTTOM => {
                                ((outer.bottom - outer.top) - thickness).abs() <= 2
                            }
                            e if e == ABE_LEFT || e == ABE_RIGHT => {
                                ((outer.right - outer.left) - thickness).abs() <= 2
                            }
                            _ => false,
                        }
                });
            if let Some(new_rect) = adopted {
                entry.rect = new_rect;
                upsert_bar(entry);
            } else {
                log::debug!(
                    "AppBar recovery: hwnd={} rect={},{},{},{} does not intersect monitor \
                     {},{},{},{}; keeping entry until SystemMonitorsChanged updates it",
                    entry.addr,
                    entry.rect.left,
                    entry.rect.top,
                    entry.rect.right,
                    entry.rect.bottom,
                    mon_rect.left,
                    mon_rect.top,
                    mon_rect.right,
                    mon_rect.bottom
                );
                continue;
            }
        }
        let Some(work) = query_work_area(monitor) else {
            continue;
        };
        if is_fallback_monitor(monitor) && !native_taskbar_visible_on_monitor(monitor) {
            if try_promote_fallback_monitor(monitor, mon_rect) {
                touched_monitors.insert(monitor.0 as isize);
                continue;
            }
            let bars_on_mon = live_bars_on_monitor(monitor, mon_rect);
            let expected = compute_composite_work_area(mon_rect, &bars_on_mon);
            if work_area_matches(work, &expected) {
                continue;
            }
            if enforce_monitor_work_area_fallback(monitor) {
                touched_monitors.insert(monitor.0 as isize);
            }
            continue;
        }
        if strip_matches_exactly(work, entry.edge, entry.rect) {
            continue;
        }
        log::warn!(
            "AppBar recovery: hwnd={} edge={} strip is not reserved (work={},{},{},{}); re-registering",
            entry.addr,
            entry.edge,
            work.left,
            work.top,
            work.right,
            work.bottom
        );
        if let Err(error) = apply_bar_locked(entry, false) {
            log::warn!(
                "AppBar recovery could not heal hwnd={}: {error}",
                entry.addr
            );
        } else if query_work_area(monitor)
            .is_some_and(|w| strip_matches_exactly(w, entry.edge, entry.rect))
        {
            touched_monitors.insert(monitor.0 as isize);
        }
    }
    for mon_addr in touched_monitors {
        let monitor = HMONITOR(mon_addr as *mut core::ffi::c_void);
        crate::windows_api::WindowsApi::re_maximize_windows_on_monitor(monitor);
    }
    if crate::state::application::FULL_STATE.load().is_weg_enabled()
        && !crate::app::is_dock_hide_suppressed()
    {
        enforce_arw_hide_minimized_windows();
    }
}

/// Coalesced event-driven AppBar recovery (triggered on power resume, display
/// change, session unlock, native taskbar handover, and external SPI_SETWORKAREA
/// resets). Zero polling: runs a short bounded settle sequence so Explorer/DWM
/// finish re-building the desktop work area, and coalesces bursts.
pub fn schedule_heal() {
    let generation = HEAL_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    crate::get_tokio_handle().spawn(async move {
        for delay_ms in [150u64, 500, 1800, 4200] {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if HEAL_GENERATION.load(Ordering::Acquire) != generation {
                return;
            }
            let _ = tokio::task::spawn_blocking(heal_bars).await;
        }
    });
}

/// Keeps the Shell's AppBar list and the work area honest for the session.
/// Polling thread is disabled to prevent eating system resources and avoid
/// display/work-area thrashing on monitor sleep/wake.
pub fn spawn_watchdog() {
    // Disabled: polling removed to conserve system resources.
}

/// https://learn.microsoft.com/en-us/windows/win32/shell/abm-setstate#parameters
#[derive(Debug, Clone, Copy)]
pub enum AppBarDataState {
    BothOff = 0,
    AutoHide = ABS_AUTOHIDE as isize,
    AlwaysOnTop = ABS_ALWAYSONTOP as isize,
    BothOn = 3,
}

impl From<AppBarDataState> for LPARAM {
    fn from(val: AppBarDataState) -> Self {
        LPARAM(val as isize)
    }
}

impl From<u32> for AppBarDataState {
    fn from(state: u32) -> Self {
        match state {
            0 => AppBarDataState::BothOff,
            ABS_AUTOHIDE => AppBarDataState::AutoHide,
            ABS_ALWAYSONTOP => AppBarDataState::AlwaysOnTop,
            3 => AppBarDataState::BothOn,
            _ => unreachable!(),
        }
    }
}

pub struct AppBarData(pub APPBARDATA);

#[allow(dead_code)]
impl AppBarData {
    pub fn from_handle(hwnd: HWND) -> Self {
        Self(APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            ..Default::default()
        })
    }

    pub fn set_state(&self, state: AppBarDataState) {
        let mut data = self.0;
        data.lParam = state.into();
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
    }

    pub fn set_edge(&mut self, edge: AppBarEdge) {
        self.0.uEdge = match edge {
            AppBarEdge::Left => ABE_LEFT,
            AppBarEdge::Top => ABE_TOP,
            AppBarEdge::Right => ABE_RIGHT,
            AppBarEdge::Bottom => ABE_BOTTOM,
        };
    }

    pub fn set_rect(&mut self, rect: RECT) {
        self.0.rc = rect;
    }

    pub fn register_as_new_bar(&mut self) -> Result<()> {
        let entry = RegisteredBar {
            addr: addr_of(self.0.hWnd),
            edge: self.0.uEdge,
            rect: self.0.rc,
        };
        apply_bar(entry)
    }

    pub fn unregister_bar(&mut self) -> Result<()> {
        let _op_guard = APPBAR_OP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _workarea_guard = InternalWorkAreaGuard::enter();
        let addr = addr_of(self.0.hWnd);
        let monitor = crate::windows_api::WindowsApi::monitor_from_window(self.0.hWnd);
        let mut data = self.0;
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
        forget_bar(addr);
        if is_fallback_monitor(monitor) {
            if let Ok(mon_rect) = crate::windows_api::WindowsApi::monitor_rect(monitor) {
                let remaining = live_bars_on_monitor(monitor, mon_rect);
                let expected = compute_composite_work_area(mon_rect, &remaining);
                let _ = crate::windows_api::WindowsApi::set_work_area(expected);
                if remaining.is_empty() {
                    mark_fallback_monitor(monitor, false);
                }
            }
        }
        Ok(())
    }

    /// Remove every Shell AppBar this process registered (graceful app exit).
    /// Without this, a hard webview teardown can leave the shell holding an
    /// entry for a dead window; the next process reusing that HWND value then
    /// gets `ABM_NEW == FALSE`, and before the SETPOS fix that stranded the
    /// work-area reservation on every restart.
    pub fn unregister_all() {
        let _op_guard = APPBAR_OP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _workarea_guard = InternalWorkAreaGuard::enter();
        let mut guard = REGISTERED_BARS.lock();
        for entry in guard.drain(..) {
            let mut data = appbar_data(entry.addr, entry.edge, entry.rect);
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
        }
        FALLBACK_MONITORS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

fn should_park_minimized_rect_with_bounds(rect: RECT, max_cx: i32, max_cy: i32) -> bool {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let already_parked = rect.left <= -10_000 && rect.top <= -10_000;
    !already_parked
        && width > 0
        && height > 0
        && width <= max_cx
        && height <= max_cy
}

fn minimized_strip_max_bounds(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let win_dpi = GetDpiForWindow(hwnd);
        let effective_dpi = if win_dpi == 0 { 96 } else { win_dpi };
        let dpi_cx = GetSystemMetricsForDpi(SM_CXMINIMIZED, effective_dpi);
        let dpi_cy = GetSystemMetricsForDpi(SM_CYMINIMIZED, effective_dpi);
        let sys_cx = GetSystemMetrics(SM_CXMINIMIZED);
        let sys_cy = GetSystemMetrics(SM_CYMINIMIZED);
        let max_cx = dpi_cx.max(sys_cx).max(260) + 128;
        let max_cy = dpi_cy.max(sys_cy).max(60) + 64;
        (max_cx, max_cy)
    }
}

/// Fast read-only predicate checking whether `hwnd` is a visible iconic
/// (minimized) Win32 window displaying an on-screen minimized titlebar strip
/// (scaled cleanly across 100%-300%+ DPI displays via `GetSystemMetricsForDpi`).
pub fn needs_minimized_window_parking(hwnd: HWND) -> bool {
    unsafe {
        if IsWindow(Some(hwnd)).as_bool()
            && IsWindowVisible(hwnd).as_bool()
            && IsIconic(hwnd).as_bool()
        {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let (max_cx, max_cy) = minimized_strip_max_bounds(hwnd);
                return should_park_minimized_rect_with_bounds(rect, max_cx, max_cy);
            }
        }
    }
    false
}

/// Parks a visible iconic (minimized) Win32 window whose desktop titlebar strip
/// landed on-screen cleanly off-screen at `(-32000, -32000)` so it never floats
/// above the Dock, falling back through `nai-os-service` if UIPI blocks SetWindowPos.
pub fn park_minimized_window_if_needed(hwnd: HWND) {
    if !crate::state::application::FULL_STATE.load().is_weg_enabled()
        || crate::app::is_dock_hide_suppressed()
    {
        return;
    }
    if needs_minimized_window_parking(hwnd) {
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let res = unsafe { SetWindowPos(hwnd, None, -32_000, -32_000, 0, 0, flags) };
        if let Err(err) = res
            && err.code() == ERROR_ACCESS_DENIED.to_hresult()
        {
            let _ = crate::cli::ServicePipe::request(slu_ipc::messages::SvcAction::SetWindowPosition {
                hwnd: hwnd.0 as isize,
                rect: seelen_core::rect::Rect {
                    left: -32_000,
                    top: -32_000,
                    right: -32_000,
                    bottom: -32_000,
                },
                flags: flags.0,
            });
        }
    }
}

fn apply_arw_hide_minimized_metrics() {
    let size = std::mem::size_of::<MINIMIZEDMETRICS>() as u32;
    let mut mm = MINIMIZEDMETRICS {
        cbSize: size,
        ..Default::default()
    };
    if unsafe {
        SystemParametersInfoW(
            SPI_GETMINIMIZEDMETRICS,
            size,
            Some(&mut mm as *mut MINIMIZEDMETRICS as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
    {
        if mm.iArrange.0 != ARW_HIDE {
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
                log::warn!("AppBar could not apply ARW_HIDE to MINIMIZEDMETRICS: {err:?}");
            }
        }
    } else {
        log::warn!("AppBar could not read SPI_GETMINIMIZEDMETRICS");
    }
}

fn sweep_and_park_minimized_windows() {
    unsafe extern "system" fn park_minimized_proc(
        hwnd: HWND,
        _lparam: LPARAM,
    ) -> windows_core::BOOL {
        park_minimized_window_if_needed(hwnd);
        true.into()
    }

    let _ = unsafe { EnumWindows(Some(park_minimized_proc), LPARAM(0)) };
}

/// Enforce `MINIMIZEDMETRICS.iArrange = ARW_HIDE` (without clobbering
/// `iWidth`, `iHorzGap`, or `iVertGap`) and sweep/park any visible iconic window
/// showing an on-screen `157x25`-style minimized titlebar cleanly off-screen at
/// `(-32000, -32000)` without blocking the calling/WinEvent hook thread.
pub fn enforce_arw_hide_minimized_windows() {
    crate::get_tokio_handle().spawn(async {
        let _ = tokio::task::spawn_blocking(|| {
            apply_arw_hide_minimized_metrics();
            sweep_and_park_minimized_windows();
        })
        .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_work_area_subtracts_toolbar_and_dock_on_secondary_monitor() {
        let mon = RECT {
            left: 3840,
            top: 0,
            right: 7680,
            bottom: 2160,
        };
        let bars = [
            RegisteredBar {
                addr: 1,
                edge: ABE_TOP,
                rect: RECT {
                    left: 3840,
                    top: 0,
                    right: 7680,
                    bottom: 90,
                },
            },
            RegisteredBar {
                addr: 2,
                edge: ABE_BOTTOM,
                rect: RECT {
                    left: 3840,
                    top: 2056,
                    right: 7680,
                    bottom: 2160,
                },
            },
        ];
        let work = compute_composite_work_area(mon, &bars);
        assert_eq!(work.left, 3840);
        assert_eq!(work.top, 90);
        assert_eq!(work.right, 7680);
        assert_eq!(work.bottom, 2056);

        let work_rect = RECT {
            left: work.left,
            top: work.top,
            right: work.right,
            bottom: work.bottom,
        };
        assert!(strip_matches_exactly(work_rect, ABE_TOP, bars[0].rect));
        assert!(strip_matches_exactly(work_rect, ABE_BOTTOM, bars[1].rect));
        // Reject a 108px dead-zone shift (1948 vs 2056).
        let shifted_work = RECT {
            left: 3840,
            top: 90,
            right: 7680,
            bottom: 1948,
        };
        assert!(!strip_matches_exactly(shifted_work, ABE_BOTTOM, bars[1].rect));
    }

    #[test]
    fn fallback_work_area_matches_composite_within_rounding_tolerance() {
        let expected = seelen_core::Rect {
            left: 3840,
            top: 90,
            right: 7680,
            bottom: 2056,
        };
        let exact = RECT {
            left: 3840,
            top: 90,
            right: 7680,
            bottom: 2056,
        };
        let rounded = RECT {
            left: 3840,
            top: 91,
            right: 7680,
            bottom: 2055,
        };
        let unreserved = RECT {
            left: 3840,
            top: 90,
            right: 7680,
            bottom: 2160,
        };
        let clamped_deadzone = RECT {
            left: 3840,
            top: 90,
            right: 7680,
            bottom: 1948,
        };
        assert!(work_area_matches(exact, &expected));
        assert!(work_area_matches(rounded, &expected));
        assert!(!work_area_matches(unreserved, &expected));
        assert!(!work_area_matches(clamped_deadzone, &expected));
    }

    #[test]
    fn parks_minimized_strips_across_all_dpi_scales_without_touching_parked_or_full_windows() {
        assert!(should_park_minimized_rect_with_bounds(
            RECT { left: 0, top: 1009, right: 160, bottom: 1036 },
            260 + 128,
            60 + 64,
        ));
        assert!(should_park_minimized_rect_with_bounds(
            RECT { left: 628, top: 1968, right: 942, bottom: 2018 },
            314 + 128,
            50 + 64,
        ));
        assert!(!should_park_minimized_rect_with_bounds(
            RECT { left: -32_000, top: -32_000, right: -31_686, bottom: -31_950 },
            314 + 128,
            50 + 64,
        ));
        assert!(!should_park_minimized_rect_with_bounds(
            RECT { left: 0, top: 80, right: 1920, bottom: 2068 },
            314 + 128,
            50 + 64,
        ));
    }

    #[test]
    fn detects_clamped_outer_edge_for_promotion_probe() {
        let req = RECT {
            left: 3840,
            top: 2056,
            right: 7680,
            bottom: 2160,
        };
        let clamped = RECT {
            left: 3840,
            top: 2056,
            right: 7680,
            bottom: 2052,
        };
        assert!(is_outer_edge_clamped(ABE_BOTTOM, req, clamped));
        assert!(!is_outer_edge_clamped(ABE_BOTTOM, req, req));
    }

    #[test]
    fn parks_onscreen_minimized_titlebar_strips_only() {
        let classic_strip = RECT {
            left: 100,
            top: 1009,
            right: 257,
            bottom: 1034,
        };
        assert!(should_park_minimized_rect_with_bounds(
            classic_strip,
            260 + 128,
            60 + 64
        ));

        let already_parked = RECT {
            left: -32000,
            top: -32000,
            right: -31843,
            bottom: -31975,
        };
        assert!(!should_park_minimized_rect_with_bounds(
            already_parked,
            260 + 128,
            60 + 64
        ));

        let normal_window = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        assert!(!should_park_minimized_rect_with_bounds(
            normal_window,
            260 + 128,
            60 + 64
        ));

        let empty_window = RECT::default();
        assert!(!should_park_minimized_rect_with_bounds(
            empty_window,
            260 + 128,
            60 + 64
        ));
    }
}
