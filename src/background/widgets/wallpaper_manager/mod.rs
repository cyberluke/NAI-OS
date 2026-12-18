pub mod cli;
pub mod handlers;

use std::sync::{
    Once,
    atomic::{AtomicU64, Ordering},
};

use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{InvalidateRect, UpdateWindow},
    UI::WindowsAndMessaging::{
        FindWindowA, FindWindowExA, GWL_EXSTYLE, GWL_STYLE, HWND_BOTTOM, LWA_ALPHA, PostMessageW,
        SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SetLayeredWindowAttributes, SetParent, SetWindowLongPtrW, SetWindowPos, WS_CAPTION,
        WS_EX_TRANSPARENT,
        WS_CHILDWINDOW, WS_CLIPSIBLINGS, WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_EX_LAYERED,
        WS_EX_NOREDIRECTIONBITMAP, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
        WS_SYSMENU, WS_THICKFRAME,
    },
};

use crate::{
    error::Result,
    pcstr,
    windows_api::{WindowEnumerator, WindowsApi},
};

static WALLPAPER_ATTACH_GEN: AtomicU64 = AtomicU64::new(0);

pub struct DesktopLayerTarget {
    pub parent: HWND,
    pub insert_after: Option<HWND>,
    pub worker_w_to_bottom: Option<HWND>,
    pub raised_desktop: bool,
}

pub struct SeelenWall {}

impl SeelenWall {
    fn setup_desktop_layer() -> Result<()> {
        let progman = unsafe { FindWindowA(pcstr!("Progman"), None)? };
        unsafe { PostMessageW(Some(progman), 0x052C, WPARAM(0xD), LPARAM(0x1))? };
        Ok(())
    }

    fn detect_desktop_target() -> Result<Option<DesktopLayerTarget>> {
        let progman = unsafe { FindWindowA(pcstr!("Progman"), None)? };
        let progman_ex = WindowsApi::get_ex_styles(progman);
        let is_raised_desktop = progman_ex.contains(WS_EX_NOREDIRECTIONBITMAP);

        if is_raised_desktop
            && let Ok(shell_def_view) =
                unsafe { FindWindowExA(Some(progman), None, pcstr!("SHELLDLL_DefView"), None) }
        {
            // CASE 2: Windows 11 24H2+ Raised Desktop (Progman has WS_EX_NOREDIRECTIONBITMAP
            // and directly owns SHELLDLL_DefView + WorkerW). Per Microsoft's raised-desktop
            // contract, parent a WS_EX_LAYERED (alpha=255) child HWND to Progman, z-order it
            // directly below SHELLDLL_DefView, and push WorkerW to HWND_BOTTOM.
            let mut attempts = 0;
            let mut worker_w =
                unsafe { FindWindowExA(Some(progman), None, pcstr!("WorkerW"), None).ok() };
            while worker_w.is_none() && attempts < 10 {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
                worker_w =
                    unsafe { FindWindowExA(Some(progman), None, pcstr!("WorkerW"), None).ok() };
            }
            if worker_w.is_some() {
                return Ok(Some(DesktopLayerTarget {
                    parent: progman,
                    insert_after: Some(shell_def_view),
                    worker_w_to_bottom: worker_w,
                    raised_desktop: true,
                }));
            }
        }

        // CASE 1: Standard Windows 10 / legacy Windows 11 layout
        // WorkerW exists as a top-level sibling after another WorkerW that contains SHELLDLL_DefView
        let mut target: Option<DesktopLayerTarget> = None;
        WindowEnumerator::new().for_each(|current| unsafe {
            if FindWindowExA(Some(current.hwnd()), None, pcstr!("SHELLDLL_DefView"), None).is_ok()
                && let Ok(w) = FindWindowExA(None, Some(current.hwnd()), pcstr!("WorkerW"), None)
            {
                target = Some(DesktopLayerTarget {
                    parent: w,
                    insert_after: None,
                    worker_w_to_bottom: None,
                    raised_desktop: false,
                });
            }
        })?;

        // Fallback Case 2 if Progman owns both SHELLDLL_DefView and WorkerW even without
        // WS_EX_NOREDIRECTIONBITMAP observed on Progman.
        if target.is_none()
            && let Ok(shell_def_view) =
                unsafe { FindWindowExA(Some(progman), None, pcstr!("SHELLDLL_DefView"), None) }
        {
            let worker_w =
                unsafe { FindWindowExA(Some(progman), None, pcstr!("WorkerW"), None).ok() };
            if worker_w.is_some() {
                target = Some(DesktopLayerTarget {
                    parent: progman,
                    insert_after: Some(shell_def_view),
                    worker_w_to_bottom: worker_w,
                    raised_desktop: true,
                });
            }
        }

        Ok(target)
    }

    pub fn ensure_worker_w_bottom(worker_w: HWND) {
        unsafe {
            let _ = SetWindowPos(
                worker_w,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn strip_frame_styles(hwnd: HWND) {
        unsafe {
            let mut style = WindowsApi::get_styles(hwnd);
            style &= !(WS_CAPTION
                | WS_THICKFRAME
                | WS_MINIMIZEBOX
                | WS_MAXIMIZEBOX
                | WS_SYSMENU);
            SetWindowLongPtrW(hwnd, GWL_STYLE, style.0 as isize);

            let mut ex_style = WindowsApi::get_ex_styles(hwnd);
            ex_style &= !(WS_EX_WINDOWEDGE | WS_EX_APPWINDOW);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style.0 as isize);

            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    pub fn try_set_under_desktop_items(hwnd: HWND) -> Result<DesktopLayerTarget> {
        // Sending the "spawn worker" message when a raised WorkerW already exists makes
        // Explorer tear down and recreate it, destroying our webview (SetParent'd into the
        // old one) as a side effect. Only ask Explorer to create it when missing.
        let mut target = Self::detect_desktop_target()?;
        if target.is_none() {
            Self::setup_desktop_layer()?;
            target = Self::detect_desktop_target()?;
        }
        let target = target.ok_or("Desktop wallpaper layer (Progman/WorkerW) not found")?;

        unsafe {
            // Strip top-level popup/chrome flags before applying WS_CHILDWINDOW so Windows
            // honors child window semantics and never keeps WS_CAPTION/WS_POPUP alongside WS_CHILD.
            let mut style = WindowsApi::get_styles(hwnd);
            style &= !(WS_POPUP
                | WS_CAPTION
                | WS_THICKFRAME
                | WS_MINIMIZEBOX
                | WS_MAXIMIZEBOX
                | WS_SYSMENU
                | WS_CLIPSIBLINGS);
            style |= WS_CHILDWINDOW;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style.0 as isize);

            // On Windows 11 Raised Desktop (Progman with WS_EX_NOREDIRECTIONBITMAP),
            // Microsoft requires WS_EX_LAYERED + SetLayeredWindowAttributes(alpha=255) on the
            // child HWND before parenting to Progman so DX blt/DComp composites above WorkerW.
            let mut ex_style = WindowsApi::get_ex_styles(hwnd);
            ex_style &= !(WS_EX_ACCEPTFILES | WS_EX_APPWINDOW | WS_EX_WINDOWEDGE);
            // Clicks on empty desktop areas must pass straight through Wallpaper Manager
            // to Explorer's SHELLDLL_DefView so WebView2 never receives background clicks.
            ex_style |= WS_EX_TRANSPARENT;
            if target.raised_desktop {
                ex_style |= WS_EX_LAYERED;
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style.0 as isize);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            } else {
                ex_style &= !WS_EX_LAYERED;
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style.0 as isize);
            }

            if WindowsApi::get_parent(hwnd).ok() != Some(target.parent) {
                SetParent(hwnd, Some(target.parent))?;
            }
        }

        Ok(target)
    }

    /// Repaints the desktop icons view (`SHELLDLL_DefView`) without calling
    /// `SPI_SETDESKWALLPAPER` (which would cause Explorer to tear down and
    /// recreate `WorkerW`, evicting our wallpaper window).
    pub fn refresh_desktop_view() -> Result<()> {
        unsafe {
            let progman = FindWindowA(pcstr!("Progman"), None)?;
            if let Ok(shell_view) =
                FindWindowExA(Some(progman), None, pcstr!("SHELLDLL_DefView"), None)
            {
                InvalidateRect(Some(shell_view), None, true).ok()?;
                UpdateWindow(shell_view).ok()?;
            }
        }
        Ok(())
    }

    pub fn attach_wallpaper_once(hwnd: HWND) -> Result<()> {
        let rect = WindowsApi::virtual_screen_rect()?;
        let target = Self::try_set_under_desktop_items(hwnd)?;
        let relative_rect = RECT {
            left: 0,
            top: 0,
            right: rect.right - rect.left,
            bottom: rect.bottom - rect.top,
        };
        WindowsApi::set_position(hwnd, target.insert_after, &relative_rect, SWP_FRAMECHANGED)?;
        if let Some(worker_w) = target.worker_w_to_bottom {
            Self::ensure_worker_w_bottom(worker_w);
        }
        if let Err(e) = Self::refresh_desktop_view() {
            log::warn!("Failed to refresh desktop view after wallpaper attach: {e}");
        }
        Ok(())
    }

    pub fn attach_or_retry_wallpaper(hwnd: HWND) -> Result<()> {
        Self::ensure_monitor_change_listener();
        let generation = WALLPAPER_ATTACH_GEN.fetch_add(1, Ordering::AcqRel) + 1;

        if let Err(e) = Self::attach_wallpaper_once(hwnd) {
            log::warn!(
                "Failed to attach to desktop hierarchy: {e}, stripping frame styles and scheduling bounded retry"
            );
            Self::strip_frame_styles(hwnd);
            let rect = WindowsApi::virtual_screen_rect()?;
            WindowsApi::move_window(hwnd, &rect)?;
            WindowsApi::set_position(hwnd, None, &rect, SWP_ASYNCWINDOWPOS | SWP_FRAMECHANGED)?;

            let hwnd_addr = hwnd.0 as isize;
            std::thread::spawn(move || {
                for _ in 0..12 {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if WALLPAPER_ATTACH_GEN.load(Ordering::Acquire) != generation {
                        return;
                    }
                    let hwnd = HWND(hwnd_addr as _);
                    if !WindowsApi::is_window(hwnd) {
                        return;
                    }
                    if Self::attach_wallpaper_once(hwnd).is_ok() {
                        log::info!("Wallpaper manager re-attached to desktop hierarchy on retry");
                        return;
                    }
                }
            });
        }
        Ok(())
    }

    fn live_wallpaper_hwnds() -> Vec<HWND> {
        let mut hwnds = Vec::new();
        crate::widgets::manager::WIDGET_MANAGER.deployments.get(
            &seelen_core::resource::WidgetId::known_wall(),
            |deploy| {
                deploy.pods.for_each(|(_, pod)| {
                    if let Some(addr) = pod.hwnd() {
                        hwnds.push(HWND(addr as _));
                    }
                });
            },
        );
        if hwnds.is_empty() {
            use tauri::Manager;
            let label = crate::widgets::webview::WidgetWebviewLabel::new(
                &seelen_core::resource::WidgetId::known_wall(),
                None,
                None,
            );
            if let Some(win) = crate::app::get_app_handle().get_webview_window(&label.raw)
                && let Ok(h) = win.hwnd()
            {
                hwnds.push(HWND(h.0));
            }
        }
        hwnds
    }

    pub fn reattach_live_wallpapers() {
        for hwnd in Self::live_wallpaper_hwnds() {
            if WindowsApi::is_window(hwnd) {
                if let Err(err) = Self::attach_or_retry_wallpaper(hwnd) {
                    log::warn!("Failed to re-attach wallpaper window on shell recovery: {err}");
                }
            }
        }
    }

    pub fn ensure_monitor_change_listener() {
        static REGISTER: Once = Once::new();
        REGISTER.call_once(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
            let _ = std::thread::Builder::new()
                .name("wallpaper-monitor-reattach".to_owned())
                .spawn(move || {
                    while rx.recv().is_ok() {
                        for hwnd in Self::live_wallpaper_hwnds() {
                            if WindowsApi::is_window(hwnd) {
                                if let Err(err) = Self::attach_or_retry_wallpaper(hwnd) {
                                    log::warn!(
                                        "Failed to re-attach wallpaper window on ViewsChanged: {err}"
                                    );
                                }
                            }
                        }
                    }
                });
            crate::modules::monitors::MonitorManager::subscribe(move |event| {
                if matches!(
                    event,
                    crate::modules::monitors::MonitorManagerEvent::ViewsChanged
                ) {
                    let _ = tx.try_send(());
                }
            });
        });
    }
}
