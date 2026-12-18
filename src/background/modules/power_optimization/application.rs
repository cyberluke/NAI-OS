//! Keep-hot — keeps the last K user-activated applications responsive.
//!
//! Problem: Windows 11 applies EcoQoS execution-speed throttling and
//! aggressive memory prioritization to background processes, so a dock click
//! on an app that sat in the background can take seconds to wake — with no
//! feedback, the user clicks again and the second click minimizes the
//! now-foreground but still-frozen window ("3 clicks to show").
//!
//! This module pins the last K foreground apps (default 3) into the hot path:
//!   * `PROCESS_POWER_THROTTLING` → execution-speed throttling OFF (no
//!     EcoQoS downclocking while backgrounded);
//!   * `PROCESS_MEMORY_PRIORITY` → NORMAL (5), so the working set is not
//!     aggressively trimmed while the app is not focused.
//!
//! Overrides are revoked when the app leaves the hot set or its process dies.
//! All Win32 calls run on a dedicated worker thread; the hook callback only
//! enqueues a PID (cheap-callback rule, same as focus_prediction spec §27).

use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::Ordering,
        mpsc::{self, RecvTimeoutError, TryRecvError},
    },
    time::Duration,
};

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    System::Threading::{
        GetExitCodeProcess, MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_NORMAL, OpenProcess,
        OpenThread, PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SET_INFORMATION, ProcessMemoryPriority, ProcessPowerThrottling,
        SetProcessInformation, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        THREAD_SET_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

use crate::{
    hook::HookManager,
    modules::power_optimization::responsiveness::{
        disable_execution_speed_throttling, prefer_p_cores_for_thread, set_thread_high_qos,
    },
    utils::spawn_named_thread,
    windows_api::{event_window::IS_INTERACTIVE_SESSION, window::Window, window::event::WinEvent},
};

/// How many recently activated apps stay hot.
const HOT_CAPACITY: usize = 8;
/// Worker wake period: refreshes the policies (idempotent) and prunes dead
/// processes even without new foreground events.
const REFRESH_PERIOD_MS: u64 = 10_000;
/// `PROCESS_POWER_THROTTLING_STATE` version 1, execution-speed policy mask.
const POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
/// `STILL_ACTIVE` exit code (a process that has not exited).
const STILL_ACTIVE_EXIT: u32 = 0x103;

pub struct KeepHotManager {
    /// PIDs queued by the hook thread or pre-activation boosters.
    tx: mpsc::Sender<u32>,
}

struct Inner {
    /// Hot process ids, oldest → newest (back = most recently activated).
    hot: VecDeque<u32>,
}

impl KeepHotManager {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let inner = Mutex::new(Inner {
            hot: VecDeque::new(),
        });

        // Foreground collector: cheap callback on the hook dispatcher thread
        // (PID read + channel send, no Win32 policy calls).
        let hook_tx = tx.clone();
        HookManager::subscribe(move |(event, origin)| {
            if event != WinEvent::SystemForeground {
                return;
            }
            if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                return;
            }
            let Some(pid) = foreground_pid(&origin) else {
                return;
            };
            let _ = hook_tx.send(pid);
        });

        // Seed the hot set with the current foreground app so the app the
        // user is working with is hot immediately at startup.
        let foreground = Window::get_foregrounded();
        if let Some(pid) = foreground_pid(&foreground) {
            let _ = tx.send(pid);
        }

        spawn_named_thread("KeepHot", move || Self::worker(inner, rx));
        Self { tx }
    }

    pub fn instance() -> &'static Self {
        static MANAGER: std::sync::LazyLock<KeepHotManager> =
            std::sync::LazyLock::new(KeepHotManager::new);
        &MANAGER
    }

    /// Promote a PID immediately before window restoration/focus or right after
    /// launch so it leaves EcoQoS without waiting for `WinEvent::SystemForeground`.
    pub fn promote_now(&self, pid: u32) {
        if pid == 0 || pid == std::process::id() {
            return;
        }
        apply_hot(pid);
        let _ = self.tx.send(pid);
    }

    fn worker(inner: Mutex<Inner>, rx: mpsc::Receiver<u32>) {
        loop {
            let mut arrived: Vec<u32> = Vec::new();
            match rx.recv_timeout(Duration::from_millis(REFRESH_PERIOD_MS)) {
                Ok(pid) => {
                    arrived.push(pid);
                    // Drain anything else that arrived meanwhile (bounded so
                    // a foreground storm cannot grow the vec unbounded).
                    while arrived.len() < 64 {
                        match rx.try_recv() {
                            Ok(p) => arrived.push(p),
                            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                continue;
            }

            let mut inner = inner.lock().unwrap_or_else(|e| e.into_inner());
            // Promote the arrived pids: dedupe, move to the back (most
            // recent), apply the hot policies immediately.
            for pid in arrived {
                if pid == std::process::id() {
                    continue;
                }
                if let Some(pos) = inner.hot.iter().position(|&p| p == pid) {
                    inner.hot.remove(pos);
                }
                inner.hot.push_back(pid);
                apply_hot(pid);
            }
            // Prune dead processes (revoke their overrides first).
            inner.hot.retain(|&pid| {
                if process_alive(pid) {
                    true
                } else {
                    revoke_hot(pid);
                    false
                }
            });
            // Evict the oldest beyond capacity.
            while inner.hot.len() > HOT_CAPACITY {
                if let Some(pid) = inner.hot.pop_front() {
                    revoke_hot(pid);
                }
            }
            // Re-apply to the survivors (idempotent + cheap): counters any
            // system re-throttling since the last pass and self-heals apps
            // that respawned a main window process.
            for &pid in inner.hot.iter() {
                apply_hot(pid);
            }
        }
    }
}

/// Resolve a foreground event to a keep-hot PID.
///
/// The callback must stay CHEAP and lock-free (cheap-callback rule, same as
/// focus_prediction spec §27): NO registry lookups here. In particular the
/// `interactable_windows` membership check is FORBIDDEN — `USER_APPS_MANAGER`
/// is a `LazyLock` whose init enumerates every window; touching it from the
/// hook thread (or from the startup seed) can deadlock boot. Widget/webview
/// pids landing in the hot set are harmless: capacity evicts them and they
/// are our own UI processes.
fn foreground_pid(origin: &Window) -> Option<u32> {
    // Never pin NAI OS' own windows (the dock/toolbar webviews live in our
    // processes or their WebView2 children; keeping them hot is pointless).
    if origin.process().is_seelen() {
        return None;
    }
    let pid = origin.process().id();
    if pid == 0 {
        return None;
    }
    Some(pid)
}

/// Open the process with just the rights we need; the callback runs only on
/// success. Elevated processes (admin apps) are not manageable from here and
/// are skipped with a trace — never an error.
fn with_process(pid: u32, f: impl FnOnce(HANDLE)) {
    let handle = match unsafe { OpenProcess(PROCESS_SET_INFORMATION, false, pid) } {
        Ok(h) => h,
        Err(_) => {
            log::trace!("keep-hot: cannot open pid {pid} (elevated or gone)");
            return;
        }
    };
    f(handle);
    unsafe {
        let _ = CloseHandle(handle);
    }
}

/// Pre-activation boost before Dock switches to `hwnd`: removes EcoQoS +
/// timer throttling from the owning process AND elevates the window's UI thread
/// (`ThreadPowerThrottling` off + P-core preference + `ABOVE_NORMAL`) so the
/// target window wakes immediately on `SW_RESTORE` / `SetForegroundWindow`.
pub fn boost_window_before_focus(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    let mut pid: u32 = 0;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != 0 && pid != std::process::id() {
        KeepHotManager::instance().promote_now(pid);
    }
    if tid != 0 {
        if let Ok(thread) = unsafe {
            OpenThread(
                THREAD_SET_INFORMATION | THREAD_SET_LIMITED_INFORMATION,
                false,
                tid,
            )
        } {
            set_thread_high_qos(thread);
            prefer_p_cores_for_thread(thread);
            let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL) };
            unsafe {
                let _ = CloseHandle(thread);
            }
        }
    }
}

/// Immediately promote a newly launched GUI process into the hot set so its
/// cold startup runs on P-cores without EcoQoS / timer-resolution throttling.
pub fn boost_launched_pid(pid: u32) {
    if pid != 0 && pid != std::process::id() {
        KeepHotManager::instance().promote_now(pid);
    }
}

/// Pin `pid` into the hot path: EcoQoS + timer throttling off + normal memory priority.
fn apply_hot(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    with_process(pid, |handle| {
        let r1 = disable_execution_speed_throttling(handle);
        // Normal memory priority → working set is not aggressively trimmed.
        let mem = MEMORY_PRIORITY_INFORMATION {
            MemoryPriority: MEMORY_PRIORITY_NORMAL,
        };
        let r2 = unsafe {
            SetProcessInformation(
                handle,
                ProcessMemoryPriority,
                &mem as *const _ as *const _,
                std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
            )
        };
        if r1.is_err() || r2.is_err() {
            log::trace!(
                "keep-hot: policy update failed for pid {pid} (power {r1:?}, memory {r2:?})"
            );
        }
    });
}

/// Release the hot overrides: power throttling back to system default
/// (enabled). Memory priority is left at NORMAL — the documented default —
/// so an app leaving the hot set is never actively degraded.
fn revoke_hot(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    with_process(pid, |handle| {
        let power = PROCESS_POWER_THROTTLING_STATE {
            Version: 1,
            ControlMask: POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: POWER_THROTTLING_EXECUTION_SPEED, // 1 = throttling enabled
        };
        let _ = unsafe {
            SetProcessInformation(
                handle,
                ProcessPowerThrottling,
                &power as *const _ as *const _,
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
    });
}

/// Cheap aliveness check: a dead PID fails to open or reports an exit code
/// other than STILL_ACTIVE.
fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION,
            false,
            pid,
        )
    } {
        Ok(handle) => {
            let mut exit_code: u32 = 0;
            let queried = unsafe { GetExitCodeProcess(handle, &mut exit_code) }.is_ok();
            unsafe {
                let _ = CloseHandle(handle);
            }
            queried && exit_code == STILL_ACTIVE_EXIT
        }
        // Unopenable = dead or elevated; an elevated app cannot be managed
        // here anyway, so dropping it from the hot set is correct (the next
        // foreground of that app re-adds and re-tries it).
        Err(_) => false,
    }
}
