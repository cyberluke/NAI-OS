//! Canonical NAI-Lattice log observer (`observability.log.v1`).
//!
//! Installs a `log::Log` observer over the WHOLE NAI OS process. Because every
//! layer already funnels through the Rust `log` crate — backend `log::info!`,
//! frontend widget `console.*` → `log_from_webview(..., location=webviewLabel)`
//! → `log::log!(target: location, ...)`, and Node sidecar stdout/stderr which the
//! supervisor pipes to `log::info!`/`warn!` — ONE observer here captures all of
//! them. Each record is enriched (level, component, traceId, caller) and batched
//! into the fabric host via `event.append_batch`, so the AI agent can query logs
//! without asking a human to open DevTools.
//!
//! Robustness:
//!   * A re-entrancy guard stops the fabric client's own error logs (which also
//!     go through `log::`) from recursing into the observer forever.
//!   * `emit` is non-blocking (bounded ring). A dedicated flusher thread (owned
//!     by `lattice_observability::NafSink`'s tokio runtime) drains to the host.
//!     A down host degrades (requeues/drops), never blocks the caller.

use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

/// Single-owner TRACE gate controlled reactively by NAI Lattice's
/// `/lattice/events` `policy` stream (`traceEnabled`). Off by default: no
/// sender may emit TRACE unless explicitly toggled ON in NAI Lattice.
static TRACE_ALLOWED: AtomicBool = AtomicBool::new(false);

pub fn is_trace_allowed() -> bool {
    TRACE_ALLOWED.load(Ordering::Acquire)
}

pub fn set_trace_allowed(allowed: bool) {
    TRACE_ALLOWED.store(allowed, Ordering::Release);
}

// Thread-scoped recursion guard: NEVER drop another thread's log simply
// because a different producer is concurrently logging.
std::thread_local! {
    static INGESTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CURRENT_TRACE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}
struct IngestGuard;
impl IngestGuard {
    fn enter() -> Option<Self> {
        INGESTING.try_with(|c| {
            if c.get() { None } else { c.set(true); Some(Self) }
        }).ok().flatten()
    }
}
impl Drop for IngestGuard {
    fn drop(&mut self) {
        let _ = INGESTING.try_with(|c| c.set(false));
    }
}
struct TraceGuard(Option<Option<String>>);
impl Drop for TraceGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            let _ = CURRENT_TRACE.try_with(|c| *c.borrow_mut() = previous);
        }
    }
}
/// Nested, panic-safe trace scope. Task/thread hops must propagate explicitly.
pub fn with_trace<T>(trace_id: &str, f: impl FnOnce() -> T) -> T {
    let previous = CURRENT_TRACE.try_with(|c| c.replace(Some(trace_id.to_owned()))).ok();
    let _guard = TraceGuard(previous);
    f()
}

/// Push ONE structured record into the canonical `observability.log.v1` stream,
/// bypassing the `log` crate (used by `npilot_lattice` so durable N-Pilot events
/// — turns, tool receipts, terminals — UNIFY with the log lines in one
/// searchable timeline instead of living only in the `npilot` namespace).
/// Non-blocking; safe to call from any thread. Best-effort: if the observer
/// isn't connected to the fabric yet, the record is enqueued (bounded) and
/// drained once the flusher connects.
pub fn emit_event(record: lattice_observability::LogRecord) {
    let Some(_guard) = IngestGuard::enter() else { return };
    emitter().emit(record);
}

/// Convenience: build a structured `observability.log.v1` record for a domain
/// event (`npilot.turn.submitted`, `tool.receipt`, `run.terminal`, hero...) so
/// callers don't re-destructure every time. `kind` is the event type, `message`
/// free text, and `extras` carries the full event payload.
pub fn event_record(
    kind: &str,
    level: lattice_observability::Level,
    component: &str,
    message: String,
    trace_id: Option<String>,
    extras: serde_json::Value,
) -> lattice_observability::LogRecord {
    let mut rec = lattice_observability::LogRecord::new(level, component, message);
    rec.trace_id = trace_id;
    extras
        .as_object()
        .map(|m| m.iter().for_each(|(k, v)| { rec.extras.insert(k.clone(), v.clone()); }));
    rec.extras.insert("event_type".to_string(), kind.into());
    rec
}

/// The `log::Log` observer. Routes every enabled record into the batched emitter.
pub struct LatticeLogObserver;

impl LatticeLogObserver {
    pub fn new() -> Self {
        Self
    }
}

impl log::Log for LatticeLogObserver {
    fn enabled(&self, _meta: &log::Metadata) -> bool {
        true // per-record level filter happens in `log`
    }

    fn log(&self, record: &log::Record) {
        let Some(_guard) = IngestGuard::enter() else { return };
        let level = lattice_observability::Level::from_u8(match record.level() {
            log::Level::Trace => 1,
            log::Level::Debug => 2,
            log::Level::Info => 3,
            log::Level::Warn => 4,
            log::Level::Error => 5,
        });
        // Start at INFO by default. TRACE is strictly gated by NAI Lattice's
        // authoritative policy (off unless explicitly toggled ON in Lattice).
        // Warn+ always capture even below the threshold.
        if level < current_threshold() && level < lattice_observability::Level::Warn {
            return;
        }
        let component = record.target().to_string(); // module | webview label | sidecar[pid]
        let trace_id = CURRENT_TRACE
            .try_with(|c| c.borrow().clone())
            .unwrap_or(None)
            .filter(|s| !s.is_empty());
        let mut rec = lattice_observability::LogRecord::new(level, &component, record.args().to_string());
        if let Some(t) = trace_id {
            rec.trace_id = Some(t);
        }
        if let (Some(f), Some(l)) = (record.file(), record.line()) {
            rec.caller = Some(format!("{}:{l}", f.replace('\\', "/")));
        }
        emitter().emit(rec);
    }

    fn flush(&self) {
        // Async wake request; log::flush cannot synchronously call the pipe.
        emitter().request_flush();
    }
}

/// Start connecting the NAI-Lattice observer to the fabric host IMMEDIATELY,
/// not lazily on the first INFO record. A quiet/DEBUG-only boot would otherwise
/// never wake the boot loop and the fabric stays empty with no visible reason.
/// Idempotent (`EmitterSlot` spawns the boot loop once) and cheap.
pub fn ensure_connected() {
    // Build a synthetic "boot" record so the first `emit` spawns the boot loop
    // right away, even before any INFO+ application record exists. The threshold
    // lets it through (Info >= default Info).
    emitter().emit(lattice_observability::LogRecord::new(
        lattice_observability::Level::Info,
        "nai-os.observability",
        "observer.booting: eagerly connecting NAI-Lattice fabric sink",
    ));
}

/// Authoritative threshold owned by NAI Lattice: INFO by default, TRACE only
/// when explicitly enabled via NAI Lattice's reactive observability policy.
fn current_threshold() -> lattice_observability::Level {
    if is_trace_allowed() {
        lattice_observability::Level::Trace
    } else {
        lattice_observability::Level::Info
    }
}

// ===========================================================================
// The emitter singleton (background flusher to the fabric host)
// ===========================================================================

struct EmitterSlot {
    inner: std::sync::Mutex<Option<Arc<lattice_observability::LogEmitter>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    pending_boot: std::sync::Mutex<std::collections::VecDeque<lattice_observability::LogRecord>>,
    dropped_before_boot: std::sync::atomic::AtomicU64,
    /// Host instance we are currently connected to (endpoint `instance_id`), so
    /// the health watchdog can detect a fabric host restart | instance change and
    /// transparently re-open the sink instead of silently holding a stale handle.
    connected_host: std::sync::Mutex<Option<String>>,
}

/// Canonical Lattice HTTP dashboard base URL from `endpoint.json`.
fn endpoint_http_base() -> Option<String> {
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)?;
    let ep = local.join("NAI").join("Lattice").join("v1").join("endpoint.json");
    let text = std::fs::read_to_string(ep).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("http_base_url")
        .or_else(|| json.get("dashboard_url"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let port = json.get("http_port").and_then(|v| v.as_u64())?;
            Some(format!("http://127.0.0.1:{port}"))
        })
}

/// Async reactive subscriber to NAI Lattice's authoritative `policy` SSE stream
/// + OS filesystem watcher on `endpoint.json` (zero polling).
fn spawn_reactive_policy_and_endpoint_watch(
    connect_stop: Arc<AtomicBool>,
    slot: &'static EmitterSlot,
) {
    let rt = obs_tokio_runtime();
    let stop_policy = connect_stop.clone();
    rt.spawn(async move {
        let client = reqwest::Client::builder().build().ok();
        let Some(client) = client else { return };
        let mut backoff_ms = 500u64;
        while !stop_policy.load(Ordering::Acquire) {
            let Some(base) = endpoint_http_base() else {
                tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                backoff_ms = (backoff_ms * 2).min(15_000);
                continue;
            };
            // Single initial policy read on connect, then reactive SSE stream.
            if let Ok(resp) = client
                .get(format!("{base}/lattice/api/observability/policy"))
                .timeout(std::time::Duration::from_secs(3))
                .send()
                .await
            {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(flag) = json.get("traceEnabled").and_then(|v| v.as_bool()) {
                        set_trace_allowed(flag);
                    }
                }
            }
            let Ok(mut resp) = client
                .get(format!("{base}/lattice/events"))
                .send()
                .await
            else {
                tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                backoff_ms = (backoff_ms * 2).min(15_000);
                continue;
            };
            backoff_ms = 500;
            let mut buf = String::new();
            let mut current_event = String::new();
            while !stop_policy.load(Ordering::Acquire) {
                match resp.chunk().await {
                    Ok(Some(bytes)) => {
                        buf.push_str(&String::from_utf8_lossy(&bytes));
                        while let Some(pos) = buf.find('\n') {
                            let line = buf[..pos].trim_end_matches('\r').to_string();
                            buf.drain(..=pos);
                            if line.is_empty() {
                                current_event.clear();
                            } else if let Some(ev) = line.strip_prefix("event:") {
                                current_event = ev.trim().to_string();
                            } else if let Some(data) = line.strip_prefix("data:") {
                                if current_event == "policy" {
                                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(data.trim()) {
                                        if let Some(flag) = json.get("traceEnabled").and_then(|v| v.as_bool()) {
                                            set_trace_allowed(flag);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            set_trace_allowed(false);
        }
    });

    // OS filesystem notification watch on Lattice `endpoint.json` (zero polling).
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
        let watch_dir = local.join("NAI").join("Lattice").join("v1");
        let _ = std::thread::Builder::new()
            .name("nai-obs-endpoint-watch".into())
            .spawn(move || {
                use notify_debouncer_full::notify::{EventKind, RecursiveMode, Watcher};
                let (tx, rx) = std::sync::mpsc::channel();
                let Ok(mut watcher) = notify_debouncer_full::notify::recommended_watcher(tx) else {
                    return;
                };
                if watcher.watch(&watch_dir, RecursiveMode::NonRecursive).is_err() {
                    return;
                }
                while !connect_stop.load(Ordering::Acquire) {
                    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                        Ok(Ok(ev)) => {
                            if matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_))
                                && ev.paths.iter().any(|p| p.file_name().is_some_and(|n| n == "endpoint.json"))
                            {
                                let cur = endpoint_host_key();
                                let connected = slot
                                    .connected_host
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone();
                                if cur.is_some() && connected.as_deref() != cur.as_deref() {
                                    log::warn!(
                                        "[obs] fabric host instance changed (was {connected:?}, now {cur:?}); swapping sink"
                                    );
                                    connect_stop.store(true, Ordering::Release);
                                    break;
                                }
                            }
                        }
                        Ok(Err(_)) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            });
    }
}
/// host-published canonical endpoint `instance_id` (+ pid as a tiebreaker).
/// A live host writes this atomically at startup, so a host restart changes it.
fn endpoint_host_key() -> Option<String> {
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)?;
    let ep = local.join("NAI").join("Lattice").join("v1").join("endpoint.json");
    let text = std::fs::read_to_string(ep).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let instance = json.get("instance_id").and_then(|v| v.as_str()).unwrap_or_default();
    let pid = json.get("pid").and_then(|v| v.as_u64()).unwrap_or(0);
    Some(format!("{instance}:{pid}"))
}

fn emitter() -> &'static EmitterSlot {
    static E: LazyLock<EmitterSlot> = LazyLock::new(|| EmitterSlot {
        inner: std::sync::Mutex::new(None),
        stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        pending_boot: std::sync::Mutex::new(std::collections::VecDeque::new()),
        dropped_before_boot: std::sync::atomic::AtomicU64::new(0),
        connected_host: std::sync::Mutex::new(None),
    });
    &E
}

impl EmitterSlot {
    fn emit(&self, rec: lattice_observability::LogRecord) {
        if let Some(em) = self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            em.emit(rec);
            return;
        }
        // Boot diagnostics cannot be lost before the host connects.
        {
            let mut q = self.pending_boot.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() >= 1024 {
                q.pop_front();
                self.dropped_before_boot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            q.push_back(rec);
        }
        static BOOT: std::sync::Once = std::sync::Once::new();
        BOOT.call_once(|| self.spawn_boot_loop());
    }

    fn request_flush(&self) {
        if let Some(em) = self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            em.request_flush();
        }
    }

    /// Self-healing connect: retry opening the fabric sink until it succeeds
    /// (the host may start AFTER NAI OS). Uses exponential backoff + jitter
    /// (2s → cap 30s) so a down host is never hammered. After a successful
    /// connect the persistent flusher + per-dispatch reconnect (in NAFSink)
    /// handle transient host drops. A HOST INSTANCE CHANGE (a fabric relaunch
    /// publishes a new `endpoint.json` instance_id) is detected by the health
    /// watchdog; it swaps the sink so we reconnect on the NEW host instead of
    /// silently holding a stale handle forever (a real incident: ledger froze
    /// for ~45 min after the host restarted and moved instance).
    fn spawn_boot_loop(&self) {
        // `emitter()` returns `&'static EmitterSlot`, so capture the static
        // directly rather than `self` (which would not be `'static`).
        let static_self: &'static EmitterSlot = emitter();
        std::thread::spawn(move || {
            let mut delay_ms: u64 = 2_000;
            loop {
                match open_host_sink() {
                    Ok(sink) => {
                        log::info!(
                            "[obs] NAI-Lattice fabric sink connected ({delay_ms}ms backoff; instance={})",
                            endpoint_host_key().unwrap_or_else(|| "?".into())
                        );
                        // Per-connection stop so a host-instance reconnect can retire
                        // the OLD sink/flusher and replace it, without poisoning the
                        // process-wide `static_self.stop` (shutdown-only).
                        let connect_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let emitter = lattice_observability::LogEmitter::new("nai-os", sink);
                        let em = Arc::new(emitter);
                        *static_self.inner.lock().unwrap_or_else(|e| e.into_inner()) = Some(em.clone());
                        if let Some(key) = endpoint_host_key() {
                            *static_self.connected_host.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
                        }
                        let early = {
                            let mut q = static_self.pending_boot.lock().unwrap_or_else(|e| e.into_inner());
                            std::mem::take(&mut *q)
                        };
                        for r in early { em.emit(r); }
                        let dropped = static_self.dropped_before_boot.load(std::sync::atomic::Ordering::Relaxed);
                        if dropped > 0 {
                            em.emit(lattice_observability::LogRecord::new(
                                lattice_observability::Level::Warn, "nai-os.observability",
                                format!("boot log ring dropped {dropped} oldest records"),
                            ));
                        }
                        // Reactive policy subscriber + endpoint watcher (zero polling,
                        // zero periodic heartbeat records).
                        spawn_reactive_policy_and_endpoint_watch(connect_stop.clone(), static_self);
                        // This connection's flusher runs until the endpoint watcher retires it.
                        em.run_forever(connect_stop.clone());
                        // Sink was retired (host changed): hand the baton to the outer
                        // loop, which re-opens against the NEW host with warm backoff.
                        delay_ms = 500;
                        continue;
                    }
                    Err(e) => {
                        // Visible diagnostics: log the first connect failure loudly,
                        // then throttled with the backoff so a fabric outage is
                        // diagnosable in the normal NAI OS log (the ledger cannot
                        // report its own absence). After 30s cap, log every 30s.
                        if delay_ms <= 2_000 {
                            log::warn!("[obs] NAI-Lattice fabric sink connect failed: {e}; retrying plus backoff");
                        } else if delay_ms >= 30_000 {
                            log::warn!("[obs] NAI-Lattice fabric sink still unreachable: {e} (30s backoff)");
                        }
                        // Back off with jitter: linear-shift, cap 30s, ±20%.
                        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                        let jitter = (delay_ms / 5).max(1);
                        delay_ms = (delay_ms * 2 + jitter).min(30_000);
                    }
                }
            }
        });
    }
}

fn obs_tokio_runtime() -> &'static tokio::runtime::Runtime {
    static OBS_RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    OBS_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("nai-obs-connect")
            .build()
            .expect("nai-obs tokio runtime")
    })
}

/// Open a connected NAF sink to the fabric host, reusing `npilot_lattice::connect`.
fn open_host_sink() -> Result<Box<dyn lattice_observability::LogSink>, String> {
    use lattice_client::transport::NafTransport;
    let pipe = lattice_client::win_pipe::NamedPipeStream::pipe_name();
    let request = lattice_protocol::pb::HandshakeRequest {
        client_app_id: "NAI-OS".into(),
        client_version: env!("CARGO_PKG_VERSION").into(),
        client_pid: std::process::id() as i64,
        naf_min: 1,
        naf_max: 1,
        requested_capabilities: vec![
            "event.append_batch".into(),
            "event.read_range".into(),
            "observability.log.v1".into(),
        ],
        package_identity: "observability.log.v1".into(),
        build_sha: String::new(),
        nonce: vec![],
    };
    let rt = obs_tokio_runtime();
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<Box<dyn lattice_observability::LogSink>, String>>();
    rt.spawn(async move {
        let out = (async {
            let stream = lattice_client::win_pipe::NamedPipeStream::connect(&pipe)
                .map_err(|e| format!("fabric pipe connect: {e}"))?;
            let transport: NafTransport = Box::new(stream);
            let client = lattice_client::NafClient::connect(transport, request.clone())
                .await
                .map_err(|e| format!("fabric handshake: {e}"))?;

            // The sink captures THIS reactor handle. A dropped host invalidates
            // the protocol stream; retry reopens and handshakes on this SAME
            // IOCP reactor rather than repeatedly using a stale pipe.
            let sink = lattice_observability::NafSink::new(client, "nai-os")
                .with_reconnector(move || {
                    let pipe = pipe.clone();
                    let request = request.clone();
                    async move {
                        let stream = lattice_client::win_pipe::NamedPipeStream::connect(&pipe)
                            .map_err(|e| format!("fabric pipe reconnect: {e}"))?;
                        let transport: NafTransport = Box::new(stream);
                        lattice_client::NafClient::connect(transport, request)
                            .await
                            .map_err(|e| format!("fabric handshake reconnect: {e}"))
                    }
                });
            Ok(Box::new(sink) as Box<dyn lattice_observability::LogSink>)
        }).await;
        let _ = tx.send(out);
    });
    rx.blocking_recv().map_err(|_| "fabric obs task dropped".to_string())?
}