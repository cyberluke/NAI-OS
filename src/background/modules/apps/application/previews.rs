use std::{
    collections::HashMap,
    sync::{
        LazyLock,
        atomic::{AtomicIsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, RgbaImage};
use seelen_core::system_state::{Color, UserAppWindowColors, UserAppWindowPreview};
use slu_utils::{Debounce, debounce};

use crate::{
    error::{Result, ResultLogExt},
    event_manager,
    hook::HookManager,
    modules::apps::application::{
        USER_APPS_MANAGER, UserAppWinEvent, UserAppsManager, is_shell_auxiliary_surface,
        graphics_capture::{self, is_valid_image_content},
    },
    utils::lock_free::SyncHashMap,
    windows_api::{
        WindowsApi,
        event_window::IS_INTERACTIVE_SESSION,
        window::{Window, event::WinEvent},
    },
};

const CAPTURE_WINDOW_INTERVAL: Duration = Duration::from_millis(200);
/// Capture reasons must be readable when the frame is consumed.
/// Number of pixel samples taken evenly across the top and bottom edges of a window.
const SAMPLING: usize = 7;
/// Workers draining the capture queue. PrintWindow is slow (tens of ms per
/// frame), and quick window switching queues 2-3 captures at once (foreground
/// out + in + minimize). A small pool keeps the tail low on multi-core
/// machines while staying far below a thread per window.
const CAPTURE_WORKERS: usize = 3;
/// Thumbnails are displayed at ≤256 CSS px (~512 physical at dpr 2): capping
/// the encoded frame at 640px makes webp encode and the IPC payload ~4×
/// smaller with no visible difference on the card.
const CAPTURE_MAX_DIMENSION: u32 = 640;

/// After this many consecutive failed captures a window enters cooldown:
/// further capture requests for it are dropped until the cooldown expires.
/// This is the anti-freeze backoff — windows that can never be captured
/// (cloaked / GPU-only / protected content) must not be retried forever,
/// otherwise the capture thread pegs a core at 100% and the whole app
/// (Settings included) becomes unresponsive.
const MAX_CONSECUTIVE_FAILURES: u32 = 2;
/// How long a window stays in cooldown after repeated capture failures.
const CAPTURE_COOLDOWN: Duration = Duration::from_secs(10);
/// Hard bound on the pending capture queue. Under an event storm the queue
/// must never grow unbounded; dropping a capture request is harmless because
/// the next window event re-requests it (and the per-window debounce re-fires).
const CAPTURE_QUEUE_CAPACITY: usize = 256;

static WINDOWS_PREVIEWS: LazyLock<WinPreviewManager> = LazyLock::new(WinPreviewManager::create);

/// Windows with a capture already pending in the worker queue. Event storms
/// (alt-tab through N windows, preview live-refresh, geometry churn) otherwise
/// re-enqueue the same windows faster than the pool drains them, saturating
/// the queue and pegging cores on loaded machines until the app's IPC starves
/// (service watchdog kills itself, widgets reload-loop). At most one pending
/// capture per window exists: while a window is queued, further requests for
/// it are dropped; the worker clears the entry on dequeue and the per-window
/// debounce re-arms the next capture afterwards.
static PENDING_CAPTURES: LazyLock<SyncHashMap<isize, ()>> = LazyLock::new(SyncHashMap::new);

/// Direct (non-debounced) handoff used by lifecycle-bound reasons whose frame
/// must be taken inside the minimize/restore transition itself.
fn capture_now(addr: isize) {
    // Dedup: one pending capture per window; the queued frame already covers
    // the transition, so duplicate requests are dropped.
    if PENDING_CAPTURES.upsert(addr, ()).is_some() {
        return;
    }
    // try_send: never block the caller (hook context) when the queue is full.
    if CAPTURE_TX.try_send(addr).is_err() {
        PENDING_CAPTURES.remove(&addr);
        log::warn!("preview capture queue full, dropping immediate capture for hwnd={addr:x}");
    }
}

/// Why a capture was requested; kept on the record so consumers can tell
/// whether a bitmap is the authoritative frame for the current content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureReason {
    Initial,
    ForegroundEntered,
    ForegroundLost,
    TitleChanged,
    GeometryChanged,
    BeforeMinimize,
    Restored,
}

impl CaptureReason {
    fn as_str(&self) -> &'static str {
        match self {
            CaptureReason::Initial => "initial",
            CaptureReason::ForegroundEntered => "foreground-entered",
            CaptureReason::ForegroundLost => "foreground-lost",
            CaptureReason::TitleChanged => "title-changed",
            CaptureReason::GeometryChanged => "geometry-changed",
            CaptureReason::BeforeMinimize => "before-minimize",
            CaptureReason::Restored => "restored",
        }
    }
}

/// Last window that owned the foreground, used to keep the previous frame
/// authoritative when focus moves away.
static PREV_FOREGROUND: AtomicIsize = AtomicIsize::new(0);

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Capture queue drained by a small worker pool: sender side, receivers
/// process in dedicated threads (PrintWindow frames are independent, so
/// parallel captures are safe and cut the queue latency on quick switches).
static CAPTURE_TX: LazyLock<crossbeam_channel::Sender<isize>> = LazyLock::new(|| {
    let (tx, rx) = crossbeam_channel::bounded::<isize>(CAPTURE_QUEUE_CAPACITY);
    let worker = move |rx: crossbeam_channel::Receiver<isize>| {
        crate::modules::power_optimization::responsiveness::pin_below_normal_thread();
        for addr in rx {
            // The capture is leaving the queue: allow the next request for
            // this window to be enqueued again.
            PENDING_CAPTURES.remove(&addr);
            if !IS_INTERACTIVE_SESSION.load(std::sync::atomic::Ordering::Acquire) {
                continue;
            }

            let window = Window::from(addr);
            if window.is_manageable_from_unelevated() {
                WINDOWS_PREVIEWS.do_capture(&window).log_error();
            }
        }
    };
    for index in 0..CAPTURE_WORKERS {
        let rx = rx.clone();
        std::thread::Builder::new()
            .name(format!("win-capture-queue-{index}"))
            .spawn(move || worker(rx))
            .log_error();
    }
    drop(rx);
    tx
});

/// Interactive priority capture lane used when the user opens/hovers a Dock
/// group preview (`weg-preview`), running at `THREAD_PRIORITY_ABOVE_NORMAL` +
/// HighQoS + P-core preference instead of `BelowNormal` so fallback/minimized
/// refreshes do not starve under >70% CPU load.
static HOT_CAPTURE_TX: LazyLock<crossbeam_channel::Sender<isize>> = LazyLock::new(|| {
    let (tx, rx) = crossbeam_channel::bounded::<isize>(64);
    let worker = move |rx: crossbeam_channel::Receiver<isize>| {
        crate::modules::power_optimization::responsiveness::pin_above_normal_thread();
        for addr in rx {
            PENDING_CAPTURES.remove(&addr);
            if !IS_INTERACTIVE_SESSION.load(std::sync::atomic::Ordering::Acquire) {
                continue;
            }

            let window = Window::from(addr);
            if window.is_manageable_from_unelevated() {
                WINDOWS_PREVIEWS.do_capture(&window).log_error();
            }
        }
    };
    for index in 0..2 {
        let rx = rx.clone();
        std::thread::Builder::new()
            .name(format!("win-capture-hot-{index}"))
            .spawn(move || worker(rx))
            .log_error();
    }
    drop(rx);
    tx
});

fn capture_interactive_now(addr: isize) {
    if PENDING_CAPTURES.upsert(addr, ()).is_some() {
        return;
    }
    if HOT_CAPTURE_TX.try_send(addr).is_err() {
        PENDING_CAPTURES.remove(&addr);
    }
}

/// Result of one capture attempt through the provider chain.
enum FrameCapture {
    /// Real pixels.
    Frame(RgbaImage),
    /// No usable pixels: at least one provider returned a frame but it was
    /// blank/transparent. This is a capture LIMITATION of the surface
    /// (transient, cloaked, GPU/XAML-composited), never an application error.
    Empty { detail: String },
    /// The window's pixels are not reachable without drawing the Windows 11
    /// capture border: PrintWindow cannot render it and the window is covered
    /// or off screen, so a desktop crop would show whatever covers it. This is
    /// the NORMAL state of a background window, not a capture failure.
    Unavailable { detail: String },
    /// Both providers failed with real errors.
    Failed { detail: String },
}

/// Whether the window exposes a redirection surface to `PrintWindow`.
///
/// This is NO LONGER a provider-selection gate: Chromium/Electron windows set
/// `WS_EX_NOREDIRECTIONBITMAP` yet still answer `PrintWindow` with a complete
/// frame (verified on VS Code Insiders). It is only used to pick the log level
/// when a capture ends up blank — compositor-only surfaces blank out more
/// readily, so they are noise instead of a warning.
fn has_redirection_surface(window: &Window) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_NOREDIRECTIONBITMAP;
    !WindowsApi::get_ex_styles(window.hwnd()).contains(WS_EX_NOREDIRECTIONBITMAP)
}

/// Capture one frame through the BORDERLESS provider chain.
///
/// `PrintWindow` first (works for Win32 and Chromium, and never draws anything),
/// then the composed desktop cropped to the window when PrintWindow yields a
/// blank frame and the window is visible and unobstructed.
///
/// Windows.Graphics.Capture is deliberately absent: Windows 11 always draws the
/// yellow privacy border unless the app holds the restricted
/// `graphicsCaptureWithoutBorder` capability and the user granted borderless
/// access, and `IsBorderRequired = false` is a silent no-op without both. The
/// old WGC fallback flashed that border around the user's window on every
/// refresh — see `graphics_capture`'s module docs.
fn capture_frame(window: &Window) -> FrameCapture {
    let mut details: Vec<String> = Vec::new();

    match graphics_capture::capture_window_printwindow(window.address()) {
        Ok(raw) if is_valid_image_content(&raw) => return FrameCapture::Frame(raw),
        Ok(_) => details.push("printwindow: blank frame".to_string()),
        Err(err) => details.push(format!("printwindow: {err}")),
    }

    // Probe the crop precondition BEFORE the attempt: if the window is simply
    // covered, the refusal below is expected and must stay quiet.
    let crop_available = graphics_capture::is_desktop_crop_available(window);
    match graphics_capture::capture_window_from_screen(window.address()) {
        Ok(rgba) if is_valid_image_content(&rgba) => FrameCapture::Frame(rgba),
        Ok(_) => {
            details.push("desktop crop: blank frame".to_string());
            FrameCapture::Empty {
                detail: details.join("; "),
            }
        }
        Err(err) => {
            details.push(format!("desktop crop: {err}"));
            let detail = details.join("; ");
            if crop_available {
                FrameCapture::Failed { detail }
            } else {
                FrameCapture::Unavailable { detail }
            }
        }
    }
}

struct UserAppWindowPreviewWrap {
    preview: Option<UserAppWindowPreview>,
    colors: Option<UserAppWindowColors>,
    capture: Debounce<()>,
    /// content generation: bumped on every content-relevant change
    generation: u64,
    /// generation frozen during minimize (last-visible contract)
    frozen_generation: Option<u64>,
    /// reason the next due capture was requested
    reason: CaptureReason,
    /// consecutive failed capture attempts (drives the cooldown backoff)
    consecutive_failures: u32,
    /// absolute millis until which captures for this window are skipped
    cooldown_until_ms: u64,
}

pub struct WinPreviewManager {
    previews: SyncHashMap<isize, UserAppWindowPreviewWrap>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum WinPreviewEvent {
    Captured(isize),
    ColorsUpdated(isize),
    Cleaned(isize),
}

event_manager!(WinPreviewManager, WinPreviewEvent);

impl WinPreviewManager {
    pub fn instance() -> &'static Self {
        &WINDOWS_PREVIEWS
    }

    fn create() -> Self {
        let manager = Self {
            previews: SyncHashMap::new(),
        };
        manager.init().log_error();
        manager
    }

    fn init(&self) -> Result<()> {
        // Force initialization of the capture queue thread before any enqueue.
        let _ = &*CAPTURE_TX;

        let windows = UserAppsManager::instance()
            .interactable_windows
            .map(|w| w.hwnd);

        for hwnd in windows {
            self.register_window(hwnd);
        }

        UserAppsManager::subscribe(|e| match e {
            UserAppWinEvent::Added(addr) => {
                WINDOWS_PREVIEWS.register_window(addr);
            }
            UserAppWinEvent::Updated(_) => {}
            UserAppWinEvent::Removed(addr) => {
                if WINDOWS_PREVIEWS.previews.remove(&addr).is_some() {
                    Self::send(WinPreviewEvent::Cleaned(addr));
                }
            }
        });

        HookManager::subscribe(|(event, window)| {
            if !USER_APPS_MANAGER.contains_win(&window) {
                return;
            }
            let addr = window.address();
            match event {
                WinEvent::ObjectNameChange => {
                    // Content changed: advance the live generation so older
                    // captures can be identified as stale, then re-capture.
                    WINDOWS_PREVIEWS.bump_generation(addr, CaptureReason::TitleChanged);
                    WINDOWS_PREVIEWS.enqueue_capture(addr);
                }
                WinEvent::SynDebouncedRectChange => {
                    WINDOWS_PREVIEWS.set_reason(addr, CaptureReason::GeometryChanged);
                    WINDOWS_PREVIEWS.enqueue_capture(addr);
                }
                WinEvent::SystemForeground => {
                    // Keep both sides of the transition authoritative: the
                    // outgoing window gets a final capture while still
                    // rendered, the incoming one is captured after the
                    // compositor settles (the shared debounce does this).
                    let previous = PREV_FOREGROUND.swap(addr, Ordering::AcqRel);
                    if previous != 0 && previous != addr {
                        WINDOWS_PREVIEWS.set_reason(previous, CaptureReason::ForegroundLost);
                        WINDOWS_PREVIEWS.enqueue_capture(previous);
                    }
                    WINDOWS_PREVIEWS.set_reason(addr, CaptureReason::ForegroundEntered);
                    WINDOWS_PREVIEWS.clear_capture_cooldown(addr);
                    WINDOWS_PREVIEWS.enqueue_capture(addr);
                }
                WinEvent::SystemMinimizeStart => {
                    // Freeze the latest visible frame + its revision and take
                    // one final capture IMMEDIATELY: the 200 ms debounce would
                    // let a tab switch slip in before the frame is taken and a
                    // later pass could overwrite it with the wrong tab.
                    WINDOWS_PREVIEWS.freeze(addr);
                    WINDOWS_PREVIEWS.set_reason(addr, CaptureReason::BeforeMinimize);
                    capture_now(addr);
                }
                WinEvent::SystemMinimizeEnd => {
                    WINDOWS_PREVIEWS.unfreeze(addr);
                    // Debounced, not a raw sleep: repeated restore events coalesce
                    // into one capture ~200ms after the last one — no thread per
                    // event, no stale frame in the rapid minimize/restore loop.
                    WINDOWS_PREVIEWS.set_reason(addr, CaptureReason::Restored);
                    WINDOWS_PREVIEWS.clear_capture_cooldown(addr);
                    WINDOWS_PREVIEWS.enqueue_capture(addr);
                }
                _ => {}
            }
        });

        Ok(())
    }

    fn register_window(&self, addr: isize) {
        // Shell chrome never produces a preview: do not even create a record
        // for it (defence in depth; `is_interactable_window` already excludes
        // these surfaces, so `Added` should not fire for them).
        if is_shell_auxiliary_surface(&Window::from(addr)) {
            return;
        }
        let capture = debounce(
            move |_| {
                // Dedup: at most one pending capture per window (see
                // PENDING_CAPTURES). The debounce already coalesces the
                // 200 ms window; this extends the coalescing across the whole
                // time the frame sits in the queue, so event storms cannot
                // stack up captures faster than the pool drains them.
                if PENDING_CAPTURES.upsert(addr, ()).is_some() {
                    return;
                }
                // try_send: never block the hook/debounce caller when the
                // queue is saturated.
                if CAPTURE_TX.try_send(addr).is_err() {
                    PENDING_CAPTURES.remove(&addr);
                    log::warn!("preview capture queue full, dropping capture for hwnd={addr:x}");
                }
            },
            CAPTURE_WINDOW_INTERVAL,
        );
        self.previews.upsert(
            addr,
            UserAppWindowPreviewWrap {
                preview: None,
                colors: None,
                capture,
                generation: 0,
                frozen_generation: None,
                reason: CaptureReason::Initial,
                consecutive_failures: 0,
                cooldown_until_ms: 0,
            },
        );
        self.enqueue_capture(addr);
    }

    fn enqueue_capture(&self, addr: isize) {
        // Never queue shell chrome: it has no capturable pixels (see
        // `is_shell_auxiliary_surface`) and a stale event or a frontend
        // refresh request must not resurrect capture attempts for it.
        let window = Window::from(addr);
        if !window.is_window() || is_shell_auxiliary_surface(&window) {
            return;
        }
        self.previews.get(&addr, |wrap| {
            // Cooldown gate: windows that repeatedly fail capture are skipped
            // until the cooldown expires. This is what stops the endless
            // retry loop that previously pegged a core and froze the app.
            if now_millis() < wrap.cooldown_until_ms {
                return;
            }
            wrap.capture.call(());
        });
    }

    /// Re-request captures for the given windows (used by the preview popup's
    /// live-refresh loop: while a group preview is open, the frontend re-arms
    /// the shown windows at a safe cadence so the sneak peek stays live).
    /// The per-window debounce + failure cooldown still apply, so a 2s loop
    /// costs at most one capture per window per cycle.
    pub fn request_previews_refresh(&self, hwnds: &[isize]) {
        if hwnds.is_empty() {
            return;
        }
        crate::modules::power_optimization::responsiveness::boost_interaction(
            "weg-preview-refresh",
        );
        let now = now_millis();
        for &addr in hwnds {
            let allow = self
                .previews
                .get(&addr, |wrap| now >= wrap.cooldown_until_ms)
                .unwrap_or(false);
            if allow {
                capture_interactive_now(addr);
            }
        }
    }

    pub fn force_request_previews_refresh(&self, hwnds: &[isize]) {
        if hwnds.is_empty() {
            return;
        }
        crate::modules::power_optimization::responsiveness::boost_interaction(
            "weg-preview-force-refresh",
        );
        for &addr in hwnds {
            self.clear_capture_cooldown(addr);
            capture_interactive_now(addr);
        }
    }

    fn mark_capture_failure(&self, addr: isize) {
        self.previews.get(&addr, |wrap| {
            wrap.consecutive_failures += 1;
            if wrap.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                wrap.cooldown_until_ms = now_millis() + CAPTURE_COOLDOWN.as_millis() as u64;
                log::info!(
                    "preview capture throttled for hwnd={addr:x}: {consecutive} consecutive failures, \
                     next attempt in {}s",
                    CAPTURE_COOLDOWN.as_secs(),
                    consecutive = wrap.consecutive_failures,
                );
            }
        });
    }

    fn mark_capture_success(&self, addr: isize) {
        self.previews.get(&addr, |wrap| {
            wrap.consecutive_failures = 0;
            wrap.cooldown_until_ms = 0;
        });
    }

    /// Lifecycle-bound reset: the window may have become capturable again
    /// (user switched to it, or it was restored), so a fresh attempt is
    /// allowed immediately. Deliberately NOT called for TitleChanged /
    /// GeometryChanged — that churn is the freeze source.
    fn clear_capture_cooldown(&self, addr: isize) {
        self.previews.get(&addr, |wrap| {
            wrap.consecutive_failures = 0;
            wrap.cooldown_until_ms = 0;
        });
    }

    fn set_reason(&self, addr: isize, reason: CaptureReason) {
        self.previews.get(&addr, |wrap| {
            wrap.reason = reason;
        });
    }

    fn bump_generation(&self, addr: isize, reason: CaptureReason) {
        self.previews.get(&addr, |wrap| {
            // While minimized the content is not repainted: the frozen frame
            // stays authoritative, so the live generation must not advance.
            if wrap.frozen_generation.is_none() {
                wrap.generation += 1;
            }
            wrap.reason = reason;
        });
    }

    fn freeze(&self, addr: isize) {
        self.previews.get(&addr, |wrap| {
            wrap.frozen_generation = Some(wrap.generation);
        });
    }

    fn unfreeze(&self, addr: isize) {
        self.previews.get(&addr, |wrap| {
            wrap.frozen_generation = None;
            wrap.generation += 1;
        });
    }

    /// Windows that the OS refuses to expose (protected/elevated content) are
    /// not application errors: the provider chain reports an access denial and
    /// the window is skipped with backoff like any other unpaintable surface.
    fn is_protected_window_error(detail: &str) -> bool {
        detail.contains("Access is denied") || detail.contains("0x80070005")
    }

    fn do_capture(&self, window: &Window) -> Result<()> {
        let start = Instant::now();
        if window.is_minimized() {
            return Ok(());
        }

        let addr = window.address();

        // Shell chrome (notification toasts, Action Center, Start menu, search,
        // input experience, Alt+Tab islands) has no capturable pixels. It is
        // filtered out of the interactable windows; this guard covers stale
        // event/frontend-refresh requests that still reach the queue, and
        // windows destroyed while their capture was queued.
        if !window.is_window() || is_shell_auxiliary_surface(window) {
            log::trace!("preview capture skipped (gone or shell surface) hwnd={addr:x}");
            return Ok(());
        }

        log::trace!("capturing window ({addr:x})");

        // LAST-GOOD: on capture failure, keep the existing valid preview instead
        // of going blank. A transient failure (cloaked/occluded/transient) must
        // not erase a previously-good thumbnail.
        let image = match capture_frame(window) {
            FrameCapture::Frame(image) => image,
            FrameCapture::Empty { detail } => {
                let has_last_good = self
                    .previews
                    .get(&addr, |wrap| wrap.preview.is_some())
                    .unwrap_or(false);
                // Blank pixels are a capture LIMITATION (transient/cloaked/
                // GPU-only/XAML-composited surface), never an application
                // error. The "New notification" toast alternates between a
                // provider error and an empty "successful" frame; both mean
                // the same thing. Only a normal redirection-surface window
                // that still never produced a frame is worth a WARN.
                if has_last_good || !has_redirection_surface(window) {
                    log::debug!(
                        "thumbnail capture skipped (no capturable pixels) hwnd={:x} title={:?}: {detail} (last_good={has_last_good})",
                        addr,
                        window.title(),
                    );
                } else {
                    log::warn!(
                        "thumbnail capture produced blank/empty frame for hwnd={:x} title={:?}: {detail} (last_good=false)",
                        addr,
                        window.title(),
                    );
                }
                // Blank frames are failures for backoff purposes too: without
                // it the window keeps being retried on every event.
                self.mark_capture_failure(addr);
                return Ok(());
            }
            FrameCapture::Unavailable { detail } => {
                // No capture border, no WGC: a covered or off-screen window has
                // no borderless pixel source. Background windows sit here
                // permanently, so this is debug + backoff, never a WARN.
                log::debug!(
                    "thumbnail capture skipped (no borderless pixels) hwnd={:x} title={:?}: {detail}",
                    addr,
                    window.title(),
                );
                self.mark_capture_failure(addr);
                return Ok(());
            }
            FrameCapture::Failed { detail } => {
                // Uncapturable surface (protected content): skip quietly with
                // backoff — NOT an application error.
                if Self::is_protected_window_error(&detail) {
                    log::debug!(
                        "thumbnail capture skipped (window not capturable) hwnd={:x} title={:?}: {detail}",
                        addr,
                        window.title()
                    );
                    self.mark_capture_failure(addr);
                    return Ok(());
                }
                let has_last_good = self
                    .previews
                    .get(&addr, |wrap| wrap.preview.is_some())
                    .unwrap_or(false);
                log::warn!(
                    "thumbnail capture failed for hwnd={:x} title={:?}: {detail} (last_good={has_last_good})",
                    addr,
                    window.title(),
                );
                // Failure for backoff purposes even when a last-good frame is
                // kept: an uncapturable window must stop being retried, or the
                // queue never drains.
                self.mark_capture_failure(addr);
                if has_last_good {
                    // Keep the last-good frame; do not blank it on a transient failure.
                    return Ok(());
                }
                return Err(detail.into());
            }
        };

        // The capture itself succeeded: reset the per-window failure backoff.
        self.mark_capture_success(addr);

        let shadow = match WindowsApi::shadow_rect(window.hwnd()) {
            Ok(shadow) => shadow,
            // The window closed (or became inaccessible) between the pixel
            // capture and this geometry read. That is a RACE, not a failure:
            // returning Err here logged
            //   ERROR Windows(Error { 0x80070578 "Invalid window handle." })
            //   ERROR Windows(Error { 0x80070005 "Access is denied." })
            // for windows that were simply gone (log showed "Removing: Window"
            // immediately followed by "capturing window") or protected/elevated.
            // The preview keeps its last good frame and the backoff applies.
            Err(err) => {
                self.mark_capture_failure(addr);
                log::debug!(
                    "thumbnail capture skipped (shadow geometry unavailable) hwnd={addr:x}: {err}"
                );
                return Ok(());
            }
        };
        let crop_x = shadow.left.unsigned_abs();
        let crop_y = shadow.top.unsigned_abs();
        let (frame_w, frame_h) = image.dimensions();
        let crop_w =
            frame_w.saturating_sub(shadow.left.unsigned_abs() + shadow.right.unsigned_abs());
        let crop_h =
            frame_h.saturating_sub(shadow.top.unsigned_abs() + shadow.bottom.unsigned_abs());
        if crop_w == 0 || crop_h == 0 {
            // Degenerate shadow/capture geometry: nothing renderable.
            log::debug!(
                "thumbnail capture skipped (empty crop) hwnd={addr:x} title={:?}",
                window.title()
            );
            self.mark_capture_failure(addr);
            return Ok(());
        }

        let cropped: RgbaImage =
            image::imageops::crop_imm(&image, crop_x, crop_y, crop_w, crop_h).to_image();
        let image: RgbaImage = {
            // Aspect-preserving cap: cards render at ≤256 CSS px, so encoding
            // at full size wastes CPU (webp) and IPC bandwidth for nothing.
            let (w, h) = cropped.dimensions();
            let max_dim = w.max(h);
            if max_dim > CAPTURE_MAX_DIMENSION {
                let (nw, nh) = if w >= h {
                    (CAPTURE_MAX_DIMENSION, (h * CAPTURE_MAX_DIMENSION) / w)
                } else {
                    ((w * CAPTURE_MAX_DIMENSION) / h, CAPTURE_MAX_DIMENSION)
                };
                image::imageops::thumbnail(&cropped, nw.max(1), nh.max(1))
            } else {
                cropped
            }
        };

        let colors = sample_edge_colors(&image);

        let image_hash = image_to_hash(&image);

        let mut unchanged = false;
        let mut generation = 0u64;
        let mut reason = CaptureReason::Initial;
        self.previews.get(&addr, |wrap| {
            unchanged = wrap
                .preview
                .as_ref()
                .map(|p| p.hash == image_hash)
                .unwrap_or(false);
            generation = wrap.generation;
            reason = wrap.reason;
        });
        let title = window.title();
        let captured_at = now_millis();

        if unchanged {
            // Same pixels: keep the existing bitmap but refresh the record so
            // it remains the authoritative frame for the new generation.
            self.previews.get(&addr, |wrap| {
                if let Some(preview) = wrap.preview.as_mut() {
                    preview.captured_at_ms = captured_at;
                    preview.title_at_capture = title.clone();
                    preview.generation = generation;
                }
            });
        } else {
            let dynamic = DynamicImage::ImageRgba8(image);
            let webp_bytes = match webp::Encoder::from_image(&dynamic) {
                Ok(encoder) => encoder.encode(75.0),
                Err(err) => {
                    self.mark_capture_failure(addr);
                    return Err(err.to_string().into());
                }
            };
            let data = STANDARD.encode(&*webp_bytes);

            self.previews.get(&addr, |wrap| {
                wrap.preview = Some(UserAppWindowPreview {
                    hash: image_hash.clone(),
                    data,
                    width: dynamic.width(),
                    height: dynamic.height(),
                    captured_at_ms: captured_at,
                    title_at_capture: title.clone(),
                    generation,
                });
            });
            Self::send(WinPreviewEvent::Captured(addr));
        }

        self.previews.get(&addr, |wrap| {
            wrap.colors = Some(colors);
        });
        Self::send(WinPreviewEvent::ColorsUpdated(addr));

        log::debug!(
            "preview capture: hwnd={addr:x} reason={} title=\"{title}\" contentGeneration={generation} previewGeneration={generation} hash={image_hash} capturedAt={captured_at} latencyUs={}",
            reason.as_str(),
            start.elapsed().as_micros()
        );

        Ok(())
    }

    pub fn get_previews(&self) -> HashMap<isize, UserAppWindowPreview> {
        let mut map = HashMap::new();
        self.previews.for_each(|(k, v)| {
            if let Some(preview) = &v.preview {
                map.insert(*k, preview.clone());
            }
        });
        map
    }

    /// Single-window preview (delta broadcast: one capture → one entry).
    pub fn get_preview(&self, addr: isize) -> Option<UserAppWindowPreview> {
        self.previews
            .get(&addr, |wrap| wrap.preview.clone())
            .flatten()
    }

    pub fn get_colors(&self) -> HashMap<isize, UserAppWindowColors> {
        let mut map = HashMap::new();
        self.previews.for_each(|(k, v)| {
            if let Some(colors) = &v.colors {
                map.insert(*k, colors.clone());
            }
        });
        map
    }

    /// Single-window colors (delta broadcast).
    pub fn get_colors_for(&self, addr: isize) -> Option<UserAppWindowColors> {
        self.previews
            .get(&addr, |wrap| wrap.colors.clone())
            .flatten()
    }
}

/// Samples SAMPLING pixels evenly spaced from left to right along the top and bottom rows.
fn sample_edge_colors(image: &RgbaImage) -> UserAppWindowColors {
    let w = image.width();
    let h = image.height();

    let sample_x = |i: usize| -> u32 {
        if SAMPLING <= 1 {
            return 0;
        }
        ((i as u64 * (w as u64 - 1)) / (SAMPLING as u64 - 1)) as u32
    };

    let pixel_to_color = |x: u32, y: u32| -> Color {
        let p = image.get_pixel(x, y);
        Color {
            r: p[0],
            g: p[1],
            b: p[2],
            a: p[3],
        }
    };

    let sample_y = |i: usize| -> u32 {
        if SAMPLING <= 1 {
            return 0;
        }
        ((i as u64 * (h as u64 - 1)) / (SAMPLING as u64 - 1)) as u32
    };

    let top = (0..SAMPLING)
        .map(|i| pixel_to_color(sample_x(i), 0))
        .collect();
    let bottom = (0..SAMPLING)
        .map(|i| pixel_to_color(sample_x(i), h.saturating_sub(1)))
        .collect();
    let left = (0..SAMPLING)
        .map(|i| pixel_to_color(0, sample_y(i)))
        .collect();
    let right = (0..SAMPLING)
        .map(|i| pixel_to_color(w.saturating_sub(1), sample_y(i)))
        .collect();

    UserAppWindowColors {
        top,
        bottom,
        left,
        right,
    }
}

fn image_to_hash(icon_image: &image::RgbaImage) -> String {
    use std::hash::{Hash, Hasher};
    // Hash a fixed 128×128 projection instead of the full frame: the goal is
    // change detection only, and this is ~100× cheaper on large captures.
    let (w, h) = icon_image.dimensions();
    const HASH_SIZE: u32 = 128;
    let thumb = if w > HASH_SIZE || h > HASH_SIZE {
        image::imageops::thumbnail(icon_image, HASH_SIZE, HASH_SIZE)
    } else {
        icon_image.clone()
    };
    let mut hasher = std::hash::DefaultHasher::new();
    thumb.as_raw().hash(&mut hasher);
    format!("{:x}", hasher.finish())
}
