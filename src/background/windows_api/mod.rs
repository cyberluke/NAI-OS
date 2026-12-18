pub mod app_bar;
mod com;
mod devices;
pub mod dock_apps;
pub mod event_window;
pub mod input;
mod iterator;
pub mod monitor;
pub mod process;
pub mod string_utils;
pub mod types;
pub mod undocumented;
pub mod window;

pub use app_bar::*;
pub use com::*;
pub use devices::*;
pub use iterator::*;

use itertools::Itertools;
use process::ProcessInformationFlag;
use string_utils::WindowsString;
use widestring::U16CStr;
use windows_core::{Interface, Owned, RuntimeType};
use windows_future::{AsyncStatus, IAsyncOperation};

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsString, c_void},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{LazyLock, atomic::AtomicBool},
    thread::sleep,
    time::Duration,
};

static ENV_DIRTY: AtomicBool = AtomicBool::new(true);

static APPS_ACTIVATOR_COM: LazyLock<Option<ComThread<IApplicationActivationManager>>> =
    LazyLock::new(|| {
        match ComThread::spawn("NaiAppsActivator", || unsafe {
            Ok(CoCreateInstance(
                &ApplicationActivationManager,
                None,
                CLSCTX_LOCAL_SERVER,
            )?)
        }) {
            Ok(com) => Some(com),
            Err(err) => {
                log::warn!("Failed to spawn NaiAppsActivator STA COM thread: {err:?}");
                None
            }
        }
    });

use windows::{
    ApplicationModel::AppInfo,
    Storage::Streams::{
        DataReader, DataWriter, IRandomAccessStreamReference, IRandomAccessStreamWithContentType,
        InMemoryRandomAccessStream, RandomAccessStreamReference,
    },
    Wdk::System::{
        SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS},
        SystemServices::PROCESS_EXTENDED_BASIC_INFORMATION,
        Threading::{NtQueryInformationProcess, ProcessBasicInformation},
    },
    Win32::{
        Foundation::{
            GetLastError, HANDLE, HMODULE, HWND, LPARAM, LRESULT, LUID, MAX_PATH, POINT, RECT,
            STATUS_SUCCESS, SetLastError, UNICODE_STRING, WIN32_ERROR, WPARAM,
        },
        Graphics::{
            Dwm::{
                DWM_CLOAKED_APP, DWM_CLOAKED_INHERITED, DWM_CLOAKED_SHELL, DWMWA_BORDER_COLOR,
                DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED,
                DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, DWMWA_WINDOW_CORNER_PREFERENCE,
                DWMWINDOWATTRIBUTE, DwmGetWindowAttribute, DwmSetWindowAttribute,
            },
            Gdi::{
                EnumDisplayMonitors, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY,
                MONITORENUMPROC, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
            },
        },
        Security::{
            AdjustTokenPrivileges,
            Authentication::Identity::{EXTENDED_NAME_FORMAT, GetUserNameExW},
            GetTokenInformation, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
            TokenElevation,
        },
        Storage::{
            EnhancedStorage::{
                PKEY_AppUserModel_ID, PKEY_AppUserModel_PreventPinning,
                PKEY_AppUserModel_RelaunchCommand, PKEY_AppUserModel_RelaunchDisplayNameResource,
                PKEY_AppUserModel_RelaunchIconResource, PKEY_AppUserModel_ToastActivatorCLSID,
                PKEY_FileDescription,
            },
            FileSystem::{QueryDosDeviceW, WIN32_FIND_DATAW},
        },
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, CLSCTX_SERVER, CoCreateInstance, CoTaskMemFree, IDispatch,
                IPersistFile, IServiceProvider, STGM_READ,
            },
            Environment::ExpandEnvironmentStringsW,
            LibraryLoader::GetModuleHandleW,
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS, SetSuspendState},
            RemoteDesktop::ProcessIdToSessionId,
            Shutdown::{EXIT_WINDOWS_FLAGS, ExitWindowsEx, LockWorkStation, SHUTDOWN_REASON},
            SystemInformation::{COMPUTER_NAME_FORMAT, GetComputerNameExW},
            Threading::{
                AttachThreadInput, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
                OpenProcess, OpenProcessToken, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
            Variant::VARIANT,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Shell::{
                AO_NONE, ApplicationActivationManager, BHID_EnumItems, CSIDL_DESKTOP,
                DefSubclassProc, FOLDERID_System, IApplicationActivationManager, IEnumShellItems,
                IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellItem2, IShellLinkW,
                IShellWindows, ITaskbarList, IVirtualDesktopManager, KF_FLAG_DEFAULT,
                PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreForWindow},
                RemoveWindowSubclass, SHCreateItemFromParsingName, SHELLEXECUTEINFOW,
                SHGetKnownFolderItem, SHGetKnownFolderPath, SHLoadIndirectString,
                SID_STopLevelBrowser, SIGDN_NORMALDISPLAY, SVGIO_BACKGROUND, SWC_DESKTOP,
                SWFO_NEEDDISPATCH, SetWindowSubclass, ShellExecuteExW, ShellLink, ShellWindows,
                TaskbarList, VirtualDesktopManager,
            },
            WindowsAndMessaging::{
                ASFW_ANY, AllowSetForegroundWindow, DispatchMessageW, EnumWindows, FindWindowExW,
                GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetDesktopWindow,
                GetForegroundWindow, GetParent, GetPropW, GetWindow, GetWindowInfo, GetWindowLongW,
                GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_BROADCAST,
                IsIconic, IsWindow, IsWindowVisible, IsZoomed, MSG, PM_REMOVE, PeekMessageW,
                PostMessageW, RegisterWindowMessageW, SET_WINDOW_POS_FLAGS, SHOW_WINDOW_CMD,
                SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPI_SETWORKAREA, SPIF_SENDCHANGE,
                SPIF_UPDATEINIFILE, STYLESTRUCT, SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
                SendMessageW, SendNotifyMessageW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
                ShowWindowAsync, SwitchToThisWindow, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                SystemParametersInfoW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
                WINDOWINFO, WM_APP, WM_DPICHANGED,
                WM_NCDESTROY, WM_SETTINGCHANGE, WM_STYLECHANGING, WS_CAPTION, WS_EX_NOACTIVATE,
                WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SIZEBOX, WS_SYSMENU, WS_THICKFRAME,
            },
        },
    },
    core::{BSTR, GUID, PCWSTR},
};

use crate::{
    error::{Result, WindowsResultExt},
    hook::HookManager,
    windows_api::window::{Window, event::WinEvent},
};

#[macro_export]
macro_rules! pcstr {
    ($s:literal) => {
        windows::core::s!($s)
    };
}

#[macro_export]
macro_rules! pcwstr {
    ($s:literal) => {
        windows::core::w!($s)
    };
}

#[macro_export]
macro_rules! hstring {
    ($s:literal) => {
        windows::core::h!($s)
    };
}

/// Allowed gap when matching a window against its monitor: Electron/Chromium apps adjust their
/// rect by 1px on focus loss (borderless-maximized mode).
const FULLSCREEN_TOLERANCE: i32 = 1;

pub struct WindowsApi {}
impl WindowsApi {
    /// Blocks the calling thread until `op` completes, like `.join()`, but pumps
    /// the thread's window message queue while waiting instead of doing a plain
    /// `WaitForSingleObject`.
    ///
    /// Needed specifically for reading the *live* clipboard `DataPackageView`
    /// (see `clipboard::get_content_from_view`): its data may be served by
    /// another process' `DataPackage`, in which case completion is marshaled
    /// back to our STA thread via a window message. `IAsyncOperation::join()`
    /// waits for that with a raw `WaitForSingleObject`, which never dispatches
    /// the message — so on an STA thread that isn't otherwise pumping (e.g. one
    /// created with `Com::run_with_context` for a single one-off call), it
    /// deadlocks forever.
    ///
    /// Most other WinRT async calls in this codebase complete synchronously
    /// (in-process, local data) and don't need this — use plain `.join()` for
    /// those; reach for this only when profiling/testing shows the same
    /// cross-process-completion deadlock.
    pub fn join_pumped<T: RuntimeType + 'static>(op: &IAsyncOperation<T>) -> Result<T> {
        loop {
            if op.Status()? != AsyncStatus::Started {
                return Ok(op.GetResults()?);
            }
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    pub fn module_handle_w() -> Result<HMODULE> {
        Ok(unsafe { GetModuleHandleW(None) }?)
    }

    pub fn enum_display_monitors(
        callback: MONITORENUMPROC,
        callback_data_address: isize,
    ) -> Result<()> {
        unsafe {
            EnumDisplayMonitors(None, None, callback, LPARAM(callback_data_address))
                .ok()
                .filter_fake_error()?;
        }
        Ok(())
    }

    pub fn send_message(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> Result<isize> {
        let result =
            unsafe { SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) };
        Ok(result.0)
    }

    pub fn post_message(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> Result<()> {
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam))? };
        Ok(())
    }

    pub fn get_monitor_scale_factor(hmonitor: HMONITOR) -> Result<f64> {
        let mut dpi_x: u32 = 0;
        let mut _dpi_y: u32 = 0;
        unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut _dpi_y)? };
        // 96 is the default DPI value on Windows
        Ok(dpi_x as f64 / 96_f64)
    }

    /// Behaviour is undefined if an invalid HWND is given
    /// https://docs.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid
    pub fn window_thread_process_id(hwnd: HWND) -> (u32, u32) {
        let mut process_id: u32 = 0;

        let thread_id = unsafe {
            GetWindowThreadProcessId(hwnd, Option::from(std::ptr::addr_of_mut!(process_id)))
        };

        (process_id, thread_id)
    }

    pub fn find_window(
        parent: Option<HWND>,
        after: Option<HWND>,
        title: Option<String>,
        class: Option<impl Into<String>>,
    ) -> Result<HWND> {
        let title = WindowsString::from(title.unwrap_or_default());
        let class = WindowsString::from(class.map(Into::into).unwrap_or_default());
        let found = unsafe {
            FindWindowExW(
                parent,
                after,
                if class.is_empty() {
                    PCWSTR::null()
                } else {
                    class.as_pcwstr()
                },
                if title.is_empty() {
                    PCWSTR::null()
                } else {
                    title.as_pcwstr()
                },
            )
        }?;
        Ok(found)
    }

    pub fn current_process() -> HANDLE {
        unsafe { GetCurrentProcess() }
    }

    pub fn current_process_id() -> u32 {
        unsafe { GetCurrentProcessId() }
    }

    #[allow(dead_code)]
    pub fn current_thread_id() -> u32 {
        unsafe { GetCurrentThreadId() }
    }

    pub fn current_session_id() -> u32 {
        let process_id = Self::current_process_id();
        let mut session_id = 0;
        // this should never fail for own process
        unsafe { ProcessIdToSessionId(process_id, &mut session_id).expect("Can't get session id") };
        session_id
    }

    pub fn is_window(hwnd: HWND) -> bool {
        unsafe { IsWindow(Some(hwnd)) }.into()
    }

    pub fn is_window_visible(hwnd: HWND) -> bool {
        unsafe { IsWindowVisible(hwnd) }.into()
    }

    pub fn is_iconic(hwnd: HWND) -> bool {
        unsafe { IsIconic(hwnd) }.into()
    }

    pub fn is_zoomed(hwnd: HWND) -> bool {
        unsafe { IsZoomed(hwnd) }.into()
    }

    /// Returns true for both native maximized windows and borderless windows
    /// that occupy their monitor's current work area (not the bare monitor,
    /// because the `@seelen/fancy-toolbar` reserves a strip via AppBar and a
    /// maximized window legitimately stops at that work area's edge).
    pub fn is_maximized(hwnd: HWND) -> bool {
        if Self::is_zoomed(hwnd) {
            return true;
        }

        if !Self::is_window_visible(hwnd) || Self::is_iconic(hwnd) {
            return false;
        }

        let work_area = match Self::monitor_work_area(Self::monitor_from_window(hwnd)) {
            Ok(rect) => rect,
            Err(_) => return false,
        };
        let window_rect = match Self::get_inner_window_rect(hwnd) {
            Ok(rect) => rect,
            Err(_) => return false,
        };

        const TOLERANCE: i32 = 2;
        window_rect.left <= work_area.left + TOLERANCE
            && window_rect.top <= work_area.top + TOLERANCE
            && window_rect.right >= work_area.right - TOLERANCE
            && window_rect.bottom >= work_area.bottom - TOLERANCE
    }

    /// Re-apply maximize to every maximized window that currently lives on the
    /// given monitor. Called right after an AppBar (`@seelen/fancy-toolbar`,
    /// `@seelen/weg`) registers or resizes, because Windows does not always
    /// re-size an ALREADY-maximized window to the new work area — it keeps the
    /// stale pre-toolbar rect, which is exactly the "maximized window stays
    /// smaller than the screen and sits under the toolbar" regression after an
    /// update/restart.
    ///
    /// NOTE: it is NOT enough to re-send `SW_MAXIMIZE` to an already-zoomed
    /// window — `ShowWindow(SW_MAXIMIZE)` is a no-op once the window is already
    /// maximized, so Windows leaves it at the stale rect instead of snapping it
    /// to the current work area. To actually re-lay it out we first restore and
    /// then re-maximize, which forces Windows to re-read the current work area
    /// and place the window just below the toolbar's reserved strip.
    pub fn re_maximize_windows_on_monitor(hmonitor: HMONITOR) {
        /// Win32 `EnumWindows` callback: re-snap every zoomed window that lives on
        /// the monitor passed via `lparam` (the `HMONITOR` handle).
        unsafe extern "system" fn rezoom_proc(hwnd: HWND, lparam: LPARAM) -> windows_core::BOOL {
            let target = HMONITOR(lparam.0 as *mut core::ffi::c_void);
            if let Ok(rect) = WindowsApi::get_inner_window_rect(hwnd) {
                // Skip zero-sized (owner/helper) windows and any window on a
                // different monitor than the resized AppBar.
                if rect.right > rect.left && rect.bottom > rect.top {
                    if WindowsApi::monitor_from_window(hwnd).0 == target.0 && WindowsApi::is_zoomed(hwnd)
                    {
                        // Non-unhiding re-snap (see snap_maximized_to_work_area).
                        let _ = WindowsApi::snap_maximized_to_work_area(hwnd, target);
                    }
                }
            }
            true.into() // keep enumerating
        }

        // SAFETY: EnumWindows is a plain callback enumeration; the monitor
        // handle is passed by value through `lparam` (cast to isize). A
        // failure only means no window was re-snapped, which the per-maximize
        // hook and the next sweep will retry.
        let _ = unsafe { EnumWindows(Some(rezoom_proc), LPARAM(hmonitor.0 as isize)) };
    }

    /// Background safety net: maximized windows must never sit under the
    /// Dock/toolbar, even when they maximize themselves without a
    /// `SystemMoveSizeEnd` hook (games, Electron custom frames, UWP, restored
    /// sessions) or when they were maximized before the AppBar registered.
    /// The sweep only touches native-zoomed windows whose VISIBLE frame
    /// overflows the work area, so it never fights fullscreen or snapped windows.
    /// Started once from app setup.
    pub fn start_work_area_watchdog() {
        // Disabled per user request: polling every 5 seconds eats system resources.
        // Windows are snapped on maximize events and upon bar registration.
    }

    /// Re-snap ONE maximized window to its monitor's current work area WITHOUT
    /// momentarily un-hiding it. Used by both the AppBar-registration sweep and
    /// the per-maximize hook so the maximise-under-toolbar overflow and the
    /// Chromium grey-frame (from restore→maximize) are both fixed consistently.
    ///
    /// Returns `true` when the window was re-snapped (i.e. it was indeed at a
    /// stale rect that had to move); `false` if it was already at the work area,
    /// wasn't maximized, or the snap could not run.
    pub fn snap_maximized_to_work_area(hwnd: HWND, hmonitor: HMONITOR) -> bool {
        if !Self::is_zoomed(hwnd) {
            return false;
        }
        // UWP `ApplicationFrameWindow` windows (System Settings, Sound Settings,
        // Realtek Audio Console, DTS) shift `ApplicationFrameTitleBarWindow` over
        // their client area (breaking mouse hover/clicks) whenever
        // `SetWindowPlacement` + `SetWindowPos(..., SWP_FRAMECHANGED)` is called
        // directly. Never rewrite their frame/placement here; if they already
        // match the work area return immediately, and otherwise leave DWM to
        // manage the UWP frame natively without `SWP_FRAMECHANGED`.
        let is_uwp_frame = crate::windows_api::window::Window::from(hwnd.0 as isize)
            .is_frame()
            .unwrap_or(false);
        if is_uwp_frame || Self::window_matches_work_area(hwnd, hmonitor) {
            return false;
        }
        let Ok(work) = Self::monitor_work_area(hmonitor) else {
            return false;
        };
        let Ok(outer) = Self::get_outer_window_rect(hwnd) else {
            return false;
        };
        let vis = Self::get_dwm_extended_frame(hwnd).unwrap_or(outer);
        let pad_left = (vis.left - outer.left).clamp(0, 32);
        let pad_top = (vis.top - outer.top).clamp(0, 32);
        let pad_right = (outer.right - vis.right).clamp(0, 32);
        let pad_bottom = (outer.bottom - vis.bottom).clamp(0, 32);

        // Resize the maximized window in-place to `work_area` plus its exact DWM
        // invisible resize border (`pad_*`) WITHOUT calling `ShowWindow(SW_SHOWNORMAL)`
        // or `SetWindowPlacement`. Transitioning through `SW_SHOWNORMAL` causes
        // custom-frame Electron/WebView2 windows (`Antigravity IDE`, `Spark Desktop`)
        // to latch a restored non-client titlebar offset in DirectComposition.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                work.left - pad_left,
                work.top - pad_top,
                (work.right - work.left) + pad_left + pad_right,
                (work.bottom - work.top) + pad_top + pad_bottom,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
        };
        true
    }

    /// Whether an already-maximized window already occupies its monitor's current
    /// work area (within a small tolerance), so `re_maximize_windows_on_monitor`
    /// does not needlessly restore-then-maximize a window that is correctly
    /// snapping to the toolbar's reserved strip already.
    ///
    /// Compares the OUTER rect (`GetWindowRect`), not the inner client rect: for
    /// a window with non-client chrome (a title bar / borders) the inner rect is
    /// inset from the work area, so comparing the inner rect would wrongly think
    /// it is NOT maximized and restore-then-maximize it on every AppBar
    /// registration (a visible flicker). The maximized placement is the outer
    /// rect, which lands on `rcWork`.
    pub fn window_matches_work_area(hwnd: HWND, hmonitor: HMONITOR) -> bool {
        let Ok(work_area) = Self::monitor_work_area(hmonitor) else {
            return false;
        };
        let Ok(rect) = Self::get_outer_window_rect(hwnd) else {
            return false;
        };
        // A maximized window's OUTER rect is the work area expanded by its
        // (invisible) resize frame: roughly -8..+8 px per edge at 100 % and up
        // to ~16 px at 200 %. The old check only required the window to COVER
        // the work area (`right >=` / `bottom >=`), so a window still maximized
        // to the PRE-reservation full screen — i.e. overflowing 96 px under the
        // dock — counted as "already snapped" and was never corrected. Compare
        // every edge with a bounded frame tolerance instead.
        const FRAME_TOLERANCE: i32 = 24;
        (rect.left - work_area.left).abs() <= FRAME_TOLERANCE
            && (rect.top - work_area.top).abs() <= FRAME_TOLERANCE
            && (rect.right - work_area.right).abs() <= FRAME_TOLERANCE
            && (rect.bottom - work_area.bottom).abs() <= FRAME_TOLERANCE
    }

    /// True when the **visible** frame (DWM extended bounds with the visible
    /// border thickness removed) extends beyond the current work area. The
    /// outer `GetWindowRect` includes the invisible resize shadow, so it can
    /// pass the frame-tolerance check while the content still sits under the
    /// Dock/toolbar. Any real visible overflow must be re-snapped.
    pub fn window_visible_overflows_work_area(hwnd: HWND, hmonitor: HMONITOR) -> bool {
        let Ok(work_area) = Self::monitor_work_area(hmonitor) else {
            return false;
        };
        let Ok(rect) = Self::get_dwm_extended_frame(hwnd)
            .or_else(|_| Self::get_outer_window_rect(hwnd))
        else {
            return false;
        };
        // A maximized visible frame should be flush (or inset), never past.
        const VISIBLE_TOLERANCE: i32 = 2;
        rect.left < work_area.left - VISIBLE_TOLERANCE
            || rect.top < work_area.top - VISIBLE_TOLERANCE
            || rect.right > work_area.right + VISIBLE_TOLERANCE
            || rect.bottom > work_area.bottom + VISIBLE_TOLERANCE
    }

    pub fn is_fullscreen(hwnd: HWND) -> Result<bool> {
        let info = WindowsApi::monitor_info(WindowsApi::monitor_from_window(hwnd))?.monitorInfo;
        let styles = WindowsApi::get_styles(hwnd);
        if styles.contains(WS_THICKFRAME) {
            // Framed windows (e.g. Minecraft Java "borderless") push their frame off screen so the
            // client area covers the monitor.
            let mut window_info = WINDOWINFO {
                cbSize: u32::try_from(std::mem::size_of::<WINDOWINFO>())?,
                ..Default::default()
            };
            unsafe { GetWindowInfo(hwnd, &mut window_info)? };
            return Ok(is_framed_fullscreen(
                &window_info.rcClient,
                &info.rcMonitor,
                &info.rcWork,
            ));
        }

        let window_rect = WindowsApi::get_inner_window_rect(hwnd)?;
        Ok(covers_rect(&window_rect, &info.rcMonitor))
    }

    pub fn is_cloaked(hwnd: HWND) -> Result<bool> {
        let mut cloaked: u32 = 0;
        Self::dwm_get_window_attribute(hwnd, DWMWA_CLOAKED, &mut cloaked)?;
        Ok(matches!(
            cloaked,
            DWM_CLOAKED_APP | DWM_CLOAKED_SHELL | DWM_CLOAKED_INHERITED
        ))
    }

    /// Sets the visibility state of a window created by the calling thread (could cause a deadlock)
    ///
    /// The deadlock occurs if show_window is called for a window created on a different thread but in same process.
    /// Is safe to use for windows created by other processes
    ///
    /// Use this only if you need wait for the window to be visible, otherwise use show_window_async
    ///
    /// https://stackoverflow.com/questions/16881820/win32-api-deadlocks-while-using-different-threads
    /// https://stackoverflow.com/questions/15637124/whats-the-difference-between-showwindow-and-showwindowasync
    /// `ShowWindow`'s return value is the *previous* visibility of the window, not whether
    /// the call succeeded: it is `FALSE` for any window that was hidden, and `.ok()` would then
    /// report whatever stale error the thread carries. The only way to detect an actual
    /// failure (e.g. an invalid handle) is to clear the thread error state first and check it
    /// after a `FALSE` return.
    /// https://docs.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindow
    pub fn show_window(hwnd: HWND, command: SHOW_WINDOW_CMD) -> Result<()> {
        unsafe {
            SetLastError(WIN32_ERROR(0));
            if !ShowWindow(hwnd, command).as_bool() {
                let error = GetLastError();
                if error.is_err() {
                    return Err(windows::core::Error::from(error).into());
                }
            }
        }
        Ok(())
    }

    /// Same contract as [`Self::show_window`].
    /// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindowasync
    pub fn show_window_async(hwnd: HWND, command: SHOW_WINDOW_CMD) -> Result<()> {
        unsafe {
            SetLastError(WIN32_ERROR(0));
            if !ShowWindowAsync(hwnd, command).as_bool() {
                let error = GetLastError();
                if error.is_err() {
                    return Err(windows::core::Error::from(error).into());
                }
            }
        }
        Ok(())
    }

    pub fn get_styles(hwnd: HWND) -> WINDOW_STYLE {
        WINDOW_STYLE(unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32)
    }

    pub fn get_ex_styles(hwnd: HWND) -> WINDOW_EX_STYLE {
        WINDOW_EX_STYLE(unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32)
    }

    /// Enable/disable a window receiving OS keyboard focus by toggling the
    /// `WS_EX_NOACTIVATE` extended style. Overlay/Desktop widgets are created
    /// `WS_EX_NOACTIVATE` (`webview.rs` sets `focusable(false)`), which means a
    /// window can never become the keyboard-focus target — clicking it shows a
    /// focus border but keystrokes go to whatever window is actually active
    /// (the N-Pilot "field never accepts typing" bug). The Tauri `setFocusable`
    /// path does not reliably clear this style for a window created
    /// `focusable(false).focused(false)`, so we clear it natively on demand.
    pub fn set_window_focusable(hwnd: HWND, focusable: bool) -> Result<()> {
        unsafe {
            let current = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            let preserved_passthrough = current
                & (windows::Win32::UI::WindowsAndMessaging::WS_EX_LAYERED
                    | windows::Win32::UI::WindowsAndMessaging::WS_EX_TRANSPARENT);
            let next = if focusable {
                (current & !WS_EX_NOACTIVATE) | preserved_passthrough
            } else {
                current | WS_EX_NOACTIVATE | preserved_passthrough
            };
            // SetWindowLongPtrW returns the PREVIOUS ex-style value; `0` is both
            // a legitimate previous value (a window with no extended styles) and
            // the documented failure sentinel. Disambiguate by clearing the last
            // error first, calling, then checking it (review P1: never report
            // success when the style never switched).
            SetLastError(WIN32_ERROR(0));
            let prev = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next.0 as isize);
            if prev == 0 {
                let error = GetLastError();
                if error.is_err() {
                    return Err(windows::core::Error::from(error).into());
                }
            }
            // A style change on an owned/topmost window can be ignored until a
            // re-frame; nudge the window so the OS picks up the new style. If
            // the re-frame fails, surface it so the caller can retry instead of
            // assuming focusability (review P1: check Win32 return values).
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            )
            .filter_fake_error()?;
        }
        Ok(())
    }

    fn _set_position(
        hwnd: HWND,
        order: Option<HWND>,
        rect: RECT,
        flags: SET_WINDOW_POS_FLAGS,
    ) -> Result<()> {
        unsafe {
            SetWindowPos(
                hwnd,
                order,
                rect.left,
                rect.top,
                (rect.right - rect.left).abs(),
                (rect.bottom - rect.top).abs(),
                flags,
            )
            .filter_fake_error()?;
        }
        Ok(())
    }

    /// Similar to ShowWindow could cause a deadlock if the window is created on a different thread.
    ///
    /// Add the flag `SWP_ASYNCWINDOWPOS` to avoid that of if you don't need to wait for the window position to be set
    pub fn set_position(
        hwnd: HWND,
        order: Option<HWND>,
        rect: &RECT,
        flags: SET_WINDOW_POS_FLAGS,
    ) -> Result<()> {
        let flags = match order {
            Some(_) => flags,
            None => SWP_NOZORDER | flags,
        } | SWP_NOACTIVATE;
        Self::_set_position(hwnd, order, *rect, flags)
    }

    pub fn move_window(hwnd: HWND, rect: &RECT) -> Result<()> {
        Self::set_position(hwnd, None, rect, SWP_NOSIZE | SWP_ASYNCWINDOWPOS)
    }

    /// Non-occluding layered alpha (254/255 = 99.6%, visually indistinguishable
    /// from 255 on 8-bit displays). Chromium's `NativeWindowOcclusionTrackerWin`
    /// treats any visible non-`WS_EX_TRANSPARENT` window that is either
    /// non-layered OR `WS_EX_LAYERED` with `LWA_ALPHA == 255` (and no color key)
    /// as 100% opaque and occluding — freezing browser video rendering while
    /// audio continues whenever the user hovers an overlay like Dock or Fancy
    /// Toolbar. Keeping `WS_EX_LAYERED` set with `LWA_ALPHA = 254` guarantees
    /// browsers never classify NAI OS transparent overlays as occluding.
    const OVERLAY_NON_OCCLUDING_ALPHA: u8 = 254;
    const OVERLAY_GUARD_SUBCLASS_ID: usize = 0x4E41_4901;

    /// Ensures a transparent NAI OS overlay/popup HWND always has `WS_EX_LAYERED`
    /// and a non-occluding `LWA_ALPHA` (254) so Windows/Chromium occlusion
    /// tracking never mistakes the overlay for an opaque fullscreen window.
    pub fn ensure_overlay_non_occluding(hwnd: HWND) {
        use windows::Win32::Foundation::COLORREF;
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindowLongPtrW,
            LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY,
            SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED,
        };
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_LAYERED.0) == 0 {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as isize);
            }
            let mut cr_key = COLORREF(0);
            let mut alpha: u8 = 0;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            let got = GetLayeredWindowAttributes(
                hwnd,
                Some(&mut cr_key),
                Some(&mut alpha),
                Some(&mut flags),
            )
            .is_ok();
            let needs_update = !got
                || ((flags.0 & LWA_COLORKEY.0) == 0
                    && ((flags.0 & LWA_ALPHA.0) == 0 || alpha == 255));
            if needs_update {
                let _ = SetLayeredWindowAttributes(
                    hwnd,
                    COLORREF(0),
                    Self::OVERLAY_NON_OCCLUDING_ALPHA,
                    LWA_ALPHA,
                );
            }
        }
    }

    /// Toggles click-through (`WS_EX_TRANSPARENT`) on an overlay/popup HWND
    /// WITHOUT stripping `WS_EX_LAYERED` and WITHOUT spamming
    /// `SetWindowPos(SWP_FRAMECHANGED)` (which `tao`'s `set_ignore_cursor_events`
    /// does, causing Chromium to falsely mark underlying browsers as occluded
    /// and halt video playback on hover).
    pub fn set_overlay_click_through(hwnd: HWND, ignore: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_LAYERED, WS_EX_TRANSPARENT,
        };
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let next = if ignore {
                ex | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0
            } else {
                (ex | WS_EX_LAYERED.0) & !WS_EX_TRANSPARENT.0
            };
            if next != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
            }
        }
        Self::ensure_overlay_non_occluding(hwnd);
    }

    /// Installs a lightweight Win32 subclass on an overlay/popup HWND that
    /// intercepts `WM_STYLECHANGING` / `WM_STYLECHANGED` for `GWL_EXSTYLE` so
    /// neither `tao`, `wry`, nor Tauri plugins can ever strip `WS_EX_LAYERED`
    /// or leave `LWA_ALPHA == 255` during `show()`, `set_focusable()`,
    /// `set_always_on_top()`, or `set_ignore_cursor_events()`.
    pub fn install_non_occluding_overlay_guard(hwnd: HWND) {
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::Shell::{
            DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, STYLESTRUCT, WM_NCDESTROY, WM_STYLECHANGED, WM_STYLECHANGING,
            WS_EX_LAYERED,
        };

        unsafe extern "system" fn overlay_guard_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
            subclass_id: usize,
            _ref_data: usize,
        ) -> LRESULT {
            if msg == WM_STYLECHANGING
                && (wparam.0 as i32) == GWL_EXSTYLE.0
                && lparam.0 != 0
            {
                let ss = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
                ss.styleNew |= WS_EX_LAYERED.0;
            } else if msg == WM_STYLECHANGED && (wparam.0 as i32) == GWL_EXSTYLE.0 {
                WindowsApi::ensure_overlay_non_occluding(hwnd);
            } else if msg == WM_NCDESTROY {
                let _ = unsafe { RemoveWindowSubclass(hwnd, Some(overlay_guard_proc), subclass_id) };
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }

        unsafe {
            let _ = SetWindowSubclass(
                hwnd,
                Some(overlay_guard_proc),
                Self::OVERLAY_GUARD_SUBCLASS_ID,
                0,
            );
        }
        Self::ensure_overlay_non_occluding(hwnd);
    }

    /// Restacks `hwnd` to the given z-order position, asynchronously.
    ///
    /// SetWindowPos to a target z-order normally requires the caller to have
    /// `SetForegroundWindow` permission; a plain call from a background process
    /// can return success while silently leaving the real Z order unchanged.
    /// Historically this was worked around with an `AttachThreadInput` trick that
    /// coupled this thread into the foreground window's input queue — but that
    /// makes NAI's input responsiveness depend on every foreground app's message
    /// loop and, on the hot focus-change path, produced a system-wide-style input
    /// freeze (mouse/click unresponsive) independent of the event-bus saturation.
    ///
    /// We deliberately skip the permission workaround: the cost of a z-order that
    /// may not instantly take top (until this process gains foreground rights) is
    /// far lower than coupling into another app's input queue on every focus
    /// change. `SWP_ASYNCWINDOWPOS` additionally guarantees `SetWindowPos` never
    /// blocks the hook thread on the target window's owning thread. Always-on-top
    /// overlays keep their `WS_EX_TOPMOST` style and are re-raised on the next
    /// genuine focus/geometry event.
    ///
    /// [`SetWindowPos`]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos
    pub fn set_z_order(hwnd: HWND, order: HWND) -> Result<()> {
        // Do NOT AttachThreadInput to the foreground window's input queue.
        // Sharing input queues makes this thread's responsiveness depend on the
        // foreground application's message loop — a system-wide-style input
        // freeze source (the shell stops receiving/clicks) that is INDEPENDENT
        // of the event-bus saturation. It also runs synchronously here, on the
        // hook/foreground-change path (window_manager/hook::bring_layout_to_front
        // calls this for every tiled window + WM overlay every focus change).
        //
        // Instead: position the window asynchronously with SWP_ASYNCWINDOWPOS so
        // SetWindowPos never blocks on the target window's owning thread, and
        // skip the permission workaround entirely — a z-order that does not
        // instantly take top (when this process lacks foreground rights) is far
        // cheaper than coupling into another app's input queue on every focus
        // change. The WM overlay is WS_EX_TOPMOST and re-raised on the next
        // real focus/geometry event anyway.
        Self::set_position(
            hwnd,
            Some(order),
            &RECT::default(),
            SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
        )
    }

    /// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getforegroundwindow
    /// If not interactive session will always return null (lock screen) or while changing active window.
    pub fn get_foreground_window() -> HWND {
        unsafe { GetForegroundWindow() }
    }

    pub fn set_foreground(target_hwnd: HWND) -> Result<()> {
        let window = Window::from(target_hwnd);

        slu_utils::windows::set_foreground(target_hwnd.0 as isize)?;

        // event sometimes is not emitted, so we manually emit it, this will cause 2 foreground events
        // if original was recieved, btw having it twice is better than nothing
        HookManager::event_tx().send((WinEvent::SystemForeground, window))?;
        Ok(())
    }

    /// Whether the window carries a non-null Win32 property with this name.
    pub fn has_prop(hwnd: HWND, name: &str) -> bool {
        let name = WindowsString::from(name);
        !unsafe { GetPropW(hwnd, name.as_pcwstr()) }.0.is_null()
    }

    /// Taskbar stand-in created by UAC (`consent.exe` running as SYSTEM) when an elevation
    /// prompt is requested from the background. Checking both class and exe path avoids
    /// false matches on arbitrary windows claiming the class name.
    pub fn is_uac_prompt_window(hwnd: HWND) -> bool {
        const UAC_PROMPT_CLASS: &str = "$$$Secure UAP Dummy Window Class For Interim Dialog";
        static CONSENT_PATH: LazyLock<PathBuf> = LazyLock::new(|| {
            WindowsApi::known_folder(FOLDERID_System)
                .map(|dir| dir.join("consent.exe"))
                .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\consent.exe"))
        });

        if Self::get_class(hwnd).ok().as_deref() != Some(UAC_PROMPT_CLASS) {
            return false;
        }
        let (pid, _) = Self::window_thread_process_id(hwnd);
        if pid == 0 {
            return false;
        }
        Self::exe_path_by_process(pid)
            .is_ok_and(|path| path.eq_ignore_ascii_case(CONSENT_PATH.as_os_str()))
    }

    /// Activates `hwnd` as Alt+Tab does, restoring it if minimized. Works on windows
    /// protected by UIPI (such as `consent.exe` UAC stand-in windows owned by SYSTEM).
    pub fn switch_to_window(hwnd: HWND) {
        use windows::Win32::UI::WindowsAndMessaging::{
            ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, SetForegroundWindow,
        };
        let foreground_thread =
            unsafe { GetWindowThreadProcessId(GetForegroundWindow(), None) };
        let target_thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
        let current_thread = unsafe { GetCurrentThreadId() };
        let attached_current_fg = foreground_thread != 0
            && foreground_thread != current_thread
            && unsafe { AttachThreadInput(current_thread, foreground_thread, true) }.as_bool();
        let attached_target_fg = foreground_thread != 0
            && target_thread != 0
            && target_thread != foreground_thread
            && target_thread != current_thread
            && unsafe { AttachThreadInput(target_thread, foreground_thread, true) }.as_bool();
        let attached_current_target = target_thread != 0
            && target_thread != current_thread
            && unsafe { AttachThreadInput(current_thread, target_thread, true) }.as_bool();
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            SwitchToThisWindow(hwnd, true);
        }
        if attached_current_target {
            let _ = unsafe { AttachThreadInput(current_thread, target_thread, false) };
        }
        if attached_target_fg {
            let _ = unsafe { AttachThreadInput(target_thread, foreground_thread, false) };
        }
        if attached_current_fg {
            let _ = unsafe { AttachThreadInput(current_thread, foreground_thread, false) };
        }
    }

    fn open_process(
        access_rights: PROCESS_ACCESS_RIGHTS,
        inherit_handle: bool,
        process_id: u32,
    ) -> Result<Owned<HANDLE>> {
        unsafe {
            let handled = OpenProcess(access_rights, inherit_handle, process_id)?;
            Ok(Owned::new(handled))
        }
    }

    pub fn open_current_process_token() -> Result<Owned<HANDLE>> {
        let mut token_handle = HANDLE::default();
        unsafe {
            OpenProcessToken(
                Self::current_process(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token_handle,
            )?;

            if token_handle.is_invalid() {
                return Err("OpenProcessToken failed".into());
            }
            Ok(Owned::new(token_handle))
        }
    }

    pub fn get_luid(system: PCWSTR, name: PCWSTR) -> Result<LUID> {
        let mut luid = LUID::default();
        unsafe { LookupPrivilegeValueW(system, name, &mut luid)? };
        Ok(luid)
    }

    pub fn enable_privilege(name: PCWSTR) -> Result<()> {
        let token_handle = Self::open_current_process_token()?;
        let mut tkp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            ..Default::default()
        };

        tkp.Privileges[0].Luid = Self::get_luid(PCWSTR::null(), name)?;
        tkp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;

        unsafe { AdjustTokenPrivileges(*token_handle, false, Some(&tkp), 0, None, None)? };
        Ok(())
    }

    pub fn get_parent(hwnd: HWND) -> Result<HWND> {
        Ok(unsafe { GetParent(hwnd)? })
    }

    pub fn get_owner(hwnd: HWND) -> Result<HWND> {
        Ok(unsafe { GetWindow(hwnd, GW_OWNER)? })
    }

    pub fn get_desktop_window() -> HWND {
        unsafe { GetDesktopWindow() }
    }

    pub fn is_process_frozen(process_id: u32) -> Result<bool> {
        let handle = Self::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)?;
        let is_frozen = unsafe {
            let mut buffer: [PROCESS_EXTENDED_BASIC_INFORMATION; 1] = std::mem::zeroed();
            let status = NtQueryInformationProcess(
                *handle,
                ProcessBasicInformation,
                buffer.as_mut_ptr() as _,
                std::mem::size_of::<PROCESS_EXTENDED_BASIC_INFORMATION>() as _,
                0u32 as _,
            );

            if status != STATUS_SUCCESS {
                return Err(format!(
                    "NtQueryInformationProcess failed with status: {:x}",
                    status.0
                )
                .into());
            }

            let data = buffer[0];
            data.Anonymous.Flags & ProcessInformationFlag::IsFrozen as u32 != 0
        };
        Ok(is_frozen)
    }

    /// Falls back to `NtQuerySystemInformation(SystemProcessIdInformation)` for processes
    /// we are not allowed to open (e.g. elevated apps like Sunshine or SYSTEM processes).
    pub fn exe_path_by_process(process_id: u32) -> Result<OsString> {
        Self::exe_path_by_process_handle(process_id)
            .or_else(|err| Self::get_process_path_by_pid(process_id).map_err(|_| err))
    }

    fn exe_path_by_process_handle(process_id: u32) -> Result<OsString> {
        let mut path = WindowsString::new_to_fill(1024);
        let handle = Self::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)?;
        unsafe {
            QueryFullProcessImageNameW(*handle, PROCESS_NAME_WIN32, path.as_pwstr(), &mut 1024)?;
        }
        Ok(path.to_os_string())
    }

    /// Image path of a process without opening it, so it also works for processes we
    /// are not allowed to open (e.g. running as SYSTEM or elevated).
    pub fn get_process_path_by_pid(process_id: u32) -> Result<OsString> {
        /// Undocumented `SystemProcessIdInformation` class (see phnt `ntexapi.h`).
        const SYSTEM_PROCESS_ID_INFORMATION: SYSTEM_INFORMATION_CLASS =
            SYSTEM_INFORMATION_CLASS(88);
        /// Chars that fit in a `UNICODE_STRING` (its byte length is u16), plus null terminator.
        const IMAGE_NAME_CAPACITY: usize = (u16::MAX / 2) as usize + 1;

        #[repr(C)]
        struct SystemProcessIdInformation {
            process_id: HANDLE,
            image_name: UNICODE_STRING,
        }

        let mut image_name = WindowsString::new_to_fill(IMAGE_NAME_CAPACITY);
        let mut info = SystemProcessIdInformation {
            process_id: HANDLE(process_id as usize as _),
            image_name: UNICODE_STRING {
                Length: 0,
                MaximumLength: ((IMAGE_NAME_CAPACITY - 1) * 2) as u16,
                Buffer: image_name.as_pwstr(),
            },
        };

        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_ID_INFORMATION,
                &mut info as *mut _ as _,
                std::mem::size_of::<SystemProcessIdInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status != STATUS_SUCCESS {
            return Err(format!(
                "NtQuerySystemInformation(SystemProcessIdInformation) failed with status: {:x}",
                status.0
            )
            .into());
        }

        nt_path_to_dos_path(&image_name.to_string())
    }

    pub fn get_class(hwnd: HWND) -> Result<String> {
        let mut text: [u16; 512] = [0; 512];
        let len = unsafe { GetClassNameW(hwnd, &mut text) };
        let length = usize::try_from(len).unwrap_or(0);
        Ok(String::from_utf16(&text[..length])?)
    }

    pub fn get_shell_item(path: &Path) -> Result<IShellItem2> {
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let item = unsafe { SHCreateItemFromParsingName(PCWSTR(wide_path.as_ptr()), None)? };
        Ok(item)
    }

    pub fn get_property_store_for_window(hwnd: HWND) -> Result<IPropertyStore> {
        Ok(unsafe { SHGetPropertyStoreForWindow(hwnd)? })
    }

    /// https://learn.microsoft.com/en-us/windows/win32/properties/props-system-appusermodel-id
    pub fn get_window_app_user_model_id(hwnd: HWND) -> Result<String> {
        let store = Self::get_property_store_for_window(hwnd)?;
        let value = unsafe { store.GetValue(&PKEY_AppUserModel_ID)? };
        if value.is_empty() {
            return Err("No AppUserModel_ID".into());
        }
        Ok(BSTR::try_from(&value)?.to_string())
    }

    pub fn get_window_prevent_pinning(hwnd: HWND) -> Result<bool> {
        let store = Self::get_property_store_for_window(hwnd)?;
        let value = unsafe { store.GetValue(&PKEY_AppUserModel_PreventPinning)? };
        if value.is_empty() {
            return Err("No AppUserModel_PreventPinning".into());
        }
        Ok(bool::try_from(&value)?)
    }

    /// https://learn.microsoft.com/en-us/windows/win32/properties/props-system-appusermodel-relaunchcommand
    pub fn get_window_relaunch_command(hwnd: HWND) -> Result<String> {
        let store = Self::get_property_store_for_window(hwnd)?;
        let value = unsafe { store.GetValue(&PKEY_AppUserModel_RelaunchCommand)? };
        if value.is_empty() {
            return Err("No AppUserModel_RelaunchCommand".into());
        }
        Ok(BSTR::try_from(&value)?.to_string())
    }

    /// https://learn.microsoft.com/en-us/windows/win32/properties/props-system-appusermodel-relaunchdisplaynameresource
    pub fn get_window_relaunch_display_name(hwnd: HWND) -> Result<String> {
        let store = Self::get_property_store_for_window(hwnd)?;
        let value = unsafe { store.GetValue(&PKEY_AppUserModel_RelaunchDisplayNameResource)? };
        if value.is_empty() {
            return Err("No AppUserModel_RelaunchDisplayName".into());
        }
        Ok(BSTR::try_from(&value)?.to_string())
    }

    /// https://learn.microsoft.com/en-us/windows/win32/properties/props-system-appusermodel-relaunchiconresource
    pub fn get_window_relaunch_icon_resource(hwnd: HWND) -> Result<String> {
        let store = Self::get_property_store_for_window(hwnd)?;
        let value = unsafe { store.GetValue(&PKEY_AppUserModel_RelaunchIconResource)? };
        if value.is_empty() {
            return Err("No AppUserModel_RelaunchIconResource".into());
        }
        Ok(BSTR::try_from(&value)?.to_string())
    }

    pub fn is_uwp_package_id(package_id: &str) -> bool {
        Self::get_uwp_app_info(package_id).is_ok()
    }

    pub fn get_uwp_app_info(umid: &str) -> Result<AppInfo> {
        let app_info = AppInfo::GetFromAppUserModelId(&umid.into())?;
        Ok(app_info)
    }

    /// return the program, arguments and working directory as stored in the shortcut
    pub fn resolve_lnk_target(lnk_path: &Path) -> Result<(PathBuf, OsString, PathBuf)> {
        Com::run_with_context(|| {
            let shell_link: IShellLinkW = Com::create_instance(&ShellLink)?;
            let lnk_wide = lnk_path
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect_vec();

            let persist_file: IPersistFile = shell_link.cast()?;
            unsafe { persist_file.Load(PCWSTR(lnk_wide.as_ptr()), STGM_READ)? };

            let mut target_path = WindowsString::new_to_fill(1024);
            let mut idk = WIN32_FIND_DATAW::default();
            unsafe { shell_link.GetPath(target_path.as_mut_slice(), &mut idk, 0)? };
            target_path = Self::resolve_environment_variables(&target_path)?;

            let mut arguments = WindowsString::new_to_fill(1024);
            unsafe { shell_link.GetArguments(arguments.as_mut_slice())? };

            let mut working_dir = WindowsString::new_to_fill(1024);
            unsafe { shell_link.GetWorkingDirectory(working_dir.as_mut_slice())? };
            let working_dir = Self::resolve_environment_variables(&working_dir)?;

            Ok((
                target_path.to_os_string().into(),
                arguments.to_os_string(),
                working_dir.to_os_string().into(),
            ))
        })
    }

    pub fn resolve_lnk_custom_icon_path(lnk_path: &Path) -> Result<(PathBuf, i32)> {
        Com::run_with_context(|| {
            let shell_link: IShellLinkW = Com::create_instance(&ShellLink)?;
            let lnk_wide = lnk_path
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect_vec();

            let persist_file: IPersistFile = shell_link.cast()?;
            unsafe { persist_file.Load(PCWSTR(lnk_wide.as_ptr()), STGM_READ)? };

            let mut icon_path = WindowsString::new_to_fill(1024);
            let mut icon_idx = 0;
            unsafe { shell_link.GetIconLocation(icon_path.as_mut_slice(), &mut icon_idx)? };

            if icon_path.is_empty() {
                return Err("There is no custom icon for this link file".into());
            }

            icon_path = Self::resolve_environment_variables(&icon_path)?;
            Ok((PathBuf::from(icon_path.to_os_string()), icon_idx))
        })
    }

    /// https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shloadindirectstring
    /// Extracts a specified text resource when given that resource in the form of an indirect string
    /// (a string that begins with the '@' symbol).
    pub fn resolve_indirect_string(text: &str) -> Result<String> {
        let source = WindowsString::from_str(text);
        let mut out = WindowsString::new_to_fill(1024);
        unsafe { SHLoadIndirectString(source.as_pcwstr(), out.as_mut_slice(), None)? };
        Ok(out.to_string())
    }

    /// https://learn.microsoft.com/en-us/windows/win32/api/processenv/nf-processenv-expandenvironmentstringsw
    /// Expands all environment variables in a string (for example, %PATH%).
    pub fn resolve_environment_variables(source: &WindowsString) -> Result<WindowsString> {
        let len = unsafe { ExpandEnvironmentStringsW(source.as_pcwstr(), None) };
        let mut out = WindowsString::new_to_fill(len as usize);
        unsafe { ExpandEnvironmentStringsW(source.as_pcwstr(), Some(out.as_mut_slice())) };
        Ok(out)
    }

    pub fn get_executable_display_name(path: &Path) -> Result<String> {
        Com::run_with_context(|| unsafe {
            let shell_item = Self::get_shell_item(path)?;
            let text = shell_item
                .GetString(&PKEY_FileDescription)
                .or_else(|_| shell_item.GetDisplayName(SIGDN_NORMALDISPLAY))?;
            Ok(WindowsString::from(text).to_string())
        })
    }

    pub fn get_file_umid(path: &Path) -> Result<String> {
        Com::run_with_context(|| unsafe {
            let shell_item = Self::get_shell_item(path)?;
            let store: IPropertyStore = shell_item.GetPropertyStore(GPS_DEFAULT)?;
            let value = store.GetValue(&PKEY_AppUserModel_ID)?;
            if value.is_empty() {
                return Err("No AppUserModel_ID".into());
            }
            Ok(value.to_string())
        })
    }

    pub fn get_file_toast_activator(path: &Path) -> Result<String> {
        Com::run_with_context(|| unsafe {
            let shell_item = Self::get_shell_item(path)?;
            let store: IPropertyStore = shell_item.GetPropertyStore(GPS_DEFAULT)?;
            let value = store.GetValue(&PKEY_AppUserModel_ToastActivatorCLSID)?;
            if value.is_empty() {
                return Err("No AppUserModel ToastActivator CLSID".into());
            }
            Ok(value
                .to_string()
                .trim_start_matches("{")
                .trim_end_matches("}")
                .to_owned())
        })
    }

    /// Same as [`Self::get_file_umid`] + [`Self::get_file_toast_activator`], but creating the
    /// shell item and its property store only once.
    pub fn get_file_umid_and_toast_activator(path: &Path) -> (Option<String>, Option<String>) {
        Com::run_with_context(|| unsafe {
            let shell_item = Self::get_shell_item(path)?;
            let store: IPropertyStore = shell_item.GetPropertyStore(GPS_DEFAULT)?;
            let umid = store
                .GetValue(&PKEY_AppUserModel_ID)
                .ok()
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string());
            let toast_activator = store
                .GetValue(&PKEY_AppUserModel_ToastActivatorCLSID)
                .ok()
                .filter(|value| !value.is_empty())
                .map(|value| {
                    value
                        .to_string()
                        .trim_start_matches("{")
                        .trim_end_matches("}")
                        .to_owned()
                });
            Ok((umid, toast_activator))
        })
        .unwrap_or_default()
    }

    pub fn get_window_text(hwnd: HWND) -> String {
        let mut text: [u16; 512] = [0; 512];
        let len = unsafe { GetWindowTextW(hwnd, &mut text) };
        let length = usize::try_from(len).unwrap_or(0);
        String::from_utf16(&text[..length]).unwrap_or("".to_owned())
    }

    pub fn dwm_get_window_attribute<T>(
        hwnd: HWND,
        attribute: DWMWINDOWATTRIBUTE,
        value: &mut T,
    ) -> Result<()> {
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                attribute,
                (value as *mut T).cast(),
                u32::try_from(std::mem::size_of::<T>())?,
            )?;
        }
        Ok(())
    }

    pub fn dwm_set_window_attribute<T>(
        hwnd: HWND,
        attribute: DWMWINDOWATTRIBUTE,
        value: &T,
    ) -> Result<()> {
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute,
                (value as *const T).cast(),
                u32::try_from(std::mem::size_of::<T>())?,
            )?;
        }
        Ok(())
    }

    /// Disables the system show/hide animations (fade, minimize, etc.) of the window.
    pub fn set_system_transitions_disabled(hwnd: HWND, disabled: bool) -> Result<()> {
        let value = windows_core::BOOL::from(disabled);
        Self::dwm_set_window_attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &value)
    }

    /// Suppresses the Windows 11 DWM 1px window border (`DWMWA_BORDER_COLOR = DWMWA_COLOR_NONE`).
    pub fn set_border_none(hwnd: HWND) -> Result<()> {
        const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
        Self::dwm_set_window_attribute(hwnd, DWMWA_BORDER_COLOR, &DWMWA_COLOR_NONE)
    }

    /// Disables Windows 11 DWM rounded corner clipping (`DWMWCP_DONOTROUND`).
    pub fn set_corner_preference_none(hwnd: HWND) -> Result<()> {
        const DWMWCP_DONOTROUND: u32 = 1;
        Self::dwm_set_window_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_DONOTROUND)
    }

    /// Get the window rect including drop shadow
    pub fn get_outer_window_rect(hwnd: HWND) -> Result<RECT> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect)? };
        Ok(rect)
    }

    fn get_window_thickness(hwnd: HWND) -> u32 {
        let mut thickness = 0u32;
        let _ = Self::dwm_get_window_attribute(
            hwnd,
            DWMWA_VISIBLE_FRAME_BORDER_THICKNESS,
            &mut thickness,
        );
        thickness
    }

    /// The visible frame as reported by DWM (the actual on-screen bounds,
    /// excluding the invisible resize shadow). This is what must be compared
    /// against the work area; `get_inner_window_rect` is border-inset for
    /// layout and would hide a visible overflow behind the Dock/toolbar.
    pub fn get_dwm_extended_frame(hwnd: HWND) -> Result<RECT> {
        let mut rect = RECT::default();
        Self::dwm_get_window_attribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rect)?;
        Ok(rect)
    }

    /// return the window rect excluding drop shadow & thick border
    /// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowrect#remarks
    pub fn get_inner_window_rect(hwnd: HWND) -> Result<RECT> {
        let mut rect = RECT::default();
        if Self::dwm_get_window_attribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rect).is_err() {
            rect = Self::get_outer_window_rect(hwnd)?;
        }

        let styles = Self::get_styles(hwnd);
        if styles.contains(WS_THICKFRAME) || styles.contains(WS_SIZEBOX) {
            let thickness = Self::get_window_thickness(hwnd) as i32;
            rect.left += thickness;
            rect.top += thickness;
            rect.right -= thickness;
            rect.bottom -= thickness;
        }

        Ok(rect)
    }

    pub fn monitor_from_window(hwnd: HWND) -> HMONITOR {
        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) }
    }

    pub fn monitor_from_point(point: &seelen_core::Point) -> HMONITOR {
        unsafe {
            MonitorFromPoint(
                POINT {
                    x: point.x,
                    y: point.y,
                },
                MONITOR_DEFAULTTOPRIMARY,
            )
        }
    }

    pub fn primary_monitor() -> HMONITOR {
        unsafe { MonitorFromWindow(GetDesktopWindow(), MONITOR_DEFAULTTOPRIMARY) }
    }


    /// https://learn.microsoft.com/en-us/windows/win32/gdi/the-virtual-screen
    ///
    /// `GetSystemMetrics(SM_*VIRTUALSCREEN)` is cached by the system and is only refreshed
    /// once the calling thread processes a `WM_DISPLAYCHANGE` message. Callers that don't pump
    /// that message (e.g. background/async command threads, or windows reparented as children
    /// via `SetParent` which stop receiving broadcasted messages) can observe a stale virtual
    /// screen rect right after a monitor hotplug. Compute the rect instead from a live monitor
    /// enumeration, which is always accurate.
    pub fn virtual_screen_rect() -> Result<RECT> {
        let monitors = MonitorEnumerator::enumerate_win32()?;
        let mut rect = RECT::default();
        for (idx, monitor) in monitors.iter().enumerate() {
            let m_rect = monitor.rect()?;
            if idx == 0 {
                rect.left = m_rect.left;
                rect.top = m_rect.top;
                rect.right = m_rect.right;
                rect.bottom = m_rect.bottom;
                continue;
            }
            rect.left = rect.left.min(m_rect.left);
            rect.top = rect.top.min(m_rect.top);
            rect.right = rect.right.max(m_rect.right);
            rect.bottom = rect.bottom.max(m_rect.bottom);
        }
        Ok(rect)
    }

    pub fn monitor_info(hmonitor: HMONITOR) -> Result<MONITORINFOEXW> {
        let mut ex_info = MONITORINFOEXW::default();
        ex_info.monitorInfo.cbSize = u32::try_from(std::mem::size_of::<MONITORINFOEXW>())?;
        unsafe { GetMonitorInfoW(hmonitor, &mut ex_info.monitorInfo).ok() }?;
        Ok(ex_info)
    }

    pub fn monitor_rect(hmonitor: HMONITOR) -> Result<RECT> {
        Ok(Self::monitor_info(hmonitor)?.monitorInfo.rcMonitor)
    }

    /// The current monitor work area (monitor minus any taskbar / AppBar strips,
    /// e.g. the strip the `@seelen/fancy-toolbar` reserves with an AppBar).
    /// A window maximized to this rect is maximized from the user's perspective,
    /// so maximize/restore detection must compare against this, not the bare
    /// monitor rect.
    pub fn monitor_work_area(hmonitor: HMONITOR) -> Result<RECT> {
        Ok(Self::monitor_info(hmonitor)?.monitorInfo.rcWork)
    }

    /// Force a monitor's work area (`SPI_SETWORKAREA` updates the work area of
    /// whichever monitor contains the passed `RECT`, primary or secondary). Used
    /// to clear a stale AppBar reservation left behind by a force-killed process
    /// or a racing native taskbar. Without this, the Shell clamps a new dock bar
    /// to the stale edge, producing an inverted/clamped rect and reserving
    /// nothing so windows overflow under the dock.
    pub fn set_work_area(rect: seelen_core::Rect) -> Result<()> {
        let native = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&native as *const RECT as *mut core::ffi::c_void),
                SPIF_SENDCHANGE,
            )?;
        }
        Ok(())
    }

    /// returns the difference between outer window rect and inner window rect
    pub fn shadow_rect(hwnd: HWND) -> Result<RECT> {
        let outer_rect = Self::get_outer_window_rect(hwnd)?;
        let inner_rect = Self::get_inner_window_rect(hwnd)?;
        Ok(RECT {
            left: outer_rect.left - inner_rect.left,
            top: outer_rect.top - inner_rect.top,
            right: outer_rect.right - inner_rect.right,
            bottom: outer_rect.bottom - inner_rect.bottom,
        })
    }

    pub fn _get_virtual_desktop_manager() -> Result<IVirtualDesktopManager> {
        Com::create_instance(&VirtualDesktopManager)
    }

    pub fn _get_virtual_desktop_id(hwnd: HWND) -> Result<GUID> {
        let manager = Self::_get_virtual_desktop_manager()?;
        let mut desktop_id = GUID::zeroed();
        let mut attempt = 0;
        while desktop_id.to_u128() == 0 && attempt < 10 {
            attempt += 1;
            sleep(Duration::from_millis(30));
            if let Ok(desktop) = unsafe { manager.GetWindowDesktopId(hwnd) } {
                desktop_id = desktop
            }
        }
        if desktop_id.to_u128() == 0 {
            return Err(format!("Failed to get desktop id for: {hwnd:?}").into());
        }
        Ok(desktop_id)
    }

    pub fn get_wallpaper() -> Result<PathBuf> {
        let mut path = [0_u16; MAX_PATH as usize];
        unsafe {
            SystemParametersInfoW(
                SPI_GETDESKWALLPAPER,
                MAX_PATH,
                Some(path.as_mut_ptr() as _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )?;
        }
        Ok(PathBuf::from(
            U16CStr::from_slice_truncate(&path)?
                .to_ustring()
                .to_string_lossy(),
        ))
    }

    pub fn refresh_desktop() -> Result<()> {
        unsafe {
            SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, None, SPIF_UPDATEINIFILE)?;
        }
        Ok(())
    }

    pub fn set_wallpaper(path: PathBuf) -> Result<()> {
        if !path.exists() {
            return Err("File not found".into());
        }

        let mut path = WindowsString::from(path);
        unsafe {
            SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                MAX_PATH,
                Some(path.as_mut_slice().as_mut_ptr() as _),
                SPIF_SENDCHANGE | SPIF_UPDATEINIFILE,
            )?;
        }
        Ok(())
    }

    /// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-exitwindowsex
    pub fn exit_windows(flags: EXIT_WINDOWS_FLAGS, reason: SHUTDOWN_REASON) -> Result<()> {
        WindowsApi::enable_privilege(SE_SHUTDOWN_NAME)?;
        unsafe { ExitWindowsEx(flags, reason) }?;
        Ok(())
    }

    /// https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-setsuspendstate
    pub fn set_suspend_state(hibernate: bool) -> Result<()> {
        WindowsApi::enable_privilege(SE_SHUTDOWN_NAME)?;
        let success = unsafe { SetSuspendState(hibernate, false, false) };
        if !success {
            return Err("Failed to set suspend state".into());
        }
        Ok(())
    }

    pub fn is_elevated() -> Result<bool> {
        unsafe {
            let mut elevation = TOKEN_ELEVATION::default();
            let mut ret_len = 0;

            let token_handle = Self::open_current_process_token()?;
            GetTokenInformation(
                *token_handle,
                TokenElevation,
                Some(&mut elevation as *mut _ as *mut _),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )?;
            Ok(elevation.TokenIsElevated != 0)
        }
    }

    pub fn get_system_power_status() -> Result<SYSTEM_POWER_STATUS> {
        let mut power_status = SYSTEM_POWER_STATUS::default();
        unsafe {
            GetSystemPowerStatus(&mut power_status as _)?;
        }
        Ok(power_status)
    }

    pub fn stream_to_dynamic_image(
        stream: IRandomAccessStreamWithContentType,
    ) -> Result<image::DynamicImage> {
        let size = stream.Size()?;
        let mut buffer = vec![0u8; size as usize];

        let input_stream = stream.GetInputStreamAt(0)?;
        let data_reader = DataReader::CreateDataReader(&input_stream)?;

        data_reader.LoadAsync(size as u32)?.join()?;
        data_reader.ReadBytes(&mut buffer)?;

        let image = image::load_from_memory(&buffer)?;
        Ok(image)
    }

    pub fn extract_thumbnail_from_stream(
        stream: IRandomAccessStreamWithContentType,
    ) -> Result<PathBuf> {
        let image = Self::stream_to_dynamic_image(stream)?.to_rgba8();
        let webp_bytes =
            webp::Encoder::from_rgba(image.as_raw(), image.width(), image.height()).encode(90.0);
        let image_path = std::env::temp_dir().join(format!("{}.webp", uuid::Uuid::new_v4()));
        std::fs::write(&image_path, &*webp_bytes)?;
        Ok(image_path)
    }

    pub fn extract_thumbnail_from_ref(stream: IRandomAccessStreamReference) -> Result<PathBuf> {
        Self::extract_thumbnail_from_stream(stream.OpenReadAsync()?.join()?)
    }

    pub fn dynamic_image_to_webp_base64(image: image::DynamicImage) -> Result<String> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut buf = Vec::new();
        image.write_to(
            &mut std::io::Cursor::new(&mut buf),
            image::ImageFormat::WebP,
        )?;
        Ok(STANDARD.encode(&buf))
    }

    /// Decodes a base64-encoded WebP image and wraps it as a
    /// `IRandomAccessStreamReference` suitable for `DataPackage::SetBitmap`.
    pub fn webp_base64_to_random_access_stream_ref(
        base64_webp: &str,
    ) -> Result<RandomAccessStreamReference> {
        use base64::{Engine, engine::general_purpose::STANDARD};

        let webp_bytes = STANDARD.decode(base64_webp)?;
        let image = image::load_from_memory(&webp_bytes)?;

        let mut png_bytes = Vec::new();
        image.write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )?;

        let stream = InMemoryRandomAccessStream::new()?;
        let output = stream.GetOutputStreamAt(0)?;
        let writer = DataWriter::CreateDataWriter(&output)?;
        writer.WriteBytes(&png_bytes)?;
        writer.StoreAsync()?.join()?;
        output.FlushAsync()?.join()?;

        RandomAccessStreamReference::CreateFromStream(&stream).map_err(Into::into)
    }

    pub fn lock_machine() -> Result<()> {
        unsafe { Ok(LockWorkStation()?) }
    }

    // get current thread owner username
    pub fn get_username(format: EXTENDED_NAME_FORMAT) -> Result<String> {
        let mut size = 0;
        unsafe { GetUserNameExW(format, None, &mut size) };
        let mut name = WindowsString::new_to_fill(size as usize);
        let sucess = unsafe { GetUserNameExW(format, Some(name.as_pwstr()), &mut size) };
        if !sucess {
            return Err("Failed to get username".into());
        }
        Ok(name.to_string())
    }

    pub fn get_computer_name(format: COMPUTER_NAME_FORMAT) -> Result<String> {
        let mut name = WindowsString::new_to_fill(1024);
        unsafe { GetComputerNameExW(format, Some(name.as_pwstr()), &mut 1024)? };
        Ok(name.to_string())
    }

    /// https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid
    pub fn known_folder(folder_id: windows::core::GUID) -> Result<PathBuf> {
        let path = unsafe { SHGetKnownFolderPath(&folder_id, KF_FLAG_DEFAULT, None)? };
        let result = PathBuf::from(OsString::from_wide(unsafe { path.as_wide() }));
        // SHGetKnownFolderPath returns CoTaskMem-allocated memory.
        unsafe { CoTaskMemFree(Some(path.0 as *const _)) };
        Ok(result)
    }

    #[allow(dead_code)]
    pub fn known_folder_item(folder_id: windows::core::GUID) -> Result<()> {
        let item: IShellItem2 = unsafe { SHGetKnownFolderItem(&folder_id, KF_FLAG_DEFAULT, None)? };
        let enumerator: IEnumShellItems = unsafe { item.BindToHandler(None, &BHID_EnumItems)? };

        loop {
            let mut items = [None; 1];
            let mut fetched = 0u32;

            unsafe { enumerator.Next(&mut items, Some(&mut fetched))? };

            if fetched == 0 {
                break;
            }

            if let Some(item) = &items[0] {
                let item: IShellItem2 = item.cast()?;
                // Obtener el nombre para mostrar
                let display_name = unsafe {
                    item.GetDisplayName(SIGDN_NORMALDISPLAY)?
                        .to_hstring()
                        .to_os_string()
                };
                let umid = unsafe {
                    item.GetString(&PKEY_AppUserModel_ID)
                        .ok()
                        .map(|s| s.to_hstring().to_os_string())
                };
                println!("- {} // {:?}", display_name.display(), umid);
            }
        }

        Ok(())
    }

    /// Broadcasts a `WM_SETTINGCHANGE` message to all top-level windows, with `param` naming
    /// the setting that changed (e.g. `"ImmersiveColorSet"`), so listeners refresh immediately
    /// instead of waiting to notice the underlying registry change on their own.
    pub fn broadcast_setting_change(param: &str) {
        let param = WindowsString::from(param);
        unsafe {
            let _ = SendNotifyMessageW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(param.as_pcwstr().0 as isize),
            );
        }
    }

    pub fn mark_environment_dirty() {
        ENV_DIRTY.store(true, std::sync::atomic::Ordering::Release);
    }

    fn refresh_environment_variables_if_dirty() {
        if ENV_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel) {
            Self::refresh_environment_variables();
        }
    }

    /// Recomputes the environment block that a freshly logged-on user would have (machine +
    /// user registry variables, correctly expanded and merged, plus the variables Windows
    /// computes dynamically and never stores in the registry, e.g. `USERNAME`, `SESSIONNAME`,
    /// `PSModulePath`) and applies the diff to the current process, so that processes spawned
    /// afterwards (which inherit this process' environment block) see up to date values
    /// instead of the ones that were inherited when this process was started.
    ///
    /// This mimics what `explorer.exe` does when it receives a `WM_SETTINGCHANGE` message,
    /// since Win32 APIs like `ShellExecuteExW`/`CreateProcessW` don't offer a "use fresh
    /// environment" flag and otherwise always inherit the caller's environment block. It uses
    /// the same `CreateEnvironmentBlock` API Windows itself uses to build a logon environment,
    /// instead of hand-rolling registry reads, so variable expansion order and inclusion of
    /// non-registry variables match what the OS would actually produce.
    pub fn refresh_environment_variables() {
        use windows::Win32::System::Environment::{
            CreateEnvironmentBlock, DestroyEnvironmentBlock,
        };

        let Ok(token) = Self::open_current_process_token() else {
            log::warn!("refresh_environment_variables: failed to open current process token");
            return;
        };

        let mut block: *mut c_void = std::ptr::null_mut();
        let new_vars = unsafe {
            if let Err(err) = CreateEnvironmentBlock(&mut block, Some(*token), false) {
                log::warn!("refresh_environment_variables: CreateEnvironmentBlock failed: {err}");
                return;
            }
            let vars = Self::parse_environment_block(block as *const u16);
            if let Err(err) = DestroyEnvironmentBlock(block) {
                log::warn!("refresh_environment_variables: DestroyEnvironmentBlock failed: {err}");
            }
            vars
        };

        let new_keys: HashSet<String> = new_vars
            .keys()
            .map(|name| name.to_ascii_uppercase())
            .collect();

        for (name, value) in &new_vars {
            unsafe { std::env::set_var(name, value) };
        }

        for (name, _) in std::env::vars() {
            if !new_keys.contains(&name.to_ascii_uppercase()) {
                unsafe { std::env::remove_var(name) };
            }
        }
    }

    /// Parses a double-null-terminated block of `NAME=VALUE\0` wide strings, as returned by
    /// `CreateEnvironmentBlock`, into a name/value map.
    unsafe fn parse_environment_block(mut ptr: *const u16) -> HashMap<String, String> {
        let mut vars = HashMap::new();
        unsafe {
            loop {
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                if len == 0 {
                    break;
                }
                let entry = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
                if let Some((name, value)) = entry.split_once('=')
                    && !name.is_empty()
                {
                    vars.insert(name.to_string(), value.to_string());
                }
                ptr = ptr.add(len + 1);
            }
        }
        vars
    }

    fn strip_apps_folder_prefix(program: &str) -> Option<&str> {
        let trimmed = program.trim();
        let prefix = "shell:AppsFolder\\";
        if trimmed.len() > prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix) {
            let aumid = trimmed[prefix.len()..].trim();
            (!aumid.is_empty()).then_some(aumid)
        } else {
            None
        }
    }

    fn system_uwp_uri_fallback(aumid: &str) -> Option<&'static str> {
        let lower = aumid.to_ascii_lowercase();
        if lower.starts_with("microsoft.sechealthui") {
            Some("windowsdefender://")
        } else if lower.starts_with("windows.immersivecontrolpanel") {
            Some("ms-settings:")
        } else {
            None
        }
    }

    fn execute_apps_folder_fallback(aumid: &str, working_dir: Option<PathBuf>) -> Result<()> {
        if let Some(uri) = Self::system_uwp_uri_fallback(aumid) {
            return Self::shell_execute(uri.to_string(), None, None, false);
        }
        Self::shell_execute(
            "explorer.exe".to_string(),
            Some(format!("shell:AppsFolder\\{aumid}")),
            working_dir,
            false,
        )
    }

    fn activate_aumid(aumid: &str, args: Option<&str>) -> Result<u32> {
        let aumid_owned = aumid.to_owned();
        let args_owned = args.map(str::to_owned);
        if let Some(com) = APPS_ACTIVATOR_COM.as_ref() {
            return com.call(move |activator| unsafe {
                let app = WindowsString::from_str(&aumid_owned);
                let args_w = args_owned.as_deref().map(WindowsString::from_str);
                let pid = activator.ActivateApplication(
                    app.as_pcwstr(),
                    args_w.as_ref().map_or(PCWSTR::null(), |s| s.as_pcwstr()),
                    AO_NONE,
                )?;
                Ok(pid)
            });
        }
        std::thread::Builder::new()
            .name("NaiAppsActivatorFallback".to_string())
            .spawn(move || {
                Com::run_with_context(|| unsafe {
                    let activator: IApplicationActivationManager = CoCreateInstance(
                        &ApplicationActivationManager,
                        None,
                        CLSCTX_LOCAL_SERVER,
                    )?;
                    let app = WindowsString::from_str(&aumid_owned);
                    let args_w = args_owned.as_deref().map(WindowsString::from_str);
                    let pid = activator.ActivateApplication(
                        app.as_pcwstr(),
                        args_w.as_ref().map_or(PCWSTR::null(), |s| s.as_pcwstr()),
                        AO_NONE,
                    )?;
                    Ok(pid)
                })
            })?
            .join()
            .map_err(|_| "NaiAppsActivatorFallback thread panicked")?
    }

    fn resolve_elevatable_appx_exe(aumid: &str) -> Option<PathBuf> {
        let lower = aumid.to_ascii_lowercase();
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let winapps = PathBuf::from(local_app_data)
                .join("Microsoft")
                .join("WindowsApps");
            if lower.starts_with("microsoft.windowsterminal") {
                let wt = winapps.join("wt.exe");
                if wt.exists() {
                    return Some(wt);
                }
            }
            if lower.starts_with("microsoft.powershell") {
                let pwsh = winapps.join("pwsh.exe");
                if pwsh.exists() {
                    return Some(pwsh);
                }
            }
            if let Some((family, _)) = aumid.split_once('!') {
                let family_dir = winapps.join(family);
                if let Ok(entries) = std::fs::read_dir(&family_dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                        {
                            return Some(p);
                        }
                    }
                }
            }
        }
        if let Some(item) =
            crate::modules::start::application::StartMenuManager::instance().get_by_file_umid(aumid)
        {
            if let Some(target) = item.target.as_ref().filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            }) {
                return Some(target.clone());
            }
            if item.path.is_file()
                && item
                    .path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("exe"))
            {
                return Some(item.path.clone());
            }
        }
        None
    }

    pub fn execute(
        program: String,
        args: Option<String>,
        working_dir: Option<PathBuf>,
        elevated: bool,
    ) -> Result<()> {
        log::trace!("Running: {program:?} with args: {args:?} in working dir: {working_dir:?}");
        let _guard =
            crate::modules::power_optimization::responsiveness::InteractionThreadGuard::enter(
                "windows-execute",
            );
        // Hand our foreground rights to whoever claims them next so apps launched
        // through Explorer don't spawn behind the currently focused window.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        if let Some(aumid) = Self::strip_apps_folder_prefix(&program) {
            if elevated {
                if let Some(exe) = Self::resolve_elevatable_appx_exe(aumid) {
                    return Self::shell_execute(
                        exe.to_string_lossy().into_owned(),
                        args,
                        working_dir,
                        true,
                    );
                }
                return Err(format!(
                    "Packaged app '{aumid}' cannot be elevated via shell:AppsFolder without an executable alias"
                )
                .into());
            }
            match Self::activate_aumid(aumid, args.as_deref()) {
                Ok(_) => return Ok(()),
                Err(err) => {
                    log::warn!(
                        "IApplicationActivationManager failed for '{aumid}', using Shell fallback: {err:?}"
                    );
                    return Self::execute_apps_folder_fallback(aumid, working_dir);
                }
            }
        }
        match Self::shell_execute_through_explorer(&program, &args, &working_dir, elevated) {
            Ok(()) => return Ok(()),
            Err(err) => log::error!("Failed to execute through explorer, falling back: {err}"),
        }
        Self::shell_execute(program, args, working_dir, elevated)
    }

    /// Runs `ShellExecute` inside explorer.exe (via the desktop's `IShellDispatch2`), so the
    /// spawned process is a child of explorer instead of ours: it doesn't inherit our console,
    /// environment, elevation, or job objects. Note: this is asynchronous; launch errors
    /// (e.g. file not found) are reported by explorer to the user, not to us.
    fn shell_execute_through_explorer(
        program: &str,
        args: &Option<String>,
        working_dir: &Option<PathBuf>,
        elevated: bool,
    ) -> Result<()> {
        Com::run_with_context(|| unsafe {
            let shell_windows: IShellWindows = Com::create_instance(&ShellWindows)?;

            let mut hwnd = 0;
            let desktop = shell_windows.FindWindowSW(
                &VARIANT::from(CSIDL_DESKTOP as i32),
                &VARIANT::default(),
                SWC_DESKTOP,
                &mut hwnd,
                SWFO_NEEDDISPATCH,
            )?;

            let service_provider: IServiceProvider = desktop.cast()?;
            let browser: IShellBrowser = service_provider.QueryService(&SID_STopLevelBrowser)?;
            let view = browser.QueryActiveShellView()?;
            // The background object is only handed out as IDispatch; asking directly for
            // IShellFolderViewDual fails with E_NOINTERFACE.
            let folder_view: IShellFolderViewDual =
                view.GetItemObject::<IDispatch>(SVGIO_BACKGROUND)?.cast()?;
            let shell: IShellDispatch2 = folder_view.Application()?.cast()?;

            let as_variant = |value: Option<String>| match value {
                Some(value) => VARIANT::from(BSTR::from(value)),
                None => VARIANT::default(),
            };

            shell.ShellExecute(
                &BSTR::from(program),
                &as_variant(args.clone()),
                &as_variant(
                    working_dir
                        .as_ref()
                        .map(|d| d.to_string_lossy().to_string()),
                ),
                &as_variant(elevated.then(|| "runas".to_string())),
                &VARIANT::from(SW_SHOWNORMAL.0),
            )?;
            Ok(())
        })
    }

    fn shell_execute(
        program: String,
        args: Option<String>,
        working_dir: Option<PathBuf>,
        elevated: bool,
    ) -> Result<()> {
        Self::refresh_environment_variables_if_dirty();

        let program = WindowsString::from_str(&program);
        let args = args.map(WindowsString::from);
        let working_dir = working_dir.map(WindowsString::from);

        let runas = WindowsString::from_str("runas");

        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as _,
            nShow: SW_SHOWNORMAL.0,
            lpFile: program.as_pcwstr(),
            lpParameters: match &args {
                Some(args) => args.as_pcwstr(),
                None => PCWSTR::null(),
            },
            lpDirectory: match &working_dir {
                Some(working_dir) => working_dir.as_pcwstr(),
                None => PCWSTR::null(),
            },
            lpVerb: match elevated {
                true => runas.as_pcwstr(),
                false => PCWSTR::null(),
            },
            ..Default::default()
        };

        unsafe { ShellExecuteExW(&mut info)? };
        Ok(())
    }

    /// Like [`Self::execute`] but also captures the spawned process id
    /// (`SEE_MASK_NOCLOSEPROCESS`) so callers that need to act **after** the
    /// window appears (e.g. moving an interactive app to the cursor's monitor
    /// on multi-monitor setups) can wait for and relocate it.
    ///
    /// Elevated (`runas`) launches don't expose a usable pid from this call
    /// reliably, so this only tracks non-elevated GUI launches; elevated paths
    /// should keep using [`Self::execute`].
    pub fn execute_tracked(
        program: String,
        args: Option<String>,
        working_dir: Option<PathBuf>,
        elevated: bool,
    ) -> Result<u32> {
        if elevated {
            Self::execute(program, args, working_dir, elevated)?;
            return Ok(0);
        }
        if let Some(aumid) = Self::strip_apps_folder_prefix(&program) {
            match Self::activate_aumid(aumid, args.as_deref()) {
                Ok(pid) => {
                    if pid != 0 {
                        crate::modules::power_optimization::application::boost_launched_pid(pid);
                    }
                    return Ok(pid);
                }
                Err(err) => {
                    log::warn!(
                        "IApplicationActivationManager failed for '{aumid}' (tracked), using Shell fallback: {err:?}"
                    );
                    let (fallback_program, fallback_args, fallback_dir) =
                        if let Some(uri) = Self::system_uwp_uri_fallback(aumid) {
                            (uri.to_string(), None, None)
                        } else {
                            (
                                "explorer.exe".to_string(),
                                Some(format!("shell:AppsFolder\\{aumid}")),
                                working_dir,
                            )
                        };
                    return Self::shell_execute_tracked(
                        fallback_program,
                        fallback_args,
                        fallback_dir,
                    );
                }
            }
        }
        Self::shell_execute_tracked(program, args, working_dir)
    }

    fn shell_execute_tracked(
        program: String,
        args: Option<String>,
        working_dir: Option<PathBuf>,
    ) -> Result<u32> {
        log::trace!("Running (tracked): {program:?} with args: {args:?}");
        let _guard =
            crate::modules::power_optimization::responsiveness::InteractionThreadGuard::enter(
                "windows-execute-tracked",
            );
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        Self::refresh_environment_variables_if_dirty();

        let program = WindowsString::from_str(&program);
        let args = args.map(WindowsString::from);
        let working_dir = working_dir.map(WindowsString::from);

        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as _,
            nShow: SW_SHOWNORMAL.0,
            lpFile: program.as_pcwstr(),
            lpParameters: match &args {
                Some(args) => args.as_pcwstr(),
                None => PCWSTR::null(),
            },
            lpDirectory: match &working_dir {
                Some(working_dir) => working_dir.as_pcwstr(),
                None => PCWSTR::null(),
            },
            fMask: windows::Win32::UI::Shell::SEE_MASK_NOCLOSEPROCESS,
            ..Default::default()
        };
        // windows-0.60 does not expose the `dwProcessId` union member; the pid is
        // obtained from the returned `hProcess` handle (SEE_MASK_NOCLOSEPROCESS
        // asks ShellExecuteExW to keep it open for us).
        unsafe { ShellExecuteExW(&mut info)? };
        if info.hProcess.0.is_null() {
            return Ok(0);
        }
        let pid = unsafe { windows::Win32::System::Threading::GetProcessId(info.hProcess) };
        // Close the process handle we requested (no further use).
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(info.hProcess) };
        if pid != 0 {
            crate::modules::power_optimization::application::boost_launched_pid(pid);
        }
        Ok(pid)
    }

    /// Shields a `tao`/`wry` window from `tao`'s re-entrant `S_U_TASKBAR_RESTART`
    /// deadlock.
    ///
    /// Must be called on the UI thread that owns `hwnd` (`SetWindowSubclass`
    /// fails cross-thread). Callers off the main thread should dispatch via
    /// `window.run_on_main_thread(...)` using [`Self::guard_taskbar_restart_deadlock_on_main_thread`].
    pub fn guard_taskbar_restart_deadlock(hwnd: HWND, skip_taskbar: bool) {
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return;
        }
        const SUBCLASS_ID: usize = 0x4E41_4954; // "NAIT"
        let ok = unsafe {
            SetWindowSubclass(
                hwnd,
                Some(taskbar_restart_subclass_proc),
                SUBCLASS_ID,
                usize::from(skip_taskbar),
            )
        };
        if !ok.as_bool() {
            log::warn!(
                "Failed to install TaskbarCreated deadlock guard on hwnd={:?}",
                hwnd.0
            );
        }
    }

    pub fn guard_taskbar_restart_deadlock_on_window<R: tauri::Runtime>(
        window: &tauri::WebviewWindow<R>,
        skip_taskbar: bool,
    ) {
        let Ok(hwnd) = window.hwnd() else {
            return;
        };
        let hwnd_addr = hwnd.0 as isize;
        let _ = window.run_on_main_thread(move || {
            Self::guard_taskbar_restart_deadlock(HWND(hwnd_addr as *mut c_void), skip_taskbar);
        });
    }
}

const WM_APP_REAPPLY_SKIP_TASKBAR: u32 = WM_APP + 0x412;

fn taskbar_created_msg() -> u32 {
    static MSG_ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG_ID.get_or_init(|| unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) })
}

unsafe extern "system" fn taskbar_restart_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    u_id_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    std::thread_local! {
        static IN_DELETE_TAB: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static PENDING_DELETE_TAB: std::cell::RefCell<std::collections::VecDeque<isize>> =
            const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    }

    if msg == WM_NCDESTROY {
        let _ = unsafe {
            RemoveWindowSubclass(hwnd, Some(taskbar_restart_subclass_proc), u_id_subclass)
        };
        return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    }

    // Never allow tao / WebView2 / Windows to re-add native caption/sysmenu/
    // minmax chrome onto frameless widgets (`skip_taskbar == true`). This stops
    // unskinned Win32 titlebars from appearing on secondary monitors.
    if dw_ref_data != 0 && msg == WM_STYLECHANGING && wparam.0 == GWL_STYLE.0 as usize && lparam.0 != 0 {
        let ss = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
        let forbidden = (WS_CAPTION | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU).0;
        ss.styleNew &= !forbidden;
        return LRESULT(0);
    }

    if dw_ref_data != 0 && msg == WM_DPICHANGED {
        let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        let _ = WindowsApi::set_border_none(hwnd);
        return res;
    }

    let created_msg = taskbar_created_msg();
    if created_msg != 0 && msg == created_msg {
        if dw_ref_data != 0 {
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    WM_APP_REAPPLY_SKIP_TASKBAR,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
        return LRESULT(0);
    }

    if msg == WM_APP_REAPPLY_SKIP_TASKBAR {
        if dw_ref_data != 0 {
            let addr = hwnd.0 as isize;
            PENDING_DELETE_TAB.with(|q| {
                let mut q = q.borrow_mut();
                if !q.contains(&addr) {
                    q.push_back(addr);
                }
            });
            if !IN_DELETE_TAB.with(|flag| flag.get()) {
                IN_DELETE_TAB.with(|flag| flag.set(true));
                let taskbar_list = unsafe {
                    CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_SERVER)
                }
                .ok();
                while let Some(next_addr) =
                    PENDING_DELETE_TAB.with(|q| q.borrow_mut().pop_front())
                {
                    let target = HWND(next_addr as *mut c_void);
                    if unsafe { IsWindow(Some(target)) }.as_bool()
                        && let Some(ref tl) = taskbar_list
                    {
                        let _ = unsafe { tl.DeleteTab(target) };
                    }
                }
                IN_DELETE_TAB.with(|flag| flag.set(false));
            }
        }
        return LRESULT(0);
    }

    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Converts a kernel NT path (`\Device\HarddiskVolume3\dir\file.exe` or `\Device\Mup\server\share`)
/// to a Win32 DOS path (`C:\dir\file.exe` or `\\server\share`).
fn nt_path_to_dos_path(nt_path: &str) -> Result<OsString> {
    const MUP_DEVICE_PREFIX: &str = r"\Device\Mup\";
    if let Some(rest) = nt_path.strip_prefix(MUP_DEVICE_PREFIX) {
        return Ok(format!(r"\\{rest}").into());
    }

    for letter in 'A'..='Z' {
        let drive = format!("{letter}:");
        let mut device = WindowsString::new_to_fill(1024);
        let written = unsafe {
            QueryDosDeviceW(
                WindowsString::from_str(&drive).as_pcwstr(),
                Some(device.as_mut_slice()),
            )
        };
        if written == 0 {
            continue;
        }

        if let Some(rest) = nt_path.strip_prefix(&device.to_string())
            && rest.starts_with('\\')
        {
            return Ok(format!("{drive}{rest}").into());
        }
    }

    Err(format!("No drive found for NT path: {nt_path}").into())
}

/// Whether `rect` covers `target`, with [`FULLSCREEN_TOLERANCE`].
fn covers_rect(rect: &RECT, target: &RECT) -> bool {
    rect.left <= target.left + FULLSCREEN_TOLERANCE
        && rect.top <= target.top + FULLSCREEN_TOLERANCE
        && rect.right >= target.right - FULLSCREEN_TOLERANCE
        && rect.bottom >= target.bottom - FULLSCREEN_TOLERANCE
}

/// A framed window is fullscreen when its client area (screen coords) covers the monitor.
///
/// Only when an app bar reserves part of the monitor: a maximized window's client area never
/// leaves the work area, so covering the monitor then can't be just a maximized window. Without
/// reserved space, a maximized custom-frame window (Chromium, VS Code) would match.
fn is_framed_fullscreen(client: &RECT, monitor: &RECT, work: &RECT) -> bool {
    let reserved = (work.left - monitor.left)
        .max(work.top - monitor.top)
        .max(monitor.right - work.right)
        .max(monitor.bottom - work.bottom);
    reserved > FULLSCREEN_TOLERANCE && covers_rect(client, monitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    const MONITOR: RECT = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1600,
    };
    const WORK: RECT = RECT {
        left: 0,
        top: 40,
        right: 2560,
        bottom: 1510,
    };

    #[test]
    fn framed_window_with_client_over_monitor_is_fullscreen() {
        assert!(is_framed_fullscreen(
            &rect(0, 0, 2560, 1600),
            &MONITOR,
            &WORK
        ));
    }

    #[test]
    fn maximized_framed_window_is_not_fullscreen() {
        assert!(!is_framed_fullscreen(
            &rect(0, 70, 2560, 1510),
            &MONITOR,
            &WORK
        ));
        assert!(!is_framed_fullscreen(&WORK, &MONITOR, &WORK));
    }

    #[test]
    fn framed_window_ignored_without_reserved_area() {
        assert!(!is_framed_fullscreen(&MONITOR, &MONITOR, &MONITOR));
        let thin = rect(0, 0, 2560, 1599);
        assert!(!is_framed_fullscreen(&thin, &MONITOR, &thin));
    }
}
