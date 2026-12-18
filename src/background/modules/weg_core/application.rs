use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        LazyLock, Mutex, Once,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use seelen_core::{
    state::SeelenWegSettings,
    system_state::{
        AutomationMetrics, LatencyStats, PreviewLatency, RuntimeWindowState, TraceFrame,
        UserAppWindow, WindowActionResult, WindowEntry,
    },
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{Result, ResultLogExt},
    modules::{
        apps::application::USER_APPS_MANAGER,
        weg_core::identity::{self, LogicalWindowIdentity, identity_for},
    },
    state::application::FULL_STATE,
    utils::constants::SEELEN_COMMON,
    windows_api::{WindowsApi, window::Window},
};

/// Bounded flight-recorder ring buffer capacity.
const FLIGHT_RECORDER_CAPACITY: usize = 200;
/// Bounded latency sample window.
const LATENCY_SAMPLE_WINDOW: usize = 400;

// ============================ persistent state ============================

/// One persisted browser window slot: a stable logical name plus the
/// geometry/monitor fingerprint used for deterministic reclamation.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SlotRecord {
    pub name: String,
    pub fingerprint: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WegPersistedState {
    /// manual drag order per application key: list of logical local ids
    pub orders: HashMap<String, Vec<String>>,
    /// short user aliases keyed by full logical identity `app:local`
    pub aliases: HashMap<String, String>,
    /// preferred monitor device name per logical identity
    pub monitor_affinity: HashMap<String, String>,
    /// persistent window slot table per application key (browser identity)
    pub slots: HashMap<String, Vec<SlotRecord>>,
    /// global persistent spatial order used by the Task Switcher, keyed by
    /// full logical identity; destroyed ids stay as tombstones so recreated
    /// windows recover their old slot
    pub switcher_order: Vec<String>,
}

fn state_path() -> PathBuf {
    SEELEN_COMMON.app_data_dir().join("weg_state.json")
}

fn load_persisted() -> WegPersistedState {
    let path = state_path();
    if !path.exists() {
        return WegPersistedState::default();
    }
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

static PERSISTED: LazyLock<Mutex<WegPersistedState>> =
    LazyLock::new(|| Mutex::new(load_persisted()));

/// `save_persisted` used to write JSON synchronously on the caller thread
/// (IPC threads during window events). Under event storms that put
/// serialization + disk I/O on the hot path. Writes are now coalesced: at
/// most one write-through per second, everything else lands in the pending
/// slot drained by a dedicated flusher thread.
const PERSIST_DEBOUNCE_MS: u64 = 1000;

static LAST_PERSIST_MS: AtomicU64 = AtomicU64::new(0);
static PENDING_PERSIST: LazyLock<Mutex<Option<WegPersistedState>>> =
    LazyLock::new(|| Mutex::new(None));

fn write_persisted(state: &WegPersistedState) {
    let path = state_path();
    match serde_json::to_string_pretty(state) {
        Ok(json) => {
            std::fs::write(&path, json).log_error();
        }
        Err(err) => log::error!("Failed to serialize weg state: {err}"),
    }
}

fn persist_flusher() {
    static SPAWNED: Once = Once::new();
    SPAWNED.call_once(|| {
        let _ = WAKE.clone(); // force the lazy flusher thread to start
    });
}

/// Event-driven wake channel for the state flusher. `save_persisted` sends a
/// signal whenever it coalesces a pending write; the flusher blocks on this
/// channel instead of polling on a timer.
///
/// Bounded latest-state signaling (P0 invariant): the channel carries no data
/// (the state itself lives in the `PENDING_PERSIST` slot), so at most one
/// signal per save is ever needed. `try_send` drops the signal when the
/// flusher is already awake — the flusher re-checks the slot after every wake,
/// so a dropped signal cannot lose a pending write.
static WAKE: LazyLock<crossbeam_channel::Sender<()>> = LazyLock::new(|| {
    let (tx, rx) = crossbeam_channel::bounded::<()>(1);
    std::thread::Builder::new()
        .name("weg-state-flusher".into())
        .spawn(move || {
            loop {
                // Block on the signal instead of polling every 250 ms. The debounce
                // lives in `save_persisted`; the flusher only drains the latest
                // pending state when a save signals it.
                if rx.recv().is_err() {
                    return; // sender dropped — shut down
                }
                // Coalesce any signals that arrived while waking.
                while rx.try_recv().is_ok() {}
                let pending = PENDING_PERSIST
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(state) = pending {
                    write_persisted(&state);
                }
            }
        })
        .log_error();
    tx
});

fn save_persisted(state: &WegPersistedState) {
    persist_flusher();
    let now = now_millis();
    loop {
        let last = LAST_PERSIST_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) < PERSIST_DEBOUNCE_MS {
            // coalesce: keep only the latest state for the flusher
            *PENDING_PERSIST.lock().unwrap_or_else(|e| e.into_inner()) = Some(state.clone());
            // Wake the flusher (event-driven, bounded: capacity-1 channel,
            // best-effort signal — the flusher re-checks the slot on wake).
            let _ = WAKE.try_send(());
            return;
        }
        if LAST_PERSIST_MS
            .compare_exchange_weak(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            write_persisted(state);
            return;
        }
    }
}

/// Append newly created slot records to the persisted slot table.
pub fn save_slots(new_records: Vec<(String, SlotRecord)>) {
    if new_records.is_empty() {
        return;
    }
    let mut state = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (app, record) in new_records {
        let list = state.slots.entry(app).or_default();
        if !list.iter().any(|r| r.name == record.name) {
            list.push(record);
        }
    }
    save_persisted(&state);
}

/// Resolve the alias for a full logical identity, if defined.
#[allow(dead_code)]
pub fn alias_of(identity: &str) -> Option<String> {
    PERSISTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .aliases
        .get(identity)
        .cloned()
}

// ============================ latency metrics ============================

#[derive(Debug, Default)]
struct Ring {
    samples: VecDeque<u64>,
}

impl Ring {
    fn push(&mut self, value_us: u64) {
        if self.samples.len() == LATENCY_SAMPLE_WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(value_us);
    }

    fn stats(&self) -> LatencyStats {
        if self.samples.is_empty() {
            return LatencyStats::default();
        }
        let mut v: Vec<u64> = self.samples.iter().copied().collect();
        v.sort_unstable();
        let n = v.len();
        let at = |q: f64| -> f64 {
            let idx = ((n as f64 - 1.0) * q).ceil() as usize;
            v[idx.min(n - 1)] as f64
        };
        LatencyStats {
            samples: n,
            p50: at(0.50),
            p95: at(0.95),
            p99: at(0.99),
            max: *v.last().unwrap() as f64,
        }
    }
}

#[derive(Debug, Default)]
struct Metrics {
    metadata: Ring,
    layout: Ring,
    thumbnail: Ring,
    first_paint: Ring,
    cache_hits: usize,
    cache_misses: usize,
    action: Ring,
}

static METRICS: LazyLock<Mutex<Metrics>> = LazyLock::new(|| Mutex::new(Metrics::default()));

pub fn report_preview_latency(latency: &PreviewLatency) {
    let mut metrics = METRICS.lock().unwrap_or_else(|e| e.into_inner());
    metrics.metadata.push(latency.metadata_ready_us);
    metrics.layout.push(latency.layout_ready_us);
    metrics.thumbnail.push(latency.thumbnail_ready_us);
    metrics.first_paint.push(latency.first_paint_us);
    if latency.cache_hit {
        metrics.cache_hits += 1;
    } else {
        metrics.cache_misses += 1;
    }
}

pub fn automation_metrics() -> AutomationMetrics {
    let metrics = METRICS.lock().unwrap_or_else(|e| e.into_inner());
    AutomationMetrics {
        metadata_ready: metrics.metadata.stats(),
        layout_ready: metrics.layout.stats(),
        thumbnail_ready: metrics.thumbnail.stats(),
        first_paint: metrics.first_paint.stats(),
        cache_hits: metrics.cache_hits,
        cache_misses: metrics.cache_misses,
        action: metrics.action.stats(),
    }
}

fn record_action_latency(us: u64) {
    let mut metrics = METRICS.lock().unwrap_or_else(|e| e.into_inner());
    metrics.action.push(us);
}

// ============================ flight recorder ============================

static FLIGHT_RECORDER: LazyLock<Mutex<VecDeque<TraceFrame>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(FLIGHT_RECORDER_CAPACITY)));

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn record_trace(frame: TraceFrame) {
    if !FULL_STATE
        .load()
        .settings
        .by_widget
        .weg
        .automation
        .flight_recorder
    {
        return;
    }
    let mut rec = FLIGHT_RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    if rec.len() == FLIGHT_RECORDER_CAPACITY {
        rec.pop_front();
    }
    rec.push_back(frame);
}

pub fn get_trace() -> Vec<TraceFrame> {
    FLIGHT_RECORDER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

// ============================ window registry ============================

fn runtime_id(hwnd: isize) -> String {
    format!("{hwnd:x}")
}

fn state_of(win: &Window) -> RuntimeWindowState {
    if win.is_minimized() {
        RuntimeWindowState::Minimized
    } else if win.is_maximized() {
        RuntimeWindowState::Maximized
    } else if win.is_fullscreen() {
        RuntimeWindowState::Fullscreen
    } else {
        RuntimeWindowState::Normal
    }
}

fn make_entry(win: &UserAppWindow, window: &Window, ident: &LogicalWindowIdentity) -> WindowEntry {
    WindowEntry {
        runtime_window_id: runtime_id(win.hwnd),
        hwnd: win.hwnd,
        title: win.title.clone(),
        display_title: ident.display_title.clone(),
        application: ident.application.clone(),
        logical_identity: ident.logical_identity(),
        alias: ident.alias.clone(),
        state: state_of(window),
        monitor: win.monitor.clone(),
        is_focused: window.is_focused(),
        last_foreground_at: win.last_foreground_at,
        is_pip: win.is_pip,
        tab_name: win.tab_name.clone(),
    }
}

/// Full snapshot of the managed windows with stable identities, ordered inside
/// each application group by the configured ordering strategy.
pub fn window_entries() -> Vec<WindowEntry> {
    let settings = FULL_STATE.load();
    let weg: &SeelenWegSettings = &settings.settings.by_widget.weg;
    let entries: Vec<UserAppWindow> = USER_APPS_MANAGER.interactable_windows.to_vec();

    let mut persisted = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();

    let mut ordered_keys: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<WindowEntry>> = HashMap::new();
    let mut new_slots: Vec<(String, SlotRecord)> = Vec::new();

    for win in entries {
        let window = Window::from(win.hwnd);
        if identity::provider_for(&win) == identity::IdentityProvider::Edge {
            // Materialize the browser slot once per snapshot against a working
            // table so simultaneous new windows never reuse a number.
            let fingerprint = identity::slot_fingerprint(&win);
            let app = identity::application_key_for(&win);
            let table = persisted.slots.entry(app.clone()).or_default();
            let matched = table.iter().find(|r| r.fingerprint == fingerprint).cloned();
            let record = match matched {
                Some(record) => record,
                None => {
                    let mut used: Vec<u32> = table
                        .iter()
                        .filter_map(|r| r.name.strip_prefix("window-")?.parse::<u32>().ok())
                        .collect();
                    used.sort_unstable();
                    let mut next = 1u32;
                    for n in &used {
                        if *n == next {
                            next += 1;
                        }
                    }
                    let record = SlotRecord {
                        name: format!("window-{next}"),
                        fingerprint,
                    };
                    table.push(record.clone());
                    new_slots.push((app.clone(), record.clone()));
                    record
                }
            };
            let _ = &record; // slot is now present in the working table
        }
        let ident: LogicalWindowIdentity = identity_for(&win, &persisted);
        let entry = make_entry(&win, &window, &ident);
        if !groups.contains_key(&ident.application) {
            ordered_keys.push(ident.application.clone());
        }
        groups
            .entry(ident.application.clone())
            .or_default()
            .push(entry);
    }

    let strategy = &weg.preview.ordering;
    for key in &ordered_keys {
        let Some(group) = groups.get_mut(key) else {
            continue;
        };
        match strategy {
            seelen_core::state::PreviewOrderingStrategy::Manual => {
                apply_manual_order(key, group, &persisted);
            }
            seelen_core::state::PreviewOrderingStrategy::Hybrid => {
                // documented semantics: persisted manual order first, windows not
                // in the manual order appended by most-recently-used
                let known = apply_manual_order(key, group, &persisted);
                if group.len() > known {
                    let mut tail = group.split_off(known);
                    tail.sort_by_key(|a| std::cmp::Reverse(a.last_foreground_at));
                    group.extend(tail);
                }
            }
            seelen_core::state::PreviewOrderingStrategy::Stable => {}
            seelen_core::state::PreviewOrderingStrategy::Mru => {
                group.sort_by_key(|a| std::cmp::Reverse(a.last_foreground_at));
            }
            seelen_core::state::PreviewOrderingStrategy::Alphabetical => {
                group.sort_by(|a, b| a.display_title.cmp(&b.display_title));
            }
            seelen_core::state::PreviewOrderingStrategy::ApplicationDefined => {
                group.sort_by_key(|e| e.hwnd);
            }
        }
    }

    let mut result = Vec::new();
    let mut emitted = HashSet::new();
    for key in ordered_keys {
        for entry in groups.remove(&key).unwrap_or_default() {
            if emitted.insert(entry.hwnd) {
                result.push(entry);
            }
        }
    }
    save_slots(new_slots);
    result
}

/// Legacy order-storage keys produced by older frontend app-key logic, so
/// previously persisted manual orders keep resolving after normalization.
fn legacy_orders_lookup<'a>(key: &str, state: &'a WegPersistedState) -> Option<&'a Vec<String>> {
    if let Some(saved) = state.orders.get(key) {
        return Some(saved);
    }
    const LEGACY: &[(&str, &[&str])] = &[
        ("code", &["microsoft.visualstudiocode", "code"]),
        (
            "vscode-insiders",
            &["microsoft.visualstudiocode.insiders", "code - insiders"],
        ),
        (
            "edge-stable",
            &["msedge", "microsoft.edge", "microsoft.edge.stable"],
        ),
        ("edge-beta", &["msedge-beta", "microsoft.edge.beta"]),
        ("edge-dev", &["msedge-dev", "microsoft.edge.dev"]),
        ("edge-canary", &["msedge-canary", "microsoft.edge.canary"]),
        ("wt", &["microsoft.windowsterminal"]),
        ("wt-canary", &["microsoft.windowsterminal.canary"]),
    ];
    let candidates = LEGACY.iter().find(|(k, _)| *k == key)?.1;
    candidates
        .iter()
        .find_map(|legacy| state.orders.get(*legacy))
}

/// Apply the persisted manual order for `key`; returns how many group entries
/// matched the saved order (the known prefix). Unknown windows stay appended
/// after the known ones in their original order, so callers can re-sort that
/// tail (e.g. Hybrid appends it by MRU).
fn apply_manual_order(key: &str, group: &mut Vec<WindowEntry>, state: &WegPersistedState) -> usize {
    let Some(saved) = legacy_orders_lookup(key, state) else {
        return 0;
    };
    let mut known = 0usize;
    let mut indexed: Vec<(usize, WindowEntry)> = Vec::with_capacity(group.len());
    for e in group.drain(..) {
        let local = e
            .logical_identity
            .rsplit_once(':')
            .map(|(_, l)| l.to_string())
            .unwrap_or_default();
        // aliased identities are stored by alias too
        let pos = saved
            .iter()
            .position(|id| *id == local || e.alias.as_deref() == Some(id.as_str()))
            .inspect(|_p| {
                known += 1;
            })
            .unwrap_or(saved.len() + indexed.len());
        indexed.push((pos, e));
    }
    indexed.sort_by_key(|(pos, _)| *pos);
    group.extend(indexed.into_iter().map(|(_, e)| e));
    known
}

/// Tombstones older than this are dropped when rebuilding the global order.
const SWITCHER_TOMBSTONE_CAP: usize = 200;

/// Globally persistent Task Switcher order.
///
/// `window_entries()` is grouped per application; the switcher needs one flat
/// spatial order across all apps. The persisted list fixes the cross-group
/// interleaving (stored rank of each application's first known identity;
/// unknown groups append, destroyed ids stay as tombstones so recreated
/// windows recover their slot). Inside one group the freshest per-group
/// strategy order (manual/strategy from `window_entries`) wins, so recent
/// drags are never stale. The rebuilt list is persisted.
pub fn task_switcher_entries() -> Vec<WindowEntry> {
    let entries = window_entries();

    let mut state = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();

    // first appearance rank of every application key in the persisted order
    let mut group_rank: HashMap<&str, usize> = HashMap::with_capacity(state.switcher_order.len());
    let mut next_rank = 0usize;
    for id in &state.switcher_order {
        let app = id.split(':').next().unwrap_or(id.as_str());
        if !group_rank.contains_key(app) {
            group_rank.insert(app, next_rank);
            next_rank += 1;
        }
    }

    // (group rank, fresh index) keys; the fresh index keeps per-group order
    let mut keyed: Vec<(usize, usize, WindowEntry)> = Vec::with_capacity(entries.len());
    for (fresh, entry) in entries.into_iter().enumerate() {
        let app = entry
            .logical_identity
            .split(':')
            .next()
            .unwrap_or(entry.logical_identity.as_str());
        let group = group_rank.get(app).copied().unwrap_or_else(|| {
            let r = next_rank;
            next_rank += 1;
            r
        });
        keyed.push((group, fresh, entry));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let result: Vec<WindowEntry> = keyed.into_iter().map(|(_, _, e)| e).collect();

    // Rebuild: live ids in display order first, then retained tombstones.
    let mut rebuilt: Vec<String> = Vec::with_capacity(result.len());
    let mut live: HashSet<&str> = HashSet::with_capacity(result.len());
    for entry in &result {
        live.insert(entry.logical_identity.as_str());
        rebuilt.push(entry.logical_identity.clone());
    }
    for old in &state.switcher_order {
        if !live.contains(old.as_str()) {
            rebuilt.push(old.clone());
            if rebuilt.len() >= SWITCHER_TOMBSTONE_CAP {
                break;
            }
        }
    }

    if rebuilt != state.switcher_order {
        state.switcher_order = rebuilt;
        save_persisted(&state);
    }
    result
}

// ============================ resolution ============================

/// Resolve one identification string: runtime id, full logical identity,
/// alias or (case-insensitive) display/raw title.
pub fn resolve_window(identification: &str) -> Option<WindowEntry> {
    let id = identification.trim();
    if id.is_empty() {
        return None;
    }
    // Fast path: runtime ids are `{hwnd:x}` — resolve directly against the
    // HWND without rebuilding the full snapshot (per-window Win32 sweep).
    // Every card click / focus command goes through here.
    if let Ok(hwnd) = isize::from_str_radix(id, 16) {
        let window = Window::from(hwnd);
        if window.is_window() {
            let win = window.to_serializable();
            let persisted = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let ident = identity_for(&win, &persisted);
            return Some(make_entry(&win, &window, &ident));
        }
    }
    window_entries().into_iter().find(|e| {
        e.runtime_window_id == id
            || e.logical_identity == id
            || e.alias.as_deref() == Some(id)
            || e.display_title.eq_ignore_ascii_case(id)
            || e.title.eq_ignore_ascii_case(id)
    })
}

pub fn find_windows(query: &str) -> Vec<WindowEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return window_entries();
    }
    window_entries()
        .into_iter()
        .filter(|e| {
            e.logical_identity.to_lowercase().contains(&q)
                || e.display_title.to_lowercase().contains(&q)
                || e.title.to_lowercase().contains(&q)
                || e.alias
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&q))
        })
        .collect()
}

pub fn get_window(identification: &str) -> Option<WindowEntry> {
    resolve_window(identification)
}

pub fn get_recent_windows(limit: u32) -> Vec<WindowEntry> {
    let mut entries = window_entries();
    entries.sort_by_key(|a| std::cmp::Reverse(a.last_foreground_at));
    entries.truncate(limit as usize);
    entries
}

pub fn get_window_order(app: &str) -> Vec<String> {
    PERSISTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .orders
        .get(app)
        .cloned()
        .unwrap_or_default()
}

pub fn set_window_order(app: &str, identities: &[String]) {
    let mut state = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    state.orders.insert(app.to_string(), identities.to_vec());
    save_persisted(&state);
}

pub fn set_window_alias(alias: &str, identity: &str) {
    let mut state = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    state
        .aliases
        .insert(identity.to_string(), alias.to_string());
    save_persisted(&state);
}

// ============================ native actions ============================

fn make_action(
    entry: &WindowEntry,
    previous: RuntimeWindowState,
    window: &Window,
    success: bool,
    start: Instant,
) -> WindowActionResult {
    let resulting = if success { state_of(window) } else { previous };
    let latency_us = start.elapsed().as_micros() as u64;
    record_action_latency(latency_us);
    WindowActionResult {
        window_id: entry.runtime_window_id.clone(),
        hwnd: entry.hwnd,
        application: entry.application.clone(),
        identity: entry.logical_identity.clone(),
        previous_state: previous,
        resulting_state: resulting,
        success,
        latency_us,
    }
}

fn trace_frame(
    source: &str,
    command: &str,
    entry: &WindowEntry,
    success: bool,
    start: Instant,
) -> TraceFrame {
    TraceFrame {
        at_ms: now_millis(),
        source: source.to_string(),
        command: command.to_string(),
        logical_identity: Some(entry.logical_identity.clone()),
        runtime_window_id: Some(entry.runtime_window_id.clone()),
        hwnd: Some(entry.hwnd),
        success,
        latency_us: start.elapsed().as_micros() as u64,
    }
}

pub fn focus_window(identification: &str, source: &str) -> Result<WindowActionResult> {
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);
    let mut success = true;
    if window.is_minimized() {
        success &= window.unminimize().is_ok();
    }
    success &= window.focus().is_ok();
    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(source, "focus", &entry, success, start));
    Ok(result)
}

pub fn maximize_window(identification: &str, source: &str) -> Result<WindowActionResult> {
    use windows::Win32::UI::WindowsAndMessaging::{SW_MAXIMIZE, SW_RESTORE};
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);
    let mut success = true;
    if window.is_minimized() {
        success &= window.unminimize().is_ok();
    } else if window.is_maximized() {
        success &= window.show_window_async(SW_RESTORE).is_ok();
    } else {
        success &= window.show_window_async(SW_MAXIMIZE).is_ok();
    }
    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(source, "maximize", &entry, success, start));
    Ok(result)
}

pub fn restore_window(identification: &str, source: &str) -> Result<WindowActionResult> {
    use windows::Win32::UI::WindowsAndMessaging::SW_RESTORE;
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);
    let success = window.show_window_async(SW_RESTORE).is_ok();
    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(source, "restore", &entry, success, start));
    Ok(result)
}

pub fn minimize_window(identification: &str, source: &str) -> Result<WindowActionResult> {
    use windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE;
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);
    let success = window.show_window_async(SW_MINIMIZE).is_ok();
    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(source, "minimize", &entry, success, start));
    Ok(result)
}

pub fn close_window(identification: &str, source: &str) -> Result<WindowActionResult> {
    use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);
    // Route through the elevated-aware helper so elevated windows (e.g. a "Run
    // as admin" instance) can actually be closed from the dock; posting WM_CLOSE
    // directly from an unelevated process is blocked by UIPI.
    let success = window.post_message(WM_CLOSE, 0, 0).is_ok();
    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(source, "close", &entry, success, start));
    Ok(result)
}

/// Atomic focus + maximize: resolve the HWND once and run the correct Win32
/// sequence for the observed state.
pub fn focus_and_maximize_window(identification: &str, source: &str) -> Result<WindowActionResult> {
    use windows::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE;
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);

    let mut success = true;
    if previous == RuntimeWindowState::Minimized {
        success &= window.unminimize().is_ok();
    }
    success &= window.focus().is_ok();
    success &= window.show_window_async(SW_MAXIMIZE).is_ok();

    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(
        source,
        "focus_and_maximize",
        &entry,
        success,
        start,
    ));
    Ok(result)
}

pub fn move_window_to_monitor(
    identification: &str,
    monitor_index: u32,
    source: &str,
) -> Result<WindowActionResult> {
    use crate::windows_api::MonitorEnumerator;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER;
    let start = Instant::now();
    let entry = resolve_window(identification).ok_or("Window not found")?;
    let previous = entry.state;
    let window = Window::from(entry.hwnd);

    let monitors = MonitorEnumerator::enumerate_win32()?;
    let Some(monitor) = monitors.into_iter().nth(monitor_index as usize) else {
        return Err("Invalid monitor index".into());
    };
    let rect = monitor.rect()?;
    let win_rect = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    let success = WindowsApi::set_position(window.hwnd(), None, &win_rect, SWP_NOZORDER).is_ok();

    if let Ok(id) = monitor.stable_id() {
        let mut state = PERSISTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        state
            .monitor_affinity
            .insert(entry.logical_identity.clone(), id.0);
        save_persisted(&state);
    }

    let result = make_action(&entry, previous, &window, success, start);
    record_trace(trace_frame(
        source,
        "move_to_monitor",
        &entry,
        success,
        start,
    ));
    Ok(result)
}

/// A Dock click is bound to its owning monitor, never an arbitrary cursor
/// snapshot. Use the cached stable monitor ID -> physical geometry mapping, so
/// the hot path does not repeat WinRT target enumeration.
pub fn is_hwnd_on_monitor(hwnd: isize, monitor_id: &seelen_core::system_state::MonitorId) -> bool {
    let target = crate::modules::monitors::MonitorManager::instance()
        .get_cached_data()
        .into_iter()
        .find(|m| &m.id == monitor_id);
    let Some(target) = target else { return false };
    let Ok(source) = Window::from(hwnd).monitor().rect() else { return false };
    source.left == target.rect.left
        && source.top == target.rect.top
        && source.right == target.rect.right
        && source.bottom == target.rect.bottom
}

/// Pure physical-pixel translation for mixed-resolution/mixed-DPI displays.
/// Scales relative offset and size by `(target_scale / source_scale)` when both
/// scales are positive, then clamps cleanly into `work`.
fn compute_dock_transfer_rect(
    source: &seelen_core::rect::Rect,
    current: &seelen_core::rect::Rect,
    work: &windows::Win32::Foundation::RECT,
    source_scale: f32,
    target_scale: f32,
) -> windows::Win32::Foundation::RECT {
    let ratio = if source_scale > 0.0
        && target_scale > 0.0
        && source_scale.is_finite()
        && target_scale.is_finite()
    {
        (target_scale as f64) / (source_scale as f64)
    } else {
        1.0
    };
    let width = (((current.right - current.left).max(1) as f64) * ratio)
        .round()
        .max(1.0) as i32;
    let height = (((current.bottom - current.top).max(1) as f64) * ratio)
        .round()
        .max(1.0) as i32;
    let available_width = (work.right - work.left).max(1);
    let available_height = (work.bottom - work.top).max(1);
    let fit_width = width.min(available_width);
    let fit_height = height.min(available_height);
    let rel_x = (((current.left - source.left) as f64) * ratio).round() as i32;
    let rel_y = (((current.top - source.top) as f64) * ratio).round() as i32;
    let left = work.left + rel_x.clamp(0, available_width - fit_width);
    let top = work.top + rel_y.clamp(0, available_height - fit_height);
    windows::Win32::Foundation::RECT {
        left,
        top,
        right: left + fit_width,
        bottom: top + fit_height,
    }
}

/// Move one live, non-minimized app to the monitor containing the Dock that
/// issued the command. Preserve window size (DPI-scaled), restore/maximize state,
/// and the monitor's Shell AppBar work-area reservation. WM-managed windows are
/// re-registered into the target monitor's active workspace by the caller.
pub fn move_hwnd_to_monitor(
    hwnd: isize,
    monitor_id: &seelen_core::system_state::MonitorId,
) -> Result<bool> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_MAXIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SWP_NOACTIVATE,
        SWP_NOZORDER, SetWindowPlacement, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    };

    let target = crate::modules::monitors::MonitorManager::instance()
        .get_cached_data()
        .into_iter()
        .find(|m| &m.id == monitor_id)
        .ok_or("Dock monitor no longer connected")?;
    let window = Window::from(hwnd);
    if !window.is_window() || window.is_minimized() {
        return Ok(false);
    }
    let source_mon = window.monitor();
    let source = source_mon.rect()?;
    if source.left == target.rect.left
        && source.top == target.rect.top
        && source.right == target.rect.right
        && source.bottom == target.rect.bottom
    {
        return Ok(false);
    }

    let source_scale = source_mon.scale_factor().unwrap_or(1.0) as f32;
    let target_scale = target.scale_factor as f32;

    // Use the target *work area*, not the full monitor, for floating windows.
    // This respects native AppBars registered by Fancy Toolbar / Dock.
    let center = seelen_core::Point {
        x: target.rect.left + (target.rect.right - target.rect.left) / 2,
        y: target.rect.top + (target.rect.bottom - target.rect.top) / 2,
    };
    let display = crate::windows_api::monitor::Monitor::at_point(&center);
    let info = display.info()?;
    let work = info.monitorInfo.rcWork;

    let hwnd_win = HWND(hwnd as _);
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let has_placement = unsafe { GetWindowPlacement(hwnd_win, &mut placement).is_ok() };
    let restore_to_maximized = has_placement
        && ((placement.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0
            || placement.showCmd == SW_SHOWMAXIMIZED.0 as u32);
    let was_maximized = window.is_maximized() || restore_to_maximized;

    if was_maximized {
        let normal_rect = if has_placement
            && placement.rcNormalPosition.right > placement.rcNormalPosition.left
            && placement.rcNormalPosition.bottom > placement.rcNormalPosition.top
        {
            seelen_core::rect::Rect {
                left: placement.rcNormalPosition.left,
                top: placement.rcNormalPosition.top,
                right: placement.rcNormalPosition.right,
                bottom: placement.rcNormalPosition.bottom,
            }
        } else {
            window.outer_rect()?
        };
        let desired =
            compute_dock_transfer_rect(&source, &normal_rect, &work, source_scale, target_scale);

        let is_zoomed = WindowsApi::is_zoomed(hwnd_win);
        if is_zoomed && window.is_manageable_from_unelevated() && has_placement {
            // `WINDOWPLACEMENT.rcNormalPosition` uses workspace coordinates
            // (relative to `work.left, work.top`), not screen coordinates.
            placement.rcNormalPosition = windows::Win32::Foundation::RECT {
                left: desired.left - work.left,
                top: desired.top - work.top,
                right: desired.right - work.left,
                bottom: desired.bottom - work.top,
            };
            placement.showCmd = SW_SHOWMAXIMIZED.0 as u32;
            let _ = WindowsApi::set_system_transitions_disabled(hwnd_win, true);
            let _ = unsafe { SetWindowPlacement(hwnd_win, &placement) };
            let _ = WindowsApi::set_system_transitions_disabled(hwnd_win, false);

            if WindowsApi::monitor_from_window(hwnd_win) != display.handle() {
                window.show_window_async(SW_RESTORE)?;
                for _ in 0..12 {
                    if !WindowsApi::is_zoomed(hwnd_win) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
                window.set_position(&desired, SWP_NOZORDER | SWP_NOACTIVATE)?;
                window.show_window_async(SW_MAXIMIZE)?;
                for _ in 0..12 {
                    if WindowsApi::is_zoomed(hwnd_win) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
            }
            WindowsApi::snap_maximized_to_work_area(hwnd_win, display.handle());
        } else if is_zoomed {
            window.show_window_async(SW_RESTORE)?;
            for _ in 0..12 {
                if !WindowsApi::is_zoomed(hwnd_win) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(12));
            }
            window.set_position(&desired, SWP_NOZORDER | SWP_NOACTIVATE)?;
            window.show_window_async(SW_MAXIMIZE)?;
            for _ in 0..12 {
                if WindowsApi::is_zoomed(hwnd_win) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(12));
            }
            WindowsApi::snap_maximized_to_work_area(hwnd_win, display.handle());
        } else {
            // Borderless-maximized or WPF_RESTORETOMAXIMIZED: position inside target rcWork.
            window.set_position(&work, SWP_NOZORDER | SWP_NOACTIVATE)?;
            if restore_to_maximized {
                window.show_window_async(SW_MAXIMIZE)?;
                for _ in 0..12 {
                    if WindowsApi::is_zoomed(hwnd_win) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
                WindowsApi::snap_maximized_to_work_area(hwnd_win, display.handle());
            }
        }
    } else {
        let current = window.outer_rect()?;
        let width = current.right - current.left;
        let height = current.bottom - current.top;
        if width <= 0 || height <= 0 {
            return Ok(false);
        }
        let desired =
            compute_dock_transfer_rect(&source, &current, &work, source_scale, target_scale);
        window.set_position(&desired, SWP_NOZORDER | SWP_NOACTIVATE)?;
        // Re-apply once if WM_DPICHANGED during cross-monitor SetWindowPos adjusted
        // the window's position or size away from the target-DPI desired rect.
        if let Ok(actual) = window.outer_rect()
            && (actual.left != desired.left
                || actual.top != desired.top
                || actual.right != desired.right
                || actual.bottom != desired.bottom)
        {
            window.set_position(&desired, SWP_NOZORDER | SWP_NOACTIVATE)?;
        }
    }
    log::debug!("Dock moved HWND={hwnd:x} to monitor={monitor_id}, was_maximized={was_maximized}");
    Ok(true)
}

/// Legacy cursor-based placement for the Apps Launcher and other non-Dock
/// callers. Dock UI uses its immutable per-instance monitorId instead.
pub fn move_hwnd_to_cursor_monitor(hwnd: isize) -> bool {
    let Some(monitor) = cursor_monitor() else { return false };
    let Ok(id) = monitor.stable_id() else { return false };
    move_hwnd_to_monitor(hwnd, &id).unwrap_or(false)
}

/// Place a newly spawned main window on its issuing Dock's monitor. This runs
/// off the UI thread; process creation returns without waiting for the HWND.
/// Capturing pid at ShellExecuteExW time avoids matching unrelated windows.
pub fn move_pid_to_monitor(
    pid: u32,
    monitor_id: seelen_core::system_state::MonitorId,
    timeout: std::time::Duration,
) {
    use crate::windows_api::WindowEnumerator;
    use std::time::Instant;
    if pid == 0 { return; }
    let deadline = Instant::now() + timeout;
    loop {
        let mut found = None;
        let _ = WindowEnumerator::new().for_each(|win| {
            // Reject splash screens, transient tool windows and empty-title
            // launch intermediates. Only the first interactable main HWND wins.
            if found.is_none()
                && win.process().id() == pid
                && win.is_interactable_and_not_hidden()
                && !win.title().is_empty()
            {
                found = Some(win.address());
            }
        });
        if let Some(hwnd) = found {
            match move_hwnd_to_monitor(hwnd, &monitor_id) {
                Ok(_) => {
                    // A window may have been registered to the launcher's
                    // prior active workspace before first HWND placement.
                    // Reconcile it immediately instead of relying solely on
                    // a delayed WinEvent::SynDebouncedRectChange.
                    let vd = crate::virtual_desktops::SluWorkspacesManager2::instance();
                    if let Some(ws) = vd.monitors.get(&monitor_id, |m| m.active_workspace_id().clone()) {
                        if let Err(err) = vd.send_to(&Window::from(hwnd), &ws) {
                            log::warn!("Dock launched HWND={hwnd:x}: workspace placement failed: {err}");
                        }
                    }
                }
                Err(err) => log::warn!("Dock launched HWND={hwnd:x}: monitor placement failed: {err}"),
            }
            return;
        }
        if Instant::now() >= deadline {
            log::debug!("Dock launch pid={pid}: no visible main HWND before placement deadline");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Resolve the monitor holding the mouse pointer, falling back to the primary
/// monitor. Shared so Dock-launch placement and toggle-monitor both use the
/// same "where the user is" definition.
pub fn cursor_monitor() -> Option<crate::windows_api::monitor::Monitor> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pos = POINT::default();
    if unsafe { GetCursorPos(&mut pos) }.is_ok() {
        let m = crate::windows_api::monitor::Monitor::at_point(&seelen_core::Point {
            x: pos.x,
            y: pos.y,
        });
        if !m.is_primary() || monitors_count() <= 1 {
            return Some(m);
        }
    }
    Some(crate::windows_api::monitor::Monitor::primary())
}

/// Number of currently-connected monitors (Win32 enumeration).
fn monitors_count() -> usize {
    use crate::windows_api::MonitorEnumerator;
    MonitorEnumerator::enumerate_win32()
        .map(|v| v.len())
        .unwrap_or(1)
}

/// Resolve the monitor where `webview` actually lives, falling back to the
/// mouse pointer monitor when the window has no valid monitor handle.
pub fn monitor_id_for_webview(
    webview: &tauri::WebviewWindow,
) -> Option<seelen_core::system_state::MonitorId> {
    if let Ok(hwnd) = webview.hwnd() {
        let win = crate::windows_api::window::Window::from(hwnd.0 as isize);
        if win.is_window()
            && let Ok(id) = win.monitor().stable_id()
        {
            return Some(id);
        }
    }
    cursor_monitor().and_then(|m| m.stable_id().ok())
}

/// Extract a lowercase executable stem hint (without `.exe`/`.lnk`) from a path or command.
pub fn exe_stem_hint(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed.contains("://") {
        return None;
    }
    let file = std::path::Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())?
        .trim()
        .to_ascii_lowercase();
    if file.is_empty() || matches!(file.as_str(), "explorer" | "cmd" | "pwsh" | "powershell") {
        None
    } else {
        Some(file)
    }
}

fn is_relocatable_user_window(win: &crate::windows_api::window::Window, own_pid: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW;
    if !win.is_visible() || win.process().id() == own_pid {
        return false;
    }
    let ex = WindowsApi::get_ex_styles(win.hwnd());
    if ex.contains(WS_EX_TOOLWINDOW) {
        return false;
    }
    let class = win.class();
    if matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Tooltips_class32"
    ) {
        return false;
    }
    let Ok(rect) = WindowsApi::get_outer_window_rect(win.hwnd()) else {
        return false;
    };
    (rect.right - rect.left) >= 120 && (rect.bottom - rect.top) >= 80
}

/// Snapshot currently visible user top-level HWNDs right before spawning an app.
pub fn snapshot_visible_hwnds() -> std::collections::HashSet<isize> {
    use crate::windows_api::WindowEnumerator;
    let mut set = std::collections::HashSet::new();
    let own_pid = std::process::id();
    let _ = WindowEnumerator::new().for_each(|win| {
        if is_relocatable_user_window(&win, own_pid) {
            set.insert(win.address());
        }
    });
    set
}

/// Relocate `hwnd` onto `target_monitor` (updating workspace ownership,
/// preserving maximized/restored sizing across mixed-DPI monitors, and focusing).
pub fn relocate_window_to_monitor_now(
    hwnd: isize,
    target_monitor: &seelen_core::system_state::MonitorId,
) {
    let window = crate::windows_api::window::Window::from(hwnd);
    if !window.is_window() {
        return;
    }
    let _guard = (!is_hwnd_on_monitor(hwnd, target_monitor)).then(|| {
        crate::widgets::weg::handler::DockRelocationGuard::new(hwnd)
    });

    let desktops = crate::virtual_desktops::SluWorkspacesManager2::instance();
    if let Some(target_ws) = desktops
        .monitors
        .get(target_monitor, |m| m.active_workspace_id().clone())
        && window.workspace_id().as_ref() != Some(&target_ws)
    {
        let _ = desktops.send_to(&window, &target_ws);
    }

    let moved = move_hwnd_to_monitor(hwnd, target_monitor).unwrap_or(false);
    let managed = {
        crate::widgets::window_manager::state_v2::WM_STATE
            .lock()
            .is_managed(&window)
    };
    if moved && managed {
        crate::widgets::window_manager::state_v2::TwmState::send(
            crate::widgets::window_manager::state_v2::TwmStateEvent::Changed,
        );
    } else if moved && WindowsApi::is_zoomed(window.hwnd()) {
        if let Some(target) = crate::modules::monitors::MonitorManager::instance()
            .get_cached_data()
            .into_iter()
            .find(|m| &m.id == target_monitor)
        {
            let center = seelen_core::Point {
                x: target.rect.left + (target.rect.right - target.rect.left) / 2,
                y: target.rect.top + (target.rect.bottom - target.rect.top) / 2,
            };
            let display = crate::windows_api::monitor::Monitor::at_point(&center);
            WindowsApi::snap_maximized_to_work_area(window.hwnd(), display.handle());
        }
    }
    let _ = window.focus();
    std::thread::sleep(std::time::Duration::from_millis(250));
}

/// Relocate a newly launched (or newly raised single-instance) application window
/// onto `target_monitor` so apps launched from a secondary-monitor Launcher or
/// Dock open directly on that monitor instead of Windows' MRU/primary monitor.
pub fn spawn_monitor_relocation_for_launch(
    target_monitor: seelen_core::system_state::MonitorId,
    before_hwnds: std::collections::HashSet<isize>,
    hint_pid: Option<u32>,
    hint_exe_stem: Option<String>,
    timeout: std::time::Duration,
) {
    let _ = std::thread::Builder::new()
        .name("launch-monitor-placement".into())
        .spawn(move || {
            use crate::windows_api::WindowEnumerator;
            use std::time::{Duration, Instant};

            let own_pid = std::process::id();
            let started = Instant::now();
            let deadline = started + timeout;
            let pid_nonzero = hint_pid.filter(|p| *p != 0);

            loop {
                let mut by_pid: Option<isize> = None;
                let mut by_new_match: Option<isize> = None;
                let mut by_new_any: Option<isize> = None;

                let _ = WindowEnumerator::new().for_each(|win| {
                    if !is_relocatable_user_window(&win, own_pid) {
                        return;
                    }
                    let addr = win.address();
                    let title = win.title();

                    if pid_nonzero.is_some_and(|pid| win.process().id() == pid)
                        && (!title.is_empty() || by_pid.is_none())
                    {
                        by_pid = Some(addr);
                        return;
                    }

                    if !before_hwnds.contains(&addr) {
                        if let Some(ref stem) = hint_exe_stem {
                            let proc_name = win
                                .process()
                                .program_path()
                                .ok()
                                .and_then(|p| {
                                    p.file_stem()
                                        .and_then(|s| s.to_str())
                                        .map(|s| s.to_ascii_lowercase())
                                })
                                .unwrap_or_default();
                            if proc_name.contains(stem) || title.to_ascii_lowercase().contains(stem) {
                                by_new_match = Some(addr);
                                return;
                            }
                        }
                        if !title.is_empty() || by_new_any.is_none() {
                            by_new_any = Some(addr);
                        }
                    }
                });

                let mut chosen = by_pid.or(by_new_match).or(by_new_any);

                // Single-instance handoff (e.g. already-running browser/IDE opening a
                // window or raising an existing window right after click)
                if chosen.is_none()
                    && started.elapsed() >= Duration::from_millis(120)
                    && started.elapsed() <= Duration::from_millis(2500)
                    && let Some(ref stem) = hint_exe_stem
                {
                    let fg = WindowsApi::get_foreground_window();
                    if !fg.0.is_null() {
                        let addr = fg.0 as isize;
                        let win = crate::windows_api::window::Window::from(addr);
                        if is_relocatable_user_window(&win, own_pid)
                            && !is_hwnd_on_monitor(addr, &target_monitor)
                        {
                            let proc_name = win
                                .process()
                                .program_path()
                                .ok()
                                .and_then(|p| {
                                    p.file_stem()
                                        .and_then(|s| s.to_str())
                                        .map(|s| s.to_ascii_lowercase())
                                })
                                .unwrap_or_default();
                            let title = win.title().to_ascii_lowercase();
                            if proc_name.contains(stem) || title.contains(stem) {
                                chosen = Some(addr);
                            }
                        }
                    }
                }

                if let Some(hwnd) = chosen {
                    relocate_window_to_monitor_now(hwnd, &target_monitor);
                    return;
                }

                if Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
}

/// Move the main window of a freshly-launched process onto the monitor the
/// pointer is on. Used after an interactive app launch (e.g. NAI Browser from
/// the apps launcher) so Windows' MRU placement (which parks new windows on
/// the last-used monitor) is corrected toward the monitor the user is on.
///
/// The window may not exist yet right after `ShellExecuteExW`, so this polls
/// the top-level window set for the process's visible main window for up to
/// `timeout` before giving up (non-fatal).
pub fn move_pid_to_cursor_monitor(pid: u32, timeout: std::time::Duration) {
    let Some(target) = cursor_monitor().and_then(|m| m.stable_id().ok()) else {
        return;
    };
    spawn_monitor_relocation_for_launch(
        target,
        std::collections::HashSet::new(),
        Some(pid),
        None,
        timeout,
    );
}

// ============================ taskbar items ============================

pub fn get_taskbar_order() -> Vec<String> {
    let items = crate::state::application::WEG_ITEMS_MANAGER.get();
    items
        .left
        .iter()
        .chain(items.center.iter())
        .chain(items.right.iter())
        .map(|item| item.id().to_string())
        .collect()
}

#[cfg(test)]
mod dock_monitor_transfer_tests {
    use super::compute_dock_transfer_rect;
    use seelen_core::rect::Rect;
    use windows::Win32::Foundation::RECT;

    #[test]
    fn translates_without_resizing_and_respects_top_appbar() {
        let source = Rect { left: 0, top: 0, right: 1920, bottom: 1080 };
        let current = Rect { left: 100, top: 60, right: 900, bottom: 660 };
        let work = RECT { left: 1920, top: 32, right: 5760, bottom: 2160 };
        let moved = compute_dock_transfer_rect(&source, &current, &work, 1.0, 1.0);
        assert_eq!((moved.left, moved.top, moved.right, moved.bottom), (2020, 92, 2820, 692));
    }

    #[test]
    fn scales_offset_and_size_across_mixed_dpi_displays() {
        let source = Rect { left: 0, top: 0, right: 3840, bottom: 2160 };
        let current = Rect { left: 225, top: 225, right: 1125, bottom: 900 };
        let work = RECT { left: 3840, top: 0, right: 6400, bottom: 1440 };
        // 2.25 -> 2.0 (ratio = 8/9): 900x675 -> 800x600, offset (225,225) -> (200,200)
        let moved = compute_dock_transfer_rect(&source, &current, &work, 2.25, 2.0);
        assert_eq!((moved.left, moved.top, moved.right, moved.bottom), (4040, 200, 4840, 800));
    }

    #[test]
    fn clamps_oversized_window_into_target_work_area() {
        let source = Rect { left: 0, top: 0, right: 3840, bottom: 2160 };
        let current = Rect { left: 500, top: 200, right: 2500, bottom: 1400 };
        let work = RECT { left: -1920, top: 40, right: -640, bottom: 720 };
        let moved = compute_dock_transfer_rect(&source, &current, &work, 1.0, 1.0);
        assert_eq!((moved.left, moved.top, moved.right, moved.bottom), (-1920, 40, -640, 720));
    }
}
