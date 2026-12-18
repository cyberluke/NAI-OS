//! Persistent NAI Media Host.
//!
//! N-Pilot's media tools used to return `MEDIA_HOST_ABSENT` because no host
//! existed. This module owns a single reusable **in-app PiP player window**
//! (`nai-media-host`) that loads a YouTube video and exposes real playback:
//! play, picture-in-picture sizing, and a live status feed.
//!
//! It is a native host, not a per-request process: the window is created on the
//! first `media.play`, kept alive across turns, and reused. The page reports its
//! player state over Tauri events; the dispatcher reads the cached status.
//!
//! §17/§19 truthfulness: `supported()` means this build can serve media. If the
//! window cannot be created, the tool returns `MEDIA_HOST_START_FAILED` — never
//! a fabricated session.

use std::{
    sync::{
        LazyLock, Mutex, Once,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

use serde_json::{Value, json};
use tauri::{
    Emitter, Listener, LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::{
    app::get_app_handle, state::application::FULL_STATE, utils::constants::SEELEN_COMMON,
};

const BASE_LABEL: &str = "nai-media-host";
const CMD_EVENT: &str = "nai-media-host::command";
const READY_EVENT: &str = "nai-media-host::ready";
const STATUS_EVENT: &str = "nai-media-host::status";
const CLOSE_EVENT: &str = "nai-media-host::close";
const PIP_WIDTH: f64 = 480.0;
const PIP_HEIGHT: f64 = 300.0;
const LARGE_WIDTH: f64 = 960.0;
const LARGE_HEIGHT: f64 = 600.0;
/// The page starts audible; this is the volume a fresh play restores.
const DEFAULT_VOLUME: u8 = 100;

static INIT: Once = Once::new();
static HOST_READY: AtomicBool = AtomicBool::new(false);
static PIP: AtomicBool = AtomicBool::new(true);
/// Last observed/requested mute state. The host starts UNMUTED: the page runs a
/// dedicated WebView2 environment with the autoplay policy that permits audible
/// playback, so there is nothing to "tap for sound".
static MUTED: AtomicBool = AtomicBool::new(false);
static VOLUME: AtomicU32 = AtomicU32::new(DEFAULT_VOLUME as u32);
/// Monotonic counter of page status frames. `mute` waits for a NEW frame so its
/// receipt reports the player's observed state, never just the request.
static STATUS_REV: AtomicU64 = AtomicU64::new(0);
/// Live window label. A failed build can leave a Tauri label registered with no
/// native window forever (see `widgets/webview.rs`); the host then moves to a
/// `-2..-5` label and remembers which one really exists.
static CURRENT_LABEL: LazyLock<Mutex<String>> =
    LazyLock::new(|| Mutex::new(BASE_LABEL.to_string()));
static PENDING: LazyLock<Mutex<Option<Value>>> = LazyLock::new(|| Mutex::new(None));
static LAST_STATUS: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(Value::Null));
/// The video currently owned by this host. Set on `play` so a follow-up `pip`
/// is not blocked on the page's first status tick.
static SESSION: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));

/// Whether this build can serve media at all. The host is part of the app; the
/// window is created on demand, so capability health must not report "absent"
/// merely because no video has been played yet.
pub fn supported() -> bool {
    cfg!(target_os = "windows")
}

fn ensure_listeners() {
    INIT.call_once(|| {
        let app = get_app_handle();

        let app_ready = app.clone();
        app.listen(READY_EVENT, move |_| {
            HOST_READY.store(true, Ordering::SeqCst);
            // A play request may have arrived while the page was booting.
            let pending = PENDING.lock().ok().and_then(|mut slot| slot.take());
            if let Some(command) = pending {
                let _ = app_ready.emit_to(current_label(), CMD_EVENT, &command);
            }
        });

        app.listen(STATUS_EVENT, |event| {
            if let Ok(parsed) = serde_json::from_str::<Value>(event.payload()) {
                // Mirror the page's own measurement so `status` and `mute` answer
                // from observed playback, not from the last request.
                if let Some(muted) = parsed.get("muted").and_then(Value::as_bool) {
                    MUTED.store(muted, Ordering::SeqCst);
                }
                if let Some(volume) = parsed.get("volume").and_then(Value::as_u64) {
                    VOLUME.store(volume.min(100) as u32, Ordering::SeqCst);
                }
                if let Ok(mut cache) = LAST_STATUS.lock() {
                    *cache = parsed;
                }
                STATUS_REV.fetch_add(1, Ordering::SeqCst);
            }
        });

        app.listen(CLOSE_EVENT, |_| {
            if let Some(window) = live_window() {
                let _ = window.hide();
            }
        });
    });
}

fn candidate_labels() -> impl Iterator<Item = String> {
    std::iter::once(BASE_LABEL.to_string())
        .chain((2..=5).map(|attempt| format!("{BASE_LABEL}-{attempt}")))
}

fn current_label() -> String {
    CURRENT_LABEL
        .lock()
        .map(|label| label.clone())
        .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
}

fn set_current_label(label: &str) {
    if let Ok(mut current) = CURRENT_LABEL.lock() {
        *current = label.to_string();
    }
}

/// The real host window, or `None`. A registered label without a native handle
/// is a zombie from a failed build: it is destroyed here and skipped, so a dead
/// label can never make every later media call a silent no-op.
fn live_window() -> Option<WebviewWindow> {
    let app = get_app_handle();
    for label in candidate_labels() {
        let Some(window) = app.get_webview_window(&label) else {
            continue;
        };
        if window.hwnd().is_ok() {
            set_current_label(&label);
            return Some(window);
        }
        log::warn!("media host: releasing zombie window {label} (no native handle)");
        let _ = window.destroy();
    }
    None
}

fn ensure_window() -> Result<WebviewWindow, String> {
    ensure_listeners();
    if let Some(window) = live_window() {
        return Ok(window);
    }

    let app = get_app_handle();
    HOST_READY.store(false, Ordering::SeqCst);

    // Dedicated, self-consistent WebView2 environment. The autoplay policy is
    // what makes a fresh play AUDIBLE (no muted autoplay + "tap for sound"):
    // WebView2's default policy requires a user gesture before sound. The
    // dedicated data folder also keeps the player's environment (and any player
    // crash) isolated from every widget webview.
    let data_directory = SEELEN_COMMON.app_cache_dir().join(BASE_LABEL);
    let state = FULL_STATE.load();
    let mut args = vec![
        "--autoplay-policy=no-user-gesture-required".to_string(),
        "--no-first-run".to_string(),
        "--disable-extensions".to_string(),
        "--disable-features=translate,msSmartScreenProtection,UseEcoQoSForBackgroundProcess"
            .to_string(),
    ];
    if !state.settings.hardware_acceleration {
        args.push("--disable-gpu".to_string());
    }
    let browser_args = args.join(" ");

    let mut last_error = String::from("no free window label for the media host");
    for label in candidate_labels() {
        if app.get_window(&label).is_some() || app.get_webview(&label).is_some() {
            log::warn!("media host: label {label} is still registered, trying next");
            continue;
        }
        let result = WebviewWindowBuilder::new(
            app,
            &label,
            WebviewUrl::App("svelte/media-host/index.html".into()),
        )
        .title("NAI Media")
        .devtools(crate::utils::webview_security::are_devtools_authorized())
        .inner_size(PIP_WIDTH, PIP_HEIGHT)
        .min_inner_size(320.0, 180.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(true)
        .visible(false)
        .data_directory(data_directory.clone())
        .additional_browser_args(&browser_args)
        .build();
        match result {
            Ok(window) => {
                if window.hwnd().is_err() {
                    let message = format!("window {label} was created without a native handle");
                    log::error!("media host: {message}");
                    let _ = window.destroy();
                    last_error = message;
                    continue;
                }
                crate::utils::webview_security::enforce_webview_inspector_policy(&window);
                crate::windows_api::WindowsApi::guard_taskbar_restart_deadlock_on_window(
                    &window, true,
                );
                set_current_label(&label);
                log::info!("media host: created window {label}");
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        HOST_READY.store(false, Ordering::SeqCst);
                    }
                });
                return Ok(window);
            }
            Err(error) => {
                log::error!("media host: window build failed (label {label}): {error}");
                last_error = format!("failed to create the media host window: {error}");
            }
        }
    }
    Err(last_error)
}

fn send_command(command: &Value) -> Result<(), String> {
    if let Ok(mut slot) = PENDING.lock() {
        *slot = Some(command.clone());
    }
    if HOST_READY.load(Ordering::SeqCst) {
        get_app_handle()
            .emit_to(current_label(), CMD_EVENT, command)
            .map_err(|error| format!("media host command failed: {error}"))?;
        if let Ok(mut slot) = PENDING.lock() {
            *slot = None;
        }
    }
    Ok(())
}

fn place_pip(window: &WebviewWindow) {
    let _ = window.set_size(LogicalSize::new(PIP_WIDTH, PIP_HEIGHT));
    if let Ok(Some(monitor)) = window.current_monitor() {
        let scale = monitor.scale_factor();
        let screen = monitor.size().to_logical::<f64>(scale);
        let origin = monitor.position().to_logical::<f64>(scale);
        let x = origin.x + screen.width - PIP_WIDTH - 24.0;
        let y = origin.y + screen.height - PIP_HEIGHT - 24.0;
        let _ = window.set_position(LogicalPosition::new(x, y));
    }
    let _ = window.set_always_on_top(true);
}

/// Start (or switch) a real video in the persistent PiP host. The receipt is
/// evidence: it reports the page's OBSERVED state/title/mute when a fresh
/// status frame arrives, never a fabricated "playing".
pub async fn play(args: &Value) -> Result<Value, (String, String)> {
    let Some(video_id) = video_id_from_args(args) else {
        return Err((
            "failed".to_string(),
            "MISSING_VIDEO_ID".to_string(),
        ));
    };
    let window = ensure_window()
        .map_err(|_message| ("failed".to_string(), "MEDIA_HOST_START_FAILED".to_string()))?;
    let start_seconds = args
        .get("startSeconds")
        .or_else(|| args.pointer("/intent/startSeconds"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // Every play starts AUDIBLE unless the caller explicitly asks otherwise.
    // "It starts unmuted" is a product guarantee, not a previous-session
    // leftover: a muted player from an earlier video must not silence the next.
    let requested_muted = args.get("muted").and_then(Value::as_bool).unwrap_or(false);
    MUTED.store(requested_muted, Ordering::SeqCst);
    let before = STATUS_REV.load(Ordering::SeqCst);
    let command = json!({
        "action": "play",
        "videoId": video_id,
        "startSeconds": start_seconds,
        "muted": requested_muted,
        "volume": VOLUME.load(Ordering::SeqCst),
    });
    if let Ok(mut session) = SESSION.lock() {
        *session = Some(video_id.clone());
    }
    send_command(&command)
        .map_err(|_message| ("failed".to_string(), "MEDIA_HOST_START_FAILED".to_string()))?;

    let _ = window.show();
    place_pip(&window);

    // Bounded evidence window: 45 × 20 ms = 900 ms. The YouTube iframe may need
    // longer to reach "playing"; we report whatever is real and let the caller
    // poll `mediaStatus`, never waiting long enough to stall the turn.
    for _ in 0..45 {
        if STATUS_REV.load(Ordering::SeqCst) > before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let confirmed = STATUS_REV.load(Ordering::SeqCst) > before;
    // Only a FRESH frame is evidence. Reading the cached status without a new
    // revision could report the previous video's state as this play's result.
    let observed = if confirmed {
        LAST_STATUS.lock().map(|status| status.clone()).ok()
    } else {
        None
    };
    let state = observed
        .as_ref()
        .and_then(|status| status.get("state").and_then(Value::as_str))
        .unwrap_or("loading");
    let title = observed
        .as_ref()
        .and_then(|status| status.get("title").and_then(Value::as_str))
        .map(str::to_string);
    let muted = observed
        .as_ref()
        .and_then(|status| status.get("muted").and_then(Value::as_bool))
        .unwrap_or(requested_muted);
    Ok(json!({
        "host": "present",
        "videoId": video_id,
        "pip": true,
        "muted": muted,
        "volume": VOLUME.load(Ordering::SeqCst),
        "state": state,
        "title": title,
        "confirmed": confirmed,
        "window": current_label(),
    }))
}

/// Toggle (or explicitly set) the host between the small PiP window and a
/// larger player. `enabled` is optional; omitted means toggle.
pub fn pip(args: &Value) -> Result<Value, (String, String)> {
    let Some(window) = live_window() else {
        return Err((
            "unavailable".to_string(),
            "MEDIA_SESSION_ABSENT".to_string(),
        ));
    };
    let has_session = SESSION
        .lock()
        .map(|session| session.is_some())
        .unwrap_or(false)
        || LAST_STATUS
            .lock()
            .map(|status| status.get("videoId").and_then(Value::as_str).is_some())
            .unwrap_or(false);
    if !has_session {
        return Err((
            "unavailable".to_string(),
            "MEDIA_SESSION_ABSENT".to_string(),
        ));
    }

    let next = args
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| !PIP.load(Ordering::SeqCst));
    PIP.store(next, Ordering::SeqCst);
    if next {
        place_pip(&window);
    } else {
        let _ = window.set_size(LogicalSize::new(LARGE_WIDTH, LARGE_HEIGHT));
        let _ = window.center();
        let _ = window.set_always_on_top(false);
    }
    let _ = window.show();
    Ok(json!({
        "host": "present",
        "pip": next,
        "window": current_label(),
    }))
}

/// Mute or unmute the hosted player. `muted` is required and explicit: an
/// omitted value would make the tool ambiguous (toggle semantics are a UX
/// footgun for the model and for receipts). Requires a live session.
///
/// The receipt reports the player's OBSERVED mute state: after dispatching the
/// command we wait (bounded) for a fresh page status frame. If no frame arrives
/// the action is still dispatched, but `confirmed` is false — never a guess.
pub async fn mute(args: &Value) -> Result<Value, (String, String)> {
    let Some(_window) = live_window() else {
        return Err((
            "unavailable".to_string(),
            "MEDIA_SESSION_ABSENT".to_string(),
        ));
    };
    let has_session = SESSION
        .lock()
        .map(|session| session.is_some())
        .unwrap_or(false)
        || LAST_STATUS
            .lock()
            .map(|status| status.get("videoId").and_then(Value::as_str).is_some())
            .unwrap_or(false);
    if !has_session {
        return Err((
            "unavailable".to_string(),
            "MEDIA_SESSION_ABSENT".to_string(),
        ));
    }
    let Some(muted) = args
        .get("muted")
        .and_then(Value::as_bool)
        .or_else(|| args.get("mute").and_then(Value::as_bool))
        .or_else(|| args.get("enabled").and_then(Value::as_bool))
    else {
        return Err(("failed".to_string(), "MISSING_MUTED_STATE".to_string()));
    };

    let before = STATUS_REV.load(Ordering::SeqCst);
    send_command(&json!({ "action": "mute", "muted": muted }))
        .map_err(|_message| ("failed".to_string(), "MEDIA_HOST_COMMAND_FAILED".to_string()))?;
    MUTED.store(muted, Ordering::SeqCst);

    // Bounded confirmation: 25 × 20 ms = 500 ms. A hidden/slow player still
    // returns a truthful unconfirmed receipt instead of blocking the turn.
    for _ in 0..25 {
        if STATUS_REV.load(Ordering::SeqCst) > before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let fresh = STATUS_REV.load(Ordering::SeqCst) > before;
    let observed = if fresh {
        LAST_STATUS
            .lock()
            .ok()
            .and_then(|status| status.get("muted").and_then(Value::as_bool))
    } else {
        None
    };
    Ok(json!({
        "host": "present",
        "muted": observed.unwrap_or(muted),
        "requested": muted,
        "confirmed": fresh && observed == Some(muted),
        "volume": VOLUME.load(Ordering::SeqCst),
        "videoId": SESSION.lock().ok().and_then(|session| session.clone()),
        "window": current_label(),
    }))
}

/// Current host/player state. This is a measurement, not a promise.
pub fn status() -> Value {
    let window = live_window();
    let player = LAST_STATUS
        .lock()
        .map(|status| status.clone())
        .unwrap_or(Value::Null);
    let session_video = SESSION
        .lock()
        .ok()
        .and_then(|session| session.clone());
    json!({
        "host": "present",
        "supported": supported(),
        "window": window.is_some(),
        "label": current_label(),
        "visible": window
            .as_ref()
            .and_then(|window| window.is_visible().ok())
            .unwrap_or(false),
        "pip": PIP.load(Ordering::SeqCst),
        "muted": MUTED.load(Ordering::SeqCst),
        "volume": VOLUME.load(Ordering::SeqCst),
        "sessionVideoId": session_video,
        "player": player,
    })
}

fn video_id_from_args(args: &Value) -> Option<String> {
    let raw = args
        .get("videoId")
        .and_then(Value::as_str)
        .or_else(|| args.get("url").and_then(Value::as_str))
        .or_else(|| args.pointer("/intent/videoId").and_then(Value::as_str))
        .or_else(|| args.pointer("/intent/url").and_then(Value::as_str))?;
    extract_video_id(raw)
}

/// Accept a bare YouTube id or a watch/short/embed/youtu.be URL.
fn extract_video_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = raw.split("v=").nth(1) {
        rest.split(['&', '#']).next().unwrap_or(rest)
    } else if let Some(rest) = raw.split("youtu.be/").nth(1) {
        rest.split(['?', '&', '#']).next().unwrap_or(rest)
    } else if let Some(rest) = raw.split("/embed/").nth(1) {
        rest.split(['?', '&', '#']).next().unwrap_or(rest)
    } else if let Some(rest) = raw.split("/shorts/").nth(1) {
        rest.split(['?', '&', '#']).next().unwrap_or(rest)
    } else {
        raw
    };
    let candidate = candidate.trim();
    let valid = candidate.len() >= 6
        && candidate.len() <= 24
        && candidate
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    valid.then(|| candidate.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_ids_from_supported_urls() {
        assert_eq!(
            extract_video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=10"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            extract_video_id("https://youtu.be/dQw4w9WgXcQ?si=abc"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            extract_video_id("https://www.youtube.com/embed/dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(extract_video_id("dQw4w9WgXcQ"), Some("dQw4w9WgXcQ".into()));
    }

    #[test]
    fn rejects_non_ids() {
        assert_eq!(extract_video_id(""), None);
        assert_eq!(extract_video_id("https://example.com/watch?v="), None);
        assert_eq!(extract_video_id("not a video id"), None);
    }
}
