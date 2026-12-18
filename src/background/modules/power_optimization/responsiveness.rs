//! Shell responsiveness pin — keeps NAI OS itself out of Windows' background
//! throttling path and elevates critical interaction paths before clicks land.
//!
//! Scheduling hierarchy:
//!   * Native input/hook dispatchers (`WinEventHook`, `HookManager`, `PopupCoordinatorMouse`):
//!     `THREAD_PRIORITY_HIGHEST` + HighQoS (`ThreadPowerThrottling` off) + P-core CPU Sets,
//!     blocked on events when idle (0% idle CPU).
//!   * Main UI message-pump thread & interactive preview capture lane:
//!     `THREAD_PRIORITY_ABOVE_NORMAL` + HighQoS + P-core CPU Sets.
//!   * Background thumbnail capture threads: `THREAD_PRIORITY_BELOW_NORMAL`.
//!   * Host + descendant `msedgewebview2.exe` processes: `HIGH_PRIORITY_CLASS`,
//!     EcoQoS + timer-resolution throttling off (ported from `TaskQoS`),
//!     `MEMORY_PRIORITY_NORMAL`, and WebView2 threads dynamically promoted from
//!     `ABOVE_NORMAL` -> `HIGHEST` + P-core CPU Sets on cursor approach / trigger /
//!     click with 350ms hysteresis restore.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::c_void,
    mem::size_of,
    sync::{
        LazyLock, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use parking_lot::RwLock;
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, RECT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        SystemInformation::{
            CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
        },
        Threading::{
            GetCurrentProcess, GetCurrentThread, GetPriorityClass, GetProcessInformation,
            GetThreadPriority, HIGH_PRIORITY_CLASS, MEMORY_PRIORITY_INFORMATION,
            MEMORY_PRIORITY_NORMAL, OpenProcess, OpenThread,
            PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
            PROCESS_SET_INFORMATION, ProcessMemoryPriority, ProcessPowerThrottling,
            SetPriorityClass, SetProcessInformation, SetThreadInformation, SetThreadPriority,
            SetThreadSelectedCpuSets, THREAD_POWER_THROTTLING_CURRENT_VERSION,
            THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
            THREAD_PRIORITY, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_BELOW_NORMAL,
            THREAD_PRIORITY_HIGHEST, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_INFORMATION,
            THREAD_SET_LIMITED_INFORMATION, ThreadPowerThrottling,
        },
    },
    UI::WindowsAndMessaging::GetWindowRect,
};

use crate::utils::spawn_named_thread;

/// WebView2 child image (one browser process per environment, with renderer,
/// GPU, utility and crashpad children below it).
const WEBVIEW_EXE: &str = "msedgewebview2.exe";
/// How often the policy is re-asserted for the host and every WebView2 child.
const REFRESH_PERIOD: Duration = Duration::from_secs(5);
/// Keep interactive shell + WebView2 threads boosted for 350ms after the last
/// cursor approach, trigger, or pointer-down signal before restoring baseline.
const INTERACTION_BOOST_HYSTERESIS_MS: u64 = 350;
/// Minimum cadence between cursor-move boost signals from `WH_MOUSE_LL`.
const POINTER_MOVE_THROTTLE_MS: u64 = 40;
/// Approach margin (physical px) around Dock, Launcher, and Preview windows so
/// interaction threads boost *before* the cursor crosses the window edge.
const HOT_SURFACE_APPROACH_MARGIN_PX: i32 = 48;
/// Bound the "already reported" set; PIDs are reused and re-reporting a pin is
/// harmless.
const REPORTED_LIMIT: usize = 256;

static WAKE_SUPERVISOR: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
static BOOST_DEADLINE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_POINTER_MOVE_SIGNAL_MS: AtomicU64 = AtomicU64::new(0);
static CURRENTLY_BOOSTED: AtomicBool = AtomicBool::new(false);

static P_CORE_CPU_SETS: LazyLock<Vec<u32>> = LazyLock::new(discover_p_core_cpu_sets);

#[derive(Clone, Copy, Debug)]
struct HotSurface {
    hwnd: isize,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

static HOT_SURFACES: LazyLock<RwLock<Vec<HotSurface>>> = LazyLock::new(|| RwLock::new(Vec::new()));

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Discovers logical CPU Set IDs for performance cores (`EfficiencyClass` above
/// minimum) on heterogeneous CPUs (e.g. Intel Core Ultra 9 285K P+E cores).
/// Returns an empty slice on homogeneous CPUs.
fn discover_p_core_cpu_sets() -> Vec<u32> {
    let mut required_bytes: u32 = 0;
    let _ = unsafe { GetSystemCpuSetInformation(None, 0, &mut required_bytes, None, Some(0)) };
    if required_bytes == 0 {
        return Vec::new();
    }

    let mut buffer = vec![0u8; required_bytes as usize];
    let ok = unsafe {
        GetSystemCpuSetInformation(
            Some(buffer.as_mut_ptr() as *mut SYSTEM_CPU_SET_INFORMATION),
            required_bytes,
            &mut required_bytes,
            None,
            Some(0),
        )
    };
    if !ok.as_bool() || required_bytes == 0 {
        return Vec::new();
    }

    let mut entries: Vec<(u32, u8)> = Vec::new();
    let mut offset = 0usize;
    let limit = (required_bytes as usize).min(buffer.len());
    while offset + 8 <= limit {
        let info = unsafe { &*(buffer.as_ptr().add(offset) as *const SYSTEM_CPU_SET_INFORMATION) };
        let size = info.Size as usize;
        if size == 0 || offset + size > limit {
            break;
        }
        if info.Type == CpuSetInformation {
            let cpu_set = unsafe { &info.Anonymous.CpuSet };
            entries.push((cpu_set.Id, cpu_set.EfficiencyClass));
        }
        offset += size;
    }

    select_p_core_cpu_sets(&entries)
}

/// Pure P-core selector (unit-tested): returns CPU Set IDs strictly above the
/// minimum `EfficiencyClass`, or empty on homogeneous systems.
fn select_p_core_cpu_sets(entries: &[(u32, u8)]) -> Vec<u32> {
    let Some(&(_, min_eff)) = entries.iter().min_by_key(|&&(_, eff)| eff) else {
        return Vec::new();
    };
    let Some(&(_, max_eff)) = entries.iter().max_by_key(|&&(_, eff)| eff) else {
        return Vec::new();
    };
    if max_eff <= min_eff {
        return Vec::new();
    }
    entries
        .iter()
        .filter(|&&(_, eff)| eff > min_eff)
        .map(|&(id, _)| id)
        .collect()
}

/// Soft P-core CPU Set preference for a thread. Unlike hard affinity masks,
/// Windows 11 CPU Sets still spill to E-cores if P-cores are saturated.
pub fn prefer_p_cores_for_thread(handle: HANDLE) {
    let sets = &*P_CORE_CPU_SETS;
    if sets.is_empty() {
        return;
    }
    unsafe {
        let _ = SetThreadSelectedCpuSets(handle, sets);
    }
}

pub fn clear_p_core_preference_for_thread(handle: HANDLE) {
    if P_CORE_CPU_SETS.is_empty() {
        return;
    }
    unsafe {
        let _ = SetThreadSelectedCpuSets(handle, &[]);
    }
}

/// Disable EcoQoS on an individual Win32 thread (`ThreadPowerThrottling`).
pub fn set_thread_high_qos(handle: HANDLE) {
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    unsafe {
        let _ = SetThreadInformation(
            handle,
            ThreadPowerThrottling,
            &state as *const _ as *const c_void,
            size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

/// Pin the shell's own UI into the OS hot path.
///
/// MUST be called from the main thread, before the Tauri event loop starts.
pub fn pin_shell_hot() {
    let host_pinned = apply_to_current_process();
    let thread_pinned = pin_main_thread();
    let p_core_count = P_CORE_CPU_SETS.len();
    if host_pinned && thread_pinned {
        log::info!(
            "shell-hot: host + message-pump pinned (EcoQoS+TimerRes off, p_core_sets={p_core_count}); \
             WebView2 tree re-asserted every {}s + pre-click interaction boost",
            REFRESH_PERIOD.as_secs()
        );
    } else {
        log::warn!(
            "shell-hot: pin incomplete (host={host_pinned}, thread={thread_pinned}, p_core_sets={p_core_count}); \
             shell clicks may stall under CPU load"
        );
    }
    let (tx, rx) = mpsc::sync_channel(4);
    let _ = WAKE_SUPERVISOR.set(tx);
    spawn_named_thread("ShellHot", move || {
        pin_above_normal_thread();
        supervisor(rx);
    });
}

/// Immediately wake the `ShellHot` supervisor and boost WebView2 threads.
pub fn boost_webviews_now() {
    boost_interaction("webview-created");
}

/// Extend the interactive boost deadline by 350ms and wake `ShellHot`
/// immediately (non-blocking). Safe to call from any thread or hook.
pub fn boost_interaction(_reason: &'static str) {
    let deadline = now_ms().saturating_add(INTERACTION_BOOST_HYSTERESIS_MS);
    let mut current = BOOST_DEADLINE_MS.load(Ordering::Relaxed);
    while deadline > current {
        match BOOST_DEADLINE_MS.compare_exchange_weak(
            current,
            deadline,
            Ordering::Release,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
    if let Some(tx) = WAKE_SUPERVISOR.get() {
        let _ = tx.try_send(());
    }
}

/// Lock-free / non-blocking hook entry point for `WH_MOUSE_LL`.
/// Triggers `boost_interaction` on button-down over a hot surface OR on
/// cursor approach (throttled to 40ms) without ever blocking the hook chain.
pub fn on_low_level_pointer_event(is_button_down: bool, x: i32, y: i32) {
    if !is_button_down {
        let now = now_ms();
        let last = LAST_POINTER_MOVE_SIGNAL_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) < POINTER_MOVE_THROTTLE_MS {
            return;
        }
        if !is_point_near_hot_surface(x, y) {
            return;
        }
        LAST_POINTER_MOVE_SIGNAL_MS.store(now, Ordering::Relaxed);
        boost_interaction("cursor-approach");
        return;
    }

    if is_point_near_hot_surface(x, y) {
        boost_interaction("pointer-down");
    }
}

/// Register or update an interactive shell surface (Dock, NAI Apps Launcher,
/// WEG Preview) so `WH_MOUSE_LL` can detect cursor approach *before* a click.
pub fn register_hot_surface_hwnd(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return;
    }
    let key = hwnd.0 as isize;
    let entry = HotSurface {
        hwnd: key,
        left: rect.left - HOT_SURFACE_APPROACH_MARGIN_PX,
        top: rect.top - HOT_SURFACE_APPROACH_MARGIN_PX,
        right: rect.right + HOT_SURFACE_APPROACH_MARGIN_PX,
        bottom: rect.bottom + HOT_SURFACE_APPROACH_MARGIN_PX,
    };
    let mut guard = HOT_SURFACES.write();
    if let Some(existing) = guard.iter_mut().find(|s| s.hwnd == key) {
        *existing = entry;
    } else {
        guard.push(entry);
    }
}

#[allow(dead_code)]
pub fn unregister_hot_surface_hwnd(hwnd: HWND) {
    let key = hwnd.0 as isize;
    let mut guard = HOT_SURFACES.write();
    guard.retain(|s| s.hwnd != key);
}

fn is_point_near_hot_surface(x: i32, y: i32) -> bool {
    let Some(guard) = HOT_SURFACES.try_read() else {
        return false;
    };
    guard
        .iter()
        .any(|s| x >= s.left && x <= s.right && y >= s.top && y <= s.bottom)
}

/// Pin a latency-critical native input/hook dispatcher thread permanently to
/// `THREAD_PRIORITY_HIGHEST` + HighQoS + P-core preference.
pub fn pin_critical_input_thread() {
    let thread = unsafe { GetCurrentThread() };
    let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_HIGHEST) };
    set_thread_high_qos(thread);
    prefer_p_cores_for_thread(thread);
}

/// Keep the calling thread at `THREAD_PRIORITY_ABOVE_NORMAL` + HighQoS + P-core
/// preference (for the main message loop and interactive capture lane).
pub fn pin_above_normal_thread() {
    let thread = unsafe { GetCurrentThread() };
    let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL) };
    set_thread_high_qos(thread);
    prefer_p_cores_for_thread(thread);
}

/// Lower a background worker thread (e.g. idle thumbnail capture) one step below
/// normal inside our `HIGH_PRIORITY_CLASS` process so it never preempts the
/// main UI message loop or IPC handlers while still beating normal apps.
pub fn pin_below_normal_thread() {
    if let Err(err) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) }
    {
        log::trace!("shell-hot: background thread priority not adjusted: {err}");
    }
}

/// RAII guard that elevates the current Tauri command/worker thread to
/// `THREAD_PRIORITY_HIGHEST` + HighQoS + P-core preference during Dock window
/// switching or app launch dispatch, restoring prior scheduling on Drop.
pub struct InteractionThreadGuard {
    prev_priority: i32,
}

impl InteractionThreadGuard {
    pub fn enter(reason: &'static str) -> Self {
        boost_interaction(reason);
        let thread = unsafe { GetCurrentThread() };
        let prev_priority = unsafe { GetThreadPriority(thread) };
        let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_HIGHEST) };
        set_thread_high_qos(thread);
        prefer_p_cores_for_thread(thread);
        Self { prev_priority }
    }
}

impl Drop for InteractionThreadGuard {
    fn drop(&mut self) {
        let thread = unsafe { GetCurrentThread() };
        if self.prev_priority != i32::MAX {
            let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY(self.prev_priority)) };
        }
        clear_p_core_preference_for_thread(thread);
    }
}

fn pin_main_thread() -> bool {
    let thread = unsafe { GetCurrentThread() };
    set_thread_high_qos(thread);
    prefer_p_cores_for_thread(thread);
    match unsafe { SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL) } {
        Ok(()) => true,
        Err(err) => {
            log::trace!("shell-hot: main thread priority not raised: {err}");
            false
        }
    }
}

fn supervisor(rx: mpsc::Receiver<()>) {
    let mut reported: HashSet<u32> = HashSet::new();
    let mut cached_pids: HashSet<u32> = HashSet::new();
    let mut last_scan = Instant::now() - REFRESH_PERIOD;

    loop {
        let now = now_ms();
        let deadline = BOOST_DEADLINE_MS.load(Ordering::Acquire);
        let should_boost = now < deadline;
        let was_boosted = CURRENTLY_BOOSTED.load(Ordering::Relaxed);

        if last_scan.elapsed() >= REFRESH_PERIOD || (should_boost && cached_pids.is_empty()) {
            apply_to_current_process();
            let descendants = webview_descendants();
            cached_pids = descendants.iter().copied().collect();
            for pid in descendants {
                apply_to_webview(pid, &mut reported);
            }
            if reported.len() > REPORTED_LIMIT {
                reported.clear();
            }
            last_scan = Instant::now();
        }

        if should_boost {
            if !was_boosted {
                CURRENTLY_BOOSTED.store(true, Ordering::Release);
            }
            apply_webview_thread_tier(&cached_pids, true);
        } else if was_boosted {
            CURRENTLY_BOOSTED.store(false, Ordering::Release);
            apply_webview_thread_tier(&cached_pids, false);
        } else if last_scan.elapsed() < Duration::from_millis(50) {
            // Keep baseline WebView2 threads out of EcoQoS on periodic sweeps.
            apply_webview_thread_tier(&cached_pids, false);
        }

        let wait = if should_boost {
            Duration::from_millis(deadline.saturating_sub(now_ms()).clamp(25, 350))
        } else {
            REFRESH_PERIOD
        };
        match rx.recv_timeout(wait) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Host process policy: high-priority scheduling, no EcoQoS downclocking, and a
/// working set Windows will not trim just because the shell is not focused.
fn apply_to_current_process() -> bool {
    let process = unsafe { GetCurrentProcess() };
    let priority = unsafe { SetPriorityClass(process, HIGH_PRIORITY_CLASS) };
    let power = disable_execution_speed_throttling(process);
    let memory = set_normal_memory_priority(process);
    let pinned = priority.is_ok() && power.is_ok() && memory.is_ok();
    if !pinned {
        log::trace!(
            "shell-hot: own process policy incomplete \
             (priority={priority:?}, power={power:?}, memory={memory:?})"
        );
    }
    pinned
}

fn apply_to_webview(pid: u32, reported: &mut HashSet<u32>) {
    let handle = match unsafe { OpenProcess(PROCESS_SET_INFORMATION, false, pid) } {
        Ok(handle) => handle,
        Err(err) => {
            log::trace!("shell-hot: cannot open webview pid {pid}: {err}");
            return;
        }
    };

    let priority = unsafe { SetPriorityClass(handle, HIGH_PRIORITY_CLASS) };
    let power = disable_execution_speed_throttling(handle);
    let memory = set_normal_memory_priority(handle);
    unsafe {
        let _ = CloseHandle(handle);
    }

    if priority.is_err() || power.is_err() {
        log::trace!(
            "shell-hot: webview pid {pid} policy incomplete \
             (priority={priority:?}, power={power:?}, memory={memory:?})"
        );
        return;
    }
    if reported.insert(pid) {
        log::debug!(
            "shell-hot: pinned webview pid {pid} (high priority, EcoQoS+TimerRes off, memory={})",
            if memory.is_ok() { "normal" } else { "sandboxed" }
        );
    }
}

/// Ported from `TaskQoS` (`HotPathQoS`): clears both execution-speed throttling
/// AND timer-resolution throttling, falling back to `EXECUTION_SPEED` alone if
/// an older Windows build rejects `IGNORE_TIMER_RESOLUTION`.
pub(crate) fn disable_execution_speed_throttling(handle: HANDLE) -> windows::core::Result<()> {
    let mask_full =
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    let state_full = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: mask_full,
        StateMask: 0,
    };
    let res = unsafe {
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &state_full as *const _ as *const c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if res.is_ok() {
        return Ok(());
    }

    let state_compat = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    unsafe {
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &state_compat as *const _ as *const c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    }
}

/// Read-back verification helper (ported from `TaskQoS`) for diagnostics/tests.
#[allow(dead_code)]
pub(crate) fn verify_process_high_qos(handle: HANDLE) -> (u32, bool) {
    let prio = unsafe { GetPriorityClass(handle) };
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    let ok = unsafe {
        GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &mut state as *mut _ as *mut c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    let high_qos = ok.is_ok() && (state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) == 0;
    (prio, high_qos)
}

fn set_normal_memory_priority(handle: HANDLE) -> windows::core::Result<()> {
    let memory = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: MEMORY_PRIORITY_NORMAL,
    };
    unsafe {
        SetProcessInformation(
            handle,
            ProcessMemoryPriority,
            &memory as *const _ as *const c_void,
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    }
}

fn apply_webview_thread_tier(webview_pids: &HashSet<u32>, boosted: bool) {
    if webview_pids.is_empty() {
        return;
    }
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return;
    };
    if snapshot.is_invalid() {
        return;
    }
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let target_prio = if boosted {
        THREAD_PRIORITY_HIGHEST
    } else {
        THREAD_PRIORITY_ABOVE_NORMAL
    };
    if unsafe { Thread32First(snapshot, &mut entry) }.is_ok() {
        loop {
            if webview_pids.contains(&entry.th32OwnerProcessID) {
                if let Ok(handle) = unsafe {
                    OpenThread(
                        THREAD_SET_INFORMATION
                            | THREAD_SET_LIMITED_INFORMATION
                            | THREAD_QUERY_LIMITED_INFORMATION,
                        false,
                        entry.th32ThreadID,
                    )
                } {
                    let _ = unsafe { SetThreadPriority(handle, target_prio) };
                    set_thread_high_qos(handle);
                    if boosted {
                        prefer_p_cores_for_thread(handle);
                    } else {
                        clear_p_core_preference_for_thread(handle);
                    }
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                }
            }
            if unsafe { Thread32Next(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snapshot);
    }
}

/// All `msedgewebview2.exe` processes below this process (renderers included,
/// even when a non-WebView2 process sits in between).
fn webview_descendants() -> Vec<u32> {
    let mut processes: Vec<(u32, u32, String)> = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        if snapshot.is_invalid() {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                processes.push((
                    entry.th32ProcessID,
                    entry.th32ParentProcessID,
                    wide_to_string(&entry.szExeFile),
                ));
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    select_webview_descendants(std::process::id(), &processes)
}

/// Pure selection step (unit-tested): walk the process tree from `root` and
/// return every descendant whose image is `WEBVIEW_EXE`.
fn select_webview_descendants(root: u32, processes: &[(u32, u32, String)]) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    for (index, (_, parent, _)) in processes.iter().enumerate() {
        children.entry(*parent).or_default().push(index);
    }

    let mut selected = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    queue.push_back(root);

    while let Some(parent) = queue.pop_front() {
        let Some(indices) = children.get(&parent) else {
            continue;
        };
        for &index in indices {
            let (pid, _, image) = &processes[index];
            if !seen.insert(*pid) {
                continue;
            }
            queue.push_back(*pid);
            if image.eq_ignore_ascii_case(WEBVIEW_EXE) {
                selected.push(*pid);
            }
        }
    }

    selected
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: u32, image: &str) -> (u32, u32, String) {
        (pid, parent, image.to_string())
    }

    #[test]
    fn selects_webviews_only_from_our_tree() {
        let processes = vec![
            proc(1, 0, "NAI-OS.exe"),
            proc(2, 1, WEBVIEW_EXE), // browser process
            proc(3, 2, WEBVIEW_EXE), // renderer
            proc(4, 1, "node.exe"),  // unrelated child
            proc(5, 4, WEBVIEW_EXE), // webview below a non-webview child
            proc(6, 0, WEBVIEW_EXE), // unrelated top-level tree
            proc(7, 6, WEBVIEW_EXE), // descendant of the unrelated tree
        ];

        let mut selected = select_webview_descendants(1, &processes);
        selected.sort_unstable();
        assert_eq!(selected, vec![2, 3, 5]);
    }

    #[test]
    fn tolerates_missing_parents_and_repeated_pids() {
        let processes = vec![
            proc(10, 99, WEBVIEW_EXE), // parent not present in the snapshot
            proc(11, 1, WEBVIEW_EXE),
            proc(1, 2, "NAI-OS.exe"), // pathological repeat of the root pid
            proc(2, 1, WEBVIEW_EXE),
        ];
        // Neither the missing-parent orphan nor the repeated root may loop or
        // be reported as a webview child of itself.
        assert_eq!(select_webview_descendants(1, &processes).len(), 2);
    }

    #[test]
    fn selects_only_p_cores_on_heterogeneous_cpu_sets() {
        let hybrid = vec![(100, 1), (101, 1), (102, 0), (103, 0)];
        assert_eq!(select_p_core_cpu_sets(&hybrid), vec![100, 101]);

        let homogeneous = vec![(100, 0), (101, 0), (102, 0)];
        assert!(select_p_core_cpu_sets(&homogeneous).is_empty());
    }
}
