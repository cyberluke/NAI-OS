use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use parking_lot::RwLock;
use seelen_core::handlers::SeelenEvent;
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook},
        WindowsAndMessaging::{
            DispatchMessageW, EVENT_MAX, EVENT_MIN, GetMessageW, MSG, OBJID_WINDOW,
            TranslateMessage,
        },
    },
};

use crate::{
    app::emit_to_webviews,
    error::{Result, ResultLogExt},
    event_manager,
    state::application::FULL_STATE,
    utils::spawn_named_thread,
    widgets::weg::SeelenWeg,
    windows_api::{
        WindowEnumerator,
        event_window::IS_INTERACTIVE_SESSION,
        input::Mouse,
        window::{Window, event::WinEvent},
    },
};

pub static LOG_WIN_EVENTS: AtomicBool = AtomicBool::new(false);

pub struct HookManager;

// HookManager's signal bus is the hottest in the process: a native WinEvent
// storm from many concurrent Chromium/Electron windows (Code Insiders, webviews)
// regularly bursts past the default 4096-slot bus, and the drops left the shell
// unresponsive (live: 42k dropped events/Hr, widgets/tray/previews starved).
// A deeper bounded bus (16k) absorbs the bursts so critical events
// (SystemForeground, ObjectDestroy, move/size start/end) reach the dispatcher
// instead of being dropped. It is still bounded: a true infinite storm still
// degrades by dropping (latest-state wins). The single dispatcher drains
// whatever it can; raising the ceiling removes the *avoidable* drops.
event_manager!(HookManager, (WinEvent, Window), 16384);

impl HookManager {
    /// this will be called without waiting for the event to be processed
    /// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook#remarks
    extern "system" fn raw_win_event_hook_recv(
        _hook_handle: HWINEVENTHOOK,
        event: u32,
        origin: HWND,
        id_object: i32,
        _id_child: i32,
        _id_event_thread: u32,
        _dwms_event_time: u32,
    ) {
        if id_object != OBJID_WINDOW.0 {
            return;
        }

        // CRITICAL: Skip event processing when session is not interactive (locked/switched)
        // This prevents excessive CPU usage from processing thousands of events per second
        // when the user has locked the screen or switched users
        if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
            return;
        }

        // deprecated code refactor this on future.
        if FULL_STATE.load().is_weg_enabled() {
            // raw events should be only used for a fastest and immediately processing
            SeelenWeg::process_raw_win_event(event, origin).log_error();
        }

        let event = WinEvent::from(event);
        let origin = Window::from(origin);

        // Performance guard: keep high-frequency, purely-transient events OFF
        // the shared Handler bus. ObjectLocationChange fires on every movement /
        // animation / repaint across the whole session (thousands/sec under load)
        // and NO subscriber consumes it directly — it only feeds the debounced /
        // throttled synthetic rect events below. Routing it through the bounded
        // bus saturated the 256 slot queue, so `try_send` dropped the events that
        // actually matter (SystemForeground, ObjectDestroy, move/size start/end),
        // leaving the shell unresponsive to input. Feed only the debouncers.
        if event == WinEvent::ObjectLocationChange {
            event.debounce_as_needed(&origin);
            if FULL_STATE.load().is_weg_enabled()
                && crate::windows_api::app_bar::needs_minimized_window_parking(origin.hwnd())
            {
                Self::send((event, origin));
            }
            return;
        }

        Self::send((event, origin));
        event.debounce_as_needed(&origin);
    }

    fn start() {
        // The check for IS_INTERACTIVE_SESSION here is not redundant with the one in
        // raw_win_event_hook_recv. On a session switch, Windows fires events for ALL
        // session windows simultaneously, flooding the unbounded channel before
        // WM_WTSSESSION_CHANGE can be delivered to BgWindowProc (which runs on a
        // separate thread). The dispatcher thread then drains that backlog calling
        // expensive Win32 APIs (as_focused_app_information, etc.) for every queued
        // event even though IS_INTERACTIVE_SESSION is already false. This check makes
        // each backlogged event a cheap no-op (atomic load + branch) instead.
        let eid = Self::subscribe(|(event, mut origin)| {
            static PIN_DISPATCHER: std::sync::Once = std::sync::Once::new();
            PIN_DISPATCHER.call_once(|| {
                crate::modules::power_optimization::responsiveness::pin_critical_input_thread();
            });
            if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                return;
            }
            if event == WinEvent::SystemForeground {
                origin = Window::get_foregrounded(); // sometimes this event is emited with the wrong origin
            }
            Self::legacy_process_event(event, origin);
        });
        Self::set_event_handler_priority(&eid, 1);

        spawn_named_thread("WinEventHook", move || unsafe {
            crate::modules::power_optimization::responsiveness::pin_critical_input_thread();
            SetWinEventHook(
                EVENT_MIN,
                EVENT_MAX,
                None,
                Some(HookManager::raw_win_event_hook_recv),
                0,
                0,
                0,
            );

            let mut msg: MSG = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }

    #[allow(dead_code)]
    fn log_event(event: WinEvent, origin: Window) {
        use owo_colors::OwoColorize;
        if event == WinEvent::ObjectLocationChange {
            return;
        }
        let event_value = event.green();
        if event == WinEvent::ObjectDestroy {
            return println!("{event_value:?}({:0x})", origin.address());
        }
        println!("{event_value:?} | {origin:?}");
    }

    fn legacy_process_event(event: WinEvent, origin: Window) {
        // Self::log_event(event, origin);

        // Prod-grade maximize re-snap: when a window FINISHES a move/resize and
        // lands maximized, make sure it actually occupies its monitor's CURRENT
        // work area (which an AppBar like `@seelen/fancy-toolbar` reserved). The
        // AppBar-registration hook above already re-snaps ALREADY-maximized
        // windows; this closes the race where a window is maximized at a later,
        // arbitrary moment — Windows may leave it at a stale rect that overflows
        // behind the toolbar. The `window_matches_work_area` guard makes this a
        // no-op when the window is already correctly snapped, so it never causes
        // flicker and only fires when a real overflow exists.
        {
            // Prod-grade maximize re-snap: when a window FINISHES a move/resize and
            // lands maximized, make sure it occupies its monitor's CURRENT work area
            // (which an AppBar like `@seelen/fancy-toolbar` reserved). The shared
            // `snap_maximized_to_work_area` re-snaps WITHOUT unhiding (avoids the
            // Chromium grey-frame) and the inner guard skips already-correct windows
            // (no flicker). This closes the race where a window is maximized after
            // the AppBar registered.
            if matches!(
                event,
                WinEvent::SystemMoveSizeEnd
                    | WinEvent::SystemMinimizeEnd
                    | WinEvent::SystemForeground
                    | WinEvent::SynDebouncedRectChange
            ) && origin.is_maximized()
                && !origin.is_fullscreen()
            {
                use windows::Win32::Foundation::HWND;
                let hwnd = HWND(origin.address() as _);
                let mon = crate::windows_api::WindowsApi::monitor_from_window(hwnd);
                let _ = crate::windows_api::WindowsApi::snap_maximized_to_work_area(hwnd, mon);
            }
        }

        // TODO: optimize this, update independent fields instead of the whole struct
        {
            let shoup_update_focused = matches!(
                event,
                WinEvent::SystemForeground
                    | WinEvent::SynThrottledForegroundRectChange
                    | WinEvent::ObjectNameChange
                    | WinEvent::SystemMoveSizeStart
                    | WinEvent::SystemMoveSizeEnd
            );

            if shoup_update_focused && origin.is_focused() {
                let focused = origin.as_focused_app_information();
                if event == WinEvent::SystemForeground {
                    enqueue_focus_recency(&origin, &focused);
                }
                emit_to_webviews(SeelenEvent::GlobalFocusChanged, focused);
            }
        }
    }
}

fn enqueue_focus_recency(origin: &Window, focused: &seelen_core::system_state::FocusedApp) {
    struct FocusRecencyEvent {
        exe: Option<String>,
        umid: Option<String>,
        name: Option<String>,
    }

    if origin.address() == 0 || origin.is_desktop() {
        return;
    }

    let exe = focused
        .exe
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty());
    let umid = focused
        .umid
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if exe.is_none() && umid.is_none() {
        return;
    }
    if exe
        .as_deref()
        .is_some_and(|p| p.to_ascii_lowercase().ends_with("nai-os.exe"))
    {
        return;
    }
    if umid.is_none()
        && exe
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().ends_with("\\applicationframehost.exe"))
    {
        return;
    }

    let dedupe_key = (
        exe.as_deref().map(str::to_ascii_lowercase),
        umid.as_deref().map(str::to_ascii_lowercase),
    );

    static LAST_SEEN: std::sync::OnceLock<
        parking_lot::Mutex<Option<(Option<String>, Option<String>)>>,
    > = std::sync::OnceLock::new();
    let last_seen = LAST_SEEN.get_or_init(|| parking_lot::Mutex::new(None));
    {
        let mut guard = last_seen.lock();
        if guard.as_ref() == Some(&dedupe_key) {
            return;
        }
        *guard = Some(dedupe_key);
    }

    static TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<FocusRecencyEvent>> =
        std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<FocusRecencyEvent>(16);
        spawn_named_thread("NaiFocusRecencyWorker", move || {
            const MIN_WRITE_INTERVAL: Duration = Duration::from_millis(300);
            let mut last_write: Option<std::time::Instant> = None;
            while let Ok(item) = rx.recv() {
                if let Some(prev) = last_write {
                    let elapsed = prev.elapsed();
                    if elapsed < MIN_WRITE_INTERVAL {
                        std::thread::sleep(MIN_WRITE_INTERVAL - elapsed);
                    }
                }
                let _ = crate::bridge::extension_registry::NaiExtensionRegistry::instance()
                    .call_port_raw(
                        crate::bridge::extension_registry::ExtensionPortKind::Workspace,
                        "workspace.record_native_launch",
                        serde_json::json!({
                            "path": item.exe,
                            "umid": item.umid,
                            "label": item.name,
                            "source": "external",
                        }),
                    );
                last_write = Some(std::time::Instant::now());
            }
        });
        tx
    });

    let name = (!focused.name.trim().is_empty()).then(|| focused.name.clone());
    let _ = tx.try_send(FocusRecencyEvent { exe, umid, name });
}

pub fn register_win_hook() -> Result<()> {
    log::trace!("Registering Windows and Virtual Desktop Hooks");
    init_zombie_window_killer();
    HookManager::start();

    let eid = HookManager::subscribe(|(event, origin)| match event {
        WinEvent::SystemMoveSizeStart => {
            origin.set_dragging(true);
        }
        WinEvent::SystemMoveSizeEnd => {
            origin.set_dragging(false);
        }
        _ => (),
    });
    HookManager::set_event_handler_priority(&eid, 3);

    // todo move this to input/mouse/keyboard module
    spawn_named_thread("MouseEventHook", || {
        let mut last_pos = seelen_core::Point::default();
        let sleep_time = Duration::from_millis(100); // 10fps
        loop {
            // Pause when session is not interactive to reduce CPU usage
            if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }

            if let Ok(pos) = Mouse::get_cursor_pos()
                && last_pos != pos
            {
                emit_to_webviews(SeelenEvent::GlobalMouseMove, &[pos.x, pos.y]);
                last_pos = pos;
            }
            std::thread::sleep(sleep_time);
        }
    });

    Ok(())
}

pub fn init_zombie_window_killer() {
    let existing_windows = Arc::new(RwLock::new(HashSet::new()));

    let dict = existing_windows.clone();
    HookManager::subscribe(move |(event, origin)| match event {
        WinEvent::ObjectCreate => {
            dict.write().insert(origin.address());
        }
        WinEvent::ObjectDestroy => {
            dict.write().remove(&origin.address());
        }
        _ => {}
    });

    // Spawns a task that periodically checks for "zombie windows" - windows
    // that have been destroyed (e.g., through task kill or abnormal termination) but didn't
    // properly emit the ObjectDestroy event. This thread detects such windows
    // and emits the missing destruction events to ensure proper cleanup.
    spawn_named_thread("Zombie Window Exterminator", move || {
        WindowEnumerator::new()
            .for_each_and_descendants(|window| {
                existing_windows.write().insert(window.address());
            })
            .log_error();

        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));

            // Pause when session is not interactive to reduce CPU usage
            if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                continue;
            }

            let dead: Vec<isize> = {
                let guard = existing_windows.read();
                guard
                    .iter()
                    .copied()
                    .filter(|&addr| !Window::from(addr).is_window())
                    .collect()
            };

            // Guard: when an unusually large set of windows died together (e.g.
            // a widget/webview teardown left many handles that never emitted
            // ObjectDestroy), reaping them ALL in one tight synchronous loop
            // floods the hook event bus and stalls the UI subscribers (Dock
            // layout, apps list, taskbar) — the reported "mouse unresponsive /
            // can't click anything" freeze. Throttle the burst: reap at most a
            // bounded few per sweep and let the next 1s sweep continue draining
            // the remainder. Removed handles are dropped from the set immediately
            // so a reaped window is never double-processed; un-reaped survivors
            // are revalidated next sweep (they are already dead, so the cost is
            // a cheap `is_window()` per second).
            for addr in dead.iter().copied().take(REAP_BATCH_PER_SWEEP) {
                if !existing_windows.write().remove(&addr) {
                    continue;
                }
                let window = Window::from(addr);
                log::trace!("Reaping window: {:0x}", window.address());
                HookManager::send((WinEvent::ObjectDestroy, window));
            }
        }
    });
}

/// Maximum number of zombie windows the reaper may emit in ONE sweep. Anything
/// beyond this is drained by subsequent 1s sweeps, so an accumulated teardown
/// burst can never saturate the hook event bus / stall the UI in a single
/// synchronous pass. 32 keeps the zombies cleared in a few seconds even for a
/// large dead set while bounding worst-case per-second event pressure.
const REAP_BATCH_PER_SWEEP: usize = 32;
