pub mod app_bar;
pub mod com;
pub mod iterator;

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::Win32::{
    Foundation::{HANDLE, HWND, LUID},
    Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    },
    System::{
        Console::GetConsoleWindow,
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath},
        WindowsAndMessaging::{
            FindWindowW, GetClassNameW, GetWindowTextW, PostMessageW, SET_WINDOW_POS_FLAGS,
            SHOW_WINDOW_CMD, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
            ShowWindowAsync,
        },
    },
};
use windows_core::{Owned, PCWSTR};

use crate::{
    error::{Result, WindowsResultExt},
    string_utils::WindowsString,
};

pub struct WindowsApi;

impl WindowsApi {
    pub fn show_window(addr: isize, command: i32) -> Result<()> {
        // BOOL is returned but does not signify whether or not the operation was succesful
        // https://docs.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindow
        unsafe { ShowWindow(HWND(addr as _), SHOW_WINDOW_CMD(command)) }
            .ok()
            .filter_fake_error()?;
        Ok(())
    }

    pub fn show_window_async(addr: isize, command: i32) -> Result<()> {
        // BOOL is returned but does not signify whether or not the operation was succesful
        // https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindowasync
        unsafe { ShowWindowAsync(HWND(addr as _), SHOW_WINDOW_CMD(command)) }
            .ok()
            .filter_fake_error()?;
        Ok(())
    }

    pub fn set_foreground(addr: isize) -> Result<()> {
        slu_utils::windows::set_foreground(addr)?;
        Ok(())
    }

    /// Posts a window message from the elevated service context. This reaches
    /// windows owned by elevated (high integrity) processes that a normal
    /// background process cannot touch because of UIPI — e.g. closing an
    /// admin-elevated app's window.
    pub fn post_message(addr: isize, message: u32, wparam: usize, lparam: isize) -> Result<()> {
        unsafe {
            PostMessageW(
                Some(HWND(addr as _)),
                message,
                windows::Win32::Foundation::WPARAM(wparam),
                windows::Win32::Foundation::LPARAM(lparam),
            )
        }
        .filter_fake_error()?;
        Ok(())
    }

    pub fn set_position(
        hwnd: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> Result<()> {
        unsafe {
            SetWindowPos(
                HWND(hwnd as _),
                None,
                x,
                y,
                width,
                height,
                SET_WINDOW_POS_FLAGS(flags) | SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .filter_fake_error()?;
        }
        Ok(())
    }

    pub fn set_process_dpi_aware() -> Result<()> {
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)? };
        Ok(())
    }

    pub fn get_console_window() -> HWND {
        unsafe { GetConsoleWindow() }
    }

    pub fn current_process() -> HANDLE {
        unsafe { GetCurrentProcess() }
    }

    pub fn current_process_id() -> u32 {
        unsafe { GetCurrentProcessId() }
    }

    pub fn current_session_id() -> u32 {
        let process_id = Self::current_process_id();
        let mut session_id = 0;
        // this should never fail for own process
        unsafe { ProcessIdToSessionId(process_id, &mut session_id).expect("Can't get session id") };
        session_id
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

    // change to some crate like dirs to allow multiple platforms
    pub fn known_folder(folder_id: windows::core::GUID) -> Result<PathBuf> {
        let path = unsafe { SHGetKnownFolderPath(&folder_id, KF_FLAG_DEFAULT, None)? };
        Ok(PathBuf::from(OsString::from_wide(unsafe {
            path.as_wide()
        })))
    }

    pub fn get_class(hwnd: HWND) -> String {
        let mut text: [u16; 512] = [0; 512];
        let len = unsafe { GetClassNameW(hwnd, &mut text) };
        let length = usize::try_from(len).unwrap_or(0);
        String::from_utf16_lossy(&text[..length])
    }

    pub fn get_title(hwnd: HWND) -> String {
        let mut text: [u16; 512] = [0; 512];
        let len = unsafe { GetWindowTextW(hwnd, &mut text) };
        let length = usize::try_from(len).unwrap_or(0);
        String::from_utf16_lossy(&text[..length])
    }

    pub fn wait_for_native_shell() {
        log::info!("Waiting for native shell...");
        let mut attempt = 0;
        let class = WindowsString::from_str("Shell_TrayWnd");
        unsafe {
            // Wait up to 2s for Explorer to publish Shell_TrayWnd at logon; if it is
            // missing (dead desktop shell), revive explorer.exe shell before continuing.
            while FindWindowW(class.as_pcwstr(), None).is_err() && attempt < 20 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                attempt += 1;
            }
            if FindWindowW(class.as_pcwstr(), None).is_err() {
                log::warn!("Native shell absent after 2s; attempting Windows Desktop Shell recovery");
                if !crate::shutdown::ensure_native_desktop_shell() {
                    while FindWindowW(class.as_pcwstr(), None).is_err() && attempt < 50 {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        attempt += 1;
                    }
                }
            }
        }
        if !crate::shutdown::has_native_desktop_shell() {
            log::warn!("Native shell not found after 5 seconds, continuing anyway...");
        } else {
            log::info!("Native shell found, continuing setup...");
        }
    }
}
