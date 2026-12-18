//! Borderless window pixel capture.
//!
//! Windows 11 draws a yellow privacy border around every window captured with
//! Windows.Graphics.Capture (WGC) unless the capturing process declares the
//! RESTRICTED `graphicsCaptureWithoutBorder` capability in its package manifest
//! AND the user grants borderless access through
//! `GraphicsCaptureAccess.RequestAccessAsync(GraphicsCaptureAccessKind.Borderless)`.
//! `GraphicsCaptureSession.IsBorderRequired = false` is a documented SILENT
//! no-op without both: the call succeeds, the border still shows. NAI OS holds
//! neither, so WGC can never be a borderless pixel source here — opening a WGC
//! window session means flashing that border around the window the user is
//! working in (it also survived only ~10 frames of a 200 ms pump and mostly
//! produced nothing).
//!
//! Window pixels are therefore read through two BORDERLESS providers:
//!
//! 1. `PrintWindow(PW_RENDERFULLCONTENT)` — works for plain Win32 windows *and*
//!    for Chromium/Electron windows that carry `WS_EX_NOREDIRECTIONBITMAP`
//!    (verified on VS Code Insiders: full, sharp, 100% visible frame), and it
//!    never draws a capture border.
//! 2. A GDI `BitBlt` of the composed desktop, cropped to the window's outer
//!    rect — used when PrintWindow yields a blank frame, provided the window is
//!    on screen and unobstructed. Also borderless, and it does not ask the
//!    target window to render, so it cannot hitch the app the user is typing in.
//!
//! Reintroducing WGC would reintroduce the border. Do not.

use image::RgbaImage;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HDC, HBITMAP, ReleaseDC, SRCCOPY,
        SelectObject,
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetSystemMetrics, GetWindowThreadProcessId, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WindowFromPoint,
        },
    },
};

use crate::{
    error::Result,
    windows_api::{MonitorEnumerator, WindowsApi, window::Window},
};

/// Provider labels are reported in receipts and logs; they must name the real
/// backend instead of pretending every frame came from one API.
pub const BACKEND_PRINTWINDOW: &str = "printwindow";
pub const BACKEND_DESKTOP_CROP: &str = "desktop-bitblt";

/// A captured window frame together with the provider that produced it.
pub struct WindowFrame {
    pub image: RgbaImage,
    pub backend: &'static str,
}

/// Captures a SPECIFIC physical monitor by its stable id — the "share screen X"
/// path must show THAT screen's actual windows, not Screen 1 or only the
/// wallpaper (review P1). The old screen path captured the first "desktop"
/// HWND (the WorkerW union of ALL monitors), which looked like the primary
/// monitor. This crops the full virtual-desktop capture to the chosen monitor's
/// physical rect, which is correct even when a monitor sits left or above the
/// primary (negative physical coordinates). The virtual-desktop read is a plain
/// GDI BitBlt, so no capture border is ever drawn.
pub fn capture_monitor_by_id(monitor_id: &str) -> Result<RgbaImage> {
    let monitor = MonitorEnumerator::enumerate_win32()?
        .into_iter()
        .find(|m| {
            m.stable_id()
                .map(|id| id.0.as_str() == monitor_id)
                .unwrap_or(false)
        })
        .ok_or_else(|| "NPILOT_MONITOR_NOT_FOUND".to_string())?;
    let rect = monitor.rect()?;
    let w = (rect.right - rect.left) as usize;
    let h = (rect.bottom - rect.top) as usize;
    if w == 0 || h == 0 {
        return Err("NPILOT_SCREEN_UNAVAILABLE".into());
    }

    // Full virtual-desktop capture in PHYSICAL pixels (`capture_display` sets
    // per-monitor DPI awareness internally). The buffer's pixel at (0,0)
    // corresponds to the virtual screen's top-left origin
    // (SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN), NOT monitor coordinate (0,0) —
    // so translate the monitor's physical rect into buffer space before
    // cropping.
    let buf = win_screenshot::capture::capture_display()?;
    let ox = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) } as i64;
    let oy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) } as i64;
    let sx = ((rect.left as i64) - ox).max(0) as usize;
    let sy = ((rect.top as i64) - oy).max(0) as usize;
    if sx + w > buf.width as usize || sy + h > buf.height as usize {
        return Err("NPILOT_SCREEN_UNAVAILABLE".into());
    }

    // `capture_display` yields 32-bpp RGBA (BGR swapped), top-down, so rows are
    // contiguous R,G,B,A. Crop just the monitor's region.
    let line = buf.width as usize * 4;
    let mut out = vec![0u8; w * h * 4];
    for row in 0..h {
        let src = (sy + row) * line + sx * 4;
        let dst = row * w * 4;
        out[dst..dst + w * 4].copy_from_slice(&buf.pixels[src..src + w * 4]);
    }

    let image = RgbaImage::from_raw(w as u32, h as u32, out).ok_or("NPILOT_CAPTURE_FAILED")?;
    Ok(image)
}

/// Borderless provider 1: `PrintWindow(PW_RENDERFULLCONTENT)`.
///
/// Returns the window's OUTER rect (GetWindowRect) geometry, which is what the
/// preview pipeline expects before it crops the DWM shadow margins. Chromium
/// windows report `WS_EX_NOREDIRECTIONBITMAP` yet still answer PrintWindow with
/// a complete frame, so callers must NOT skip this provider based on that
/// extended style (that skip is what forced the old WGC fallback).
pub fn capture_window_printwindow(hwnd: isize) -> Result<RgbaImage> {
    let buffer = win_screenshot::prelude::capture_window(hwnd)?;
    RgbaImage::from_raw(buffer.width, buffer.height, buffer.pixels)
        .ok_or_else(|| "printwindow returned an inconsistent buffer".into())
}

/// Borderless provider chain: PrintWindow, then the on-screen desktop crop for
/// windows PrintWindow cannot render (blank frame / provider error) but whose
/// pixels are still visible and unobstructed.
pub fn capture_window_borderless(hwnd: isize) -> Result<WindowFrame> {
    let primary = match capture_window_printwindow(hwnd) {
        Ok(image) => {
            if is_valid_image_content(&image) {
                return Ok(WindowFrame {
                    image,
                    backend: BACKEND_PRINTWINDOW,
                });
            }
            "printwindow: blank frame".to_string()
        }
        Err(error) => format!("printwindow: {error}"),
    };

    match capture_window_from_screen(hwnd) {
        Ok(image) => {
            if is_valid_image_content(&image) {
                Ok(WindowFrame {
                    image,
                    backend: BACKEND_DESKTOP_CROP,
                })
            } else {
                Err(format!("{primary}; desktop crop: blank frame").into())
            }
        }
        Err(error) => Err(format!("{primary}; desktop crop: {error}").into()),
    }
}

/// Whether the on-screen desktop crop is currently a faithful source for this
/// window: visible, uncloaked, on screen, and not covered by another window.
/// Previews use it to tell "no pixels are reachable without the Windows 11
/// capture border" (normal for a background window) apart from a real provider
/// failure.
pub fn is_desktop_crop_available(window: &Window) -> bool {
    if !window.is_window() || !window.is_visible() || window.is_minimized() || window.is_cloaked() {
        return false;
    }
    match WindowsApi::get_inner_window_rect(window.hwnd()) {
        Ok(inner) => is_unobstructed(window.hwnd(), inner),
        Err(_) => false,
    }
}

/// Borderless provider 2: the composed desktop, cropped to the window's outer
/// rect. Requires the window to be visible on screen and unobstructed — an
/// occluded crop would silently show whatever covers it.
pub fn capture_window_from_screen(hwnd: isize) -> Result<RgbaImage> {
    let window = Window::from(hwnd);
    if !is_desktop_crop_available(&window) {
        return Err("window is covered, off screen or not visible".into());
    }
    let outer = WindowsApi::get_outer_window_rect(window.hwnd())?;
    capture_rect(outer)
}

/// Whether a desktop crop of `inner` would show this window's own pixels.
///
/// Samples a 3x3 grid at 1/6, 3/6 and 5/6 of the visible frame (away from
/// rounded corners and resize borders, where WindowFromPoint is unreliable) and
/// requires every point to resolve to the window. The grid's 1/6 margins keep
/// the always-on-top NAI dock/toolbar out of the decision while still rejecting
/// a window covered by another application.
fn is_unobstructed(hwnd: HWND, inner: RECT) -> bool {
    let virtual_left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let virtual_top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let virtual_right = virtual_left + unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let virtual_bottom = virtual_top + unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

    let width = inner.right - inner.left;
    let height = inner.bottom - inner.top;
    if width <= 0
        || height <= 0
        || inner.left < virtual_left
        || inner.top < virtual_top
        || inner.right > virtual_right
        || inner.bottom > virtual_bottom
    {
        return false;
    }

    for step_y in [1, 3, 5] {
        for step_x in [1, 3, 5] {
            let point = POINT {
                x: inner.left + width * step_x / 6,
                y: inner.top + height * step_y / 6,
            };
            let at = unsafe { WindowFromPoint(point) };
            if at.0.is_null() {
                return false;
            }
            let root = unsafe { GetAncestor(at, GA_ROOT) };
            if root == hwnd {
                continue;
            }
            // NAI OS' own overlays (N-Pilot flyout, dock, toolbar, launcher)
            // are chrome, not content: when the user explicitly asks to read a
            // window that sits behind them, the window is still on screen and
            // its pixels are real. Treating our own windows as obstruction made
            // the desktop crop bail out, PrintWindow returned a blank frame for
            // the same window, and OCR reported NPILOT_OCR_EMPTY on a perfectly
            // visible foreground window.
            if is_own_process_window(root) {
                continue;
            }
            return false;
        }
    }
    true
}

/// Whether `hwnd` belongs to THIS process (NAI OS own chrome: flyout, dock,
/// toolbar, launcher, dashboard).
fn is_own_process_window(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid != 0 && pid == std::process::id()
}
/// Reads `rect` from the composed desktop into an image of the rect's full size.
///
/// `rect` may stick out of the virtual screen (a maximized window's invisible
/// border does), so only the on-screen intersection is blitted and the rest of
/// the canvas stays transparent; the preview pipeline's shadow crop removes
/// those margins anyway.
fn capture_rect(rect: RECT) -> Result<RgbaImage> {
    // Pin physical pixels on the calling thread: GetWindowRect/DWM bounds are
    // physical, and the screen DC is physical, so a DPI-virtualized worker
    // thread would silently mix logical coordinates in.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let full_width = rect.right - rect.left;
    let full_height = rect.bottom - rect.top;
    if full_width <= 0 || full_height <= 0 {
        return Err("empty window rect".into());
    }

    let virtual_left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let virtual_top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let virtual_right = virtual_left + unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let virtual_bottom = virtual_top + unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let visible = RECT {
        left: rect.left.max(virtual_left),
        top: rect.top.max(virtual_top),
        right: rect.right.min(virtual_right),
        bottom: rect.bottom.min(virtual_bottom),
    };
    let visible_width = visible.right - visible.left;
    let visible_height = visible.bottom - visible.top;
    if visible_width <= 0 || visible_height <= 0 {
        return Err("window is off screen".into());
    }

    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Err("GetDC failed".into());
    }
    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    let bitmap = unsafe { CreateCompatibleBitmap(screen, visible_width, visible_height) };
    if memory.is_invalid() || bitmap.is_invalid() {
        if !bitmap.is_invalid() {
            let _ = unsafe { DeleteObject(bitmap.into()) };
        }
        if !memory.is_invalid() {
            let _ = unsafe { DeleteDC(memory) };
        }
        let _ = unsafe { ReleaseDC(None, screen) };
        return Err("GDI allocation failed".into());
    }

    let previous = unsafe { SelectObject(memory, bitmap.into()) };
    let blitted =
        unsafe { BitBlt(memory, 0, 0, visible_width, visible_height, Some(screen), visible.left, visible.top, SRCCOPY) };
    unsafe { SelectObject(memory, previous) };

    let captured = match blitted {
        Ok(()) => read_bitmap(memory, bitmap, visible_width, visible_height),
        Err(error) => Err(format!("BitBlt failed: {error}")),
    };

    unsafe {
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        let _ = ReleaseDC(None, screen);
    }

    let pixels = captured?;
    let mut canvas = vec![0u8; full_width as usize * full_height as usize * 4];
    let offset_x = (visible.left - rect.left) as usize;
    let offset_y = (visible.top - rect.top) as usize;
    for row in 0..visible_height as usize {
        let source = row * visible_width as usize * 4;
        let target = ((offset_y + row) * full_width as usize + offset_x) * 4;
        let source_row = &pixels[source..source + visible_width as usize * 4];
        let target_row = &mut canvas[target..target + visible_width as usize * 4];
        for (index, pixel) in source_row.as_chunks::<4>().0.iter().enumerate() {
            target_row[index * 4] = pixel[2];
            target_row[index * 4 + 1] = pixel[1];
            target_row[index * 4 + 2] = pixel[0];
            target_row[index * 4 + 3] = 255;
        }
    }

    RgbaImage::from_raw(full_width as u32, full_height as u32, canvas)
        .ok_or_else(|| "desktop crop produced an inconsistent buffer".into())
}

/// `GetDIBits` into a top-down 32-bpp BGRA buffer. The bitmap must already be
/// deselected from the DC.
fn read_bitmap(memory: HDC, bitmap: HBITMAP, width: i32, height: i32) -> std::result::Result<Vec<u8>, String> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative: top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buffer = vec![0u8; width as usize * height as usize * 4];
    let copied = unsafe {
        GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if copied == 0 {
        return Err("GetDIBits failed".to_string());
    }
    Ok(buffer)
}

/// Validate a captured frame has real, non-trivial content. A "successful"
/// capture can still produce a blank frame for GPU-accelerated
/// (Electron/Chromium), XAML/DirectComposition or cloaked windows. Rejects:
/// 0x0, all-black, and fully-transparent frames.
///
/// Scans the buffer with a cap on samples instead of an 8x8 grid: a coarse grid
/// missed thin content (a toast's icon, a 1-px border) and reported a real
/// frame as blank. Only "no visible pixel at all" counts as blank, so a dark
/// themed window is never rejected.
pub fn is_valid_image_content(image: &RgbaImage) -> bool {
    const MAX_SAMPLES: usize = 64 * 1024;
    /// A frame is considered blank unless it has at least this many visible,
    /// non-black pixels among the samples.
    const MIN_CONTENT_PIXELS: usize = 16;

    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return false;
    }

    let total = width as usize * height as usize;
    let stride = (total / MAX_SAMPLES).max(1);
    // Tiny surfaces cannot provide 16 samples: require a proportional part of
    // them instead (a real 2x2 window with two visible pixels is not blank).
    let min_content = (total / 4).clamp(1, MIN_CONTENT_PIXELS);
    let raw = image.as_raw();

    let mut non_trivial = 0usize;
    let mut index = 0usize;
    while index < total {
        let offset = index * 4;
        let (red, green, blue, alpha) = (
            raw[offset],
            raw[offset + 1],
            raw[offset + 2],
            raw[offset + 3],
        );
        // non-trivial: visible (alpha) and not pure black
        if alpha > 8 && (red > 8 || green > 8 || blue > 8) {
            non_trivial += 1;
            if non_trivial >= min_content {
                return true;
            }
        }
        index += stride;
    }
    false
}
