//! Native DWM live thumbnail compositor host for `@seelen/weg-preview`.
//!
//! Instead of blocking group-preview presentation on `PrintWindow` + WebP
//! compression + base64 IPC + Chromium image decoding under CPU/RAM/GPU load,
//! this module maintains a dedicated, click-through native Win32 popup host
//! positioned directly behind `@seelen/weg-preview` and asks Windows DWM
//! (`DwmRegisterThumbnail` / `DwmUpdateThumbnailProperties`) to composite live
//! window thumbnails directly onto it in hardware.
//!
//! Minimized (`IsIconic`) or cloaked windows are omitted from the returned live
//! set so `CardItem.svelte` seamlessly falls back to its cached `BeforeMinimize`
//! WebP bitmap for those cards.

use std::{
    collections::HashMap,
    ffi::c_void,
    mem::size_of,
    sync::{
        LazyLock,
        atomic::{AtomicIsize, Ordering},
        mpsc,
    },
};

use seelen_core::system_state::DwmPreviewSlot;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Dwm::{
                DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
                DWM_TNP_RECTSOURCE, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
                DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_NONE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmGetWindowAttribute,
                DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
                DwmUpdateThumbnailProperties,
            },
            Gdi::{ClientToScreen, CreateSolidBrush, HBRUSH},
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowRect,
            HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, IsIconic, IsWindow, IsWindowVisible,
            LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MSG, PostMessageW, RegisterClassW, SW_HIDE,
            SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
            SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage, WM_APP,
            WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    core::w,
};

const WM_APP_PROCESS: u32 = WM_APP + 0x41;

static HOST_HWND: AtomicIsize = AtomicIsize::new(0);
static LAST_PREVIEW_HWND: AtomicIsize = AtomicIsize::new(0);

enum Command {
    Sync {
        preview_hwnd: isize,
        slots: Vec<DwmPreviewSlot>,
        reply: mpsc::SyncSender<Vec<isize>>,
    },
    Clear,
}

struct HostChannel {
    host_hwnd: isize,
    tx: mpsc::Sender<Command>,
}

static HOST: LazyLock<Option<HostChannel>> = LazyLock::new(spawn_host_thread);

fn spawn_host_thread() -> Option<HostChannel> {
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<HostChannel>>(1);
    let _ = std::thread::Builder::new()
        .name("DwmPreviewHost".into())
        .spawn(move || {
            crate::modules::power_optimization::responsiveness::pin_above_normal_thread();
            run_host_loop(ready_tx);
        });
    ready_rx.recv().ok().flatten()
}

fn run_host_loop(ready_tx: mpsc::SyncSender<Option<HostChannel>>) {
    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let class_name = w!("NaiDwmPreviewHost");
    // Dark graphite backing matching `--nai-shell-graphite: #11151c` (`0x00BBGGRR`).
    let brush: HBRUSH = unsafe { CreateSolidBrush(COLORREF(0x001C_1511)) };

    let arrow_cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(host_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: arrow_cursor,
        hbrBackground: brush,
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let host_hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW,
            class_name,
            w!("NAI Preview Host"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    } {
        Ok(hwnd) => hwnd,
        Err(err) => {
            log::warn!("dwm-preview: failed to create native host window: {err}");
            let _ = ready_tx.send(None);
            return;
        }
    };

    // WS_EX_LAYERED + WS_EX_TRANSPARENT requires SetLayeredWindowAttributes so
    // the OS composites DWM thumbnails cleanly while remaining 100% click-through
    // across threads (preventing cursor/hit-test interception on cold first open).
    unsafe {
        let _ = SetLayeredWindowAttributes(host_hwnd, COLORREF(0), 255, LWA_ALPHA);
    }

    unsafe {
        let no_round = DWMWCP_DONOTROUND;
        let _ = dwm_set_window_attribute(
            host_hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &no_round as *const _ as *const c_void,
            size_of::<windows::Win32::Graphics::Dwm::DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let no_border = DWMWA_COLOR_NONE;
        let _ = dwm_set_window_attribute(
            host_hwnd,
            DWMWA_BORDER_COLOR,
            &no_border as *const _ as *const c_void,
            size_of::<u32>() as u32,
        );
    }

    let (tx, rx) = mpsc::channel::<Command>();
    HOST_HWND.store(host_hwnd.0 as isize, Ordering::Release);
    let _ = ready_tx.send(Some(HostChannel {
        host_hwnd: host_hwnd.0 as isize,
        tx,
    }));

    let mut active: HashMap<isize, isize> = HashMap::new();
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_APP_PROCESS {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        Command::Sync {
                            preview_hwnd,
                            slots,
                            reply,
                        } => {
                            let live = sync_on_host(
                                host_hwnd,
                                HWND(preview_hwnd as _),
                                &slots,
                                &mut active,
                            );
                            let _ = reply.send(live);
                        }
                        Command::Clear => {
                            clear_on_host(host_hwnd, &mut active);
                        }
                    }
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    clear_on_host(host_hwnd, &mut active);
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn dwm_set_window_attribute(
    hwnd: HWND,
    attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE,
    pv: *const c_void,
    cb: u32,
) -> windows::core::Result<()> {
    unsafe { windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, attr, pv, cb) }
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            size_of::<u32>() as u32,
        )
    };
    res.is_ok() && cloaked != 0
}

fn cover_crop_source(src: SIZE, dst_w: i32, dst_h: i32) -> RECT {
    if src.cx <= 0 || src.cy <= 0 || dst_w <= 0 || dst_h <= 0 {
        return RECT {
            left: 0,
            top: 0,
            right: src.cx.max(1),
            bottom: src.cy.max(1),
        };
    }
    let lhs = src.cx as i64 * dst_h as i64;
    let rhs = dst_w as i64 * src.cy as i64;
    if lhs > rhs {
        // Source is wider: match height and crop horizontally centered.
        let crop_w = ((src.cy as i64 * dst_w as i64) / dst_h as i64).clamp(1, src.cx as i64) as i32;
        let x0 = (src.cx - crop_w) / 2;
        RECT {
            left: x0,
            top: 0,
            right: x0 + crop_w,
            bottom: src.cy,
        }
    } else {
        // Source is taller: match width and anchor to top (`object-position: top`).
        let crop_h = ((src.cx as i64 * dst_h as i64) / dst_w as i64).clamp(1, src.cy as i64) as i32;
        RECT {
            left: 0,
            top: 0,
            right: src.cx,
            bottom: crop_h,
        }
    }
}

fn sync_on_host(
    host_hwnd: HWND,
    preview_hwnd: HWND,
    slots: &[DwmPreviewSlot],
    active: &mut HashMap<isize, isize>,
) -> Vec<isize> {
    if preview_hwnd.is_invalid()
        || !unsafe { IsWindow(Some(preview_hwnd)) }.as_bool()
        || !unsafe { IsWindowVisible(preview_hwnd) }.as_bool()
        || slots.is_empty()
    {
        clear_on_host(host_hwnd, active);
        return Vec::new();
    }

    let mut preview_rect = RECT::default();
    if unsafe { GetWindowRect(preview_hwnd, &mut preview_rect) }.is_err() {
        clear_on_host(host_hwnd, active);
        return Vec::new();
    }
    let width = (preview_rect.right - preview_rect.left).max(1);
    let height = (preview_rect.bottom - preview_rect.top).max(1);

    // Map client-relative physical coordinates to host-window client coordinates.
    let mut client_origin = POINT { x: 0, y: 0 };
    let _ = unsafe { ClientToScreen(preview_hwnd, &mut client_origin) };
    let dx = client_origin.x - preview_rect.left;
    let dy = client_origin.y - preview_rect.top;

    // Ensure `@seelen/weg-preview` is raised topmost first, then place the
    // click-through DWM thumbnail host directly behind it asynchronously so
    // cross-thread SetWindowPos never blocks the UI thread or stacks above preview.
    LAST_PREVIEW_HWND.store(preview_hwnd.0 as isize, Ordering::Release);
    unsafe {
        let _ = SetWindowPos(
            preview_hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
        let _ = SetWindowPos(
            host_hwnd,
            Some(preview_hwnd),
            preview_rect.left,
            preview_rect.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
        );
    }

    let mut live_hwnds = Vec::with_capacity(slots.len());
    for slot in slots {
        if slot.hwnd == 0 || slot.hwnd == preview_hwnd.0 as isize {
            continue;
        }
        let src_hwnd = HWND(slot.hwnd as _);
        if !unsafe { IsWindow(Some(src_hwnd)) }.as_bool() || is_window_cloaked(src_hwnd) {
            continue;
        }

        let dst_left = (slot.left + dx).clamp(0, width);
        let dst_top = (slot.top + dy).clamp(0, height);
        let dst_right = (slot.right + dx).clamp(0, width);
        let dst_bottom = (slot.bottom + dy).clamp(0, height);
        let dst_w = dst_right - dst_left;
        let dst_h = dst_bottom - dst_top;
        if dst_w < 8 || dst_h < 8 {
            continue;
        }

        let thumb = match active.get(&slot.hwnd).copied() {
            Some(existing) => existing,
            None => match unsafe { DwmRegisterThumbnail(host_hwnd, src_hwnd) } {
                Ok(handle) => {
                    active.insert(slot.hwnd, handle);
                    handle
                }
                Err(_) => continue,
            },
        };

        let Ok(src_size) = (unsafe { DwmQueryThumbnailSourceSize(thumb) }) else {
            continue;
        };
        if src_size.cx <= 0 || src_size.cy <= 0 {
            continue;
        }
        // Minimized windows without a DWM-retained full surface report a tiny
        // minimized-bar size (~160x28); fall back to cached WebP/icon instead of
        // stretching a titlebar strip.
        if unsafe { IsIconic(src_hwnd) }.as_bool() && (src_size.cx < 220 || src_size.cy < 120) {
            continue;
        }

        let rc_source = cover_crop_source(src_size, dst_w, dst_h);
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT {
                left: dst_left,
                top: dst_top,
                right: dst_right,
                bottom: dst_bottom,
            },
            rcSource: rc_source,
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
        };

        if unsafe { DwmUpdateThumbnailProperties(thumb, &props) }.is_ok() {
            live_hwnds.push(slot.hwnd);
        }
    }

    // Unregister thumbnails that dropped out of the visible/live set.
    active.retain(|hwnd, thumb| {
        if live_hwnds.contains(hwnd) {
            true
        } else {
            unsafe {
                let _ = DwmUnregisterThumbnail(*thumb);
            }
            false
        }
    });

    if live_hwnds.is_empty() {
        clear_on_host(host_hwnd, active);
    }

    live_hwnds
}

fn clear_on_host(host_hwnd: HWND, active: &mut HashMap<isize, isize>) {
    LAST_PREVIEW_HWND.store(0, Ordering::Release);
    for (_, thumb) in active.drain() {
        unsafe {
            let _ = DwmUnregisterThumbnail(thumb);
        }
    }
    unsafe {
        let _ = ShowWindow(host_hwnd, SW_HIDE);
    }
}

/// If `NaiDwmPreviewHost` is currently shown behind `@seelen/weg-preview`, re-place it
/// directly behind the preview window after a topmost z-order restoration pass (e.g. WinUI 3
/// z-order guard) without touching `HOST` if the preview host has never been spawned.
pub fn restack_behind_preview_if_visible() {
    use windows::Win32::UI::WindowsAndMessaging::{SWP_ASYNCWINDOWPOS, SWP_NOMOVE, SWP_NOSIZE};

    let host_addr = HOST_HWND.load(Ordering::Acquire);
    let preview_addr = LAST_PREVIEW_HWND.load(Ordering::Acquire);
    if host_addr == 0 || preview_addr == 0 {
        return;
    }
    let host_hwnd = HWND(host_addr as _);
    let preview_hwnd = HWND(preview_addr as _);
    unsafe {
        if IsWindow(Some(host_hwnd)).as_bool()
            && IsWindowVisible(host_hwnd).as_bool()
            && IsWindow(Some(preview_hwnd)).as_bool()
            && IsWindowVisible(preview_hwnd).as_bool()
        {
            let _ = SetWindowPos(
                host_hwnd,
                Some(preview_hwnd),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

/// Pre-warm the background `NaiDwmPreviewHost` window asynchronously when
/// `@seelen/weg-preview` is created so the very first preview open never pays
/// cold thread/HWND creation overhead or triggers a busy wait cursor.
pub fn warm_host() {
    if HOST_HWND.load(Ordering::Acquire) != 0 {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("DwmPreviewWarm".into())
        .spawn(|| {
            let _ = HOST.as_ref();
        });
}

pub fn sync_thumbnails(preview_hwnd: isize, slots: Vec<DwmPreviewSlot>) -> Vec<isize> {
    if slots.is_empty() {
        clear_thumbnails();
        return Vec::new();
    }
    let Some(host) = HOST.as_ref() else {
        return Vec::new();
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if host
        .tx
        .send(Command::Sync {
            preview_hwnd,
            slots,
            reply: reply_tx,
        })
        .is_err()
    {
        return Vec::new();
    }
    let _ = unsafe { PostMessageW(Some(HWND(host.host_hwnd as _)), WM_APP_PROCESS, WPARAM(0), LPARAM(0)) };
    reply_rx
        .recv_timeout(std::time::Duration::from_millis(80))
        .unwrap_or_default()
}

pub fn clear_thumbnails() {
    let Some(host) = HOST.as_ref() else {
        return;
    };
    if host.tx.send(Command::Clear).is_ok() {
        let _ = unsafe {
            PostMessageW(
                Some(HWND(host.host_hwnd as _)),
                WM_APP_PROCESS,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}
