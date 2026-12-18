use std::{collections::HashMap, fs, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowThreadProcessId, HHOOK,
            RegisterWindowMessageW, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW,
            SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC,
        },
    },
    core::{BOOL, HSTRING, PCWSTR},
};
use windows_core::Owned;

use crate::{
    error::{Result, ResultLogExt},
    modules::system_tray::application::tray_hook_loader::{
        cache_tray_dll, cleanup_stale_tray_dlls,
    },
    utils::constants::SEELEN_COMMON,
    widgets::weg::TASKBAR_CLASS,
};

type HookProcFn = unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT;

fn stage_guard_dll() -> Result<PathBuf> {
    let exe_dir = std::env::current_exe()?
        .parent()
        .ok_or("Failed to resolve executable directory")?
        .to_path_buf();
    let source = exe_dir.join("sluhk.dll");
    let bytes = fs::read(&source)?;
    let dir = SEELEN_COMMON.app_temp_dir();
    let staged = cache_tray_dll(dir, &bytes)?;
    cleanup_stale_tray_dlls(dir, &staged);
    Ok(staged)
}

fn find_native_taskbar_windows() -> Vec<(HWND, u32)> {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<(HWND, u32)>) };
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len > 0 {
            let class = String::from_utf16_lossy(&buf[..len as usize]);
            if TASKBAR_CLASS.iter().any(|&c| c == class) {
                let tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
                if tid != 0 {
                    out.push((hwnd, tid));
                }
            }
        }
        BOOL(1)
    }

    let mut windows = Vec::new();
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM(&raw mut windows as isize)) };
    windows
}

/// Attaches the `sluhk.dll` `TaskbarGuard` subclass to every `Shell_TrayWnd` and
/// `Shell_SecondaryTrayWnd` so Windows cannot unexpectedly re-show the native taskbar
/// while NAI OS owns the dock.
pub fn attach_taskbar_guard() {
    if let Err(err) = attach_taskbar_guard_inner() {
        log::debug!("taskbar_guard attach skipped: {err}");
    }
}

fn attach_taskbar_guard_inner() -> Result<()> {
    let windows = find_native_taskbar_windows();
    if windows.is_empty() {
        return Ok(());
    }

    let attach_msg = unsafe {
        let name = HSTRING::from(slu_ipc::taskbar_guard::ATTACH_MESSAGE);
        RegisterWindowMessageW(&name)
    };
    if attach_msg == 0 {
        return Err("RegisterWindowMessageW(ATTACH_MESSAGE) failed".into());
    }

    let dll_path = stage_guard_dll()?;
    let path_wide: Vec<u16> = dll_path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dll_handle = unsafe { Owned::new(LoadLibraryW(PCWSTR(path_wide.as_ptr()))?) };

    let proc_cstr = std::ffi::CString::new(slu_ipc::taskbar_guard::HOOK_PROC)
        .map_err(|e| format!("Invalid hook proc name: {e}"))?;
    let proc_addr =
        unsafe { GetProcAddress(*dll_handle, windows::core::PCSTR(proc_cstr.as_ptr() as _)) }
            .ok_or("TaskbarGuardCallWndProc not found in sluhk.dll")?;
    let hook_proc: HookProcFn = unsafe { std::mem::transmute_copy(&proc_addr) };

    // Install one WH_CALLWNDPROC hook per unique taskbar thread, trigger attach
    // synchronously via SendMessageTimeoutW, then remove the temporary hooks.
    // `TaskbarGuardCallWndProc` pins the DLL inside explorer.exe when subclassed.
    let mut hooks_by_tid: HashMap<u32, HHOOK> = HashMap::new();
    for &(_hwnd, tid) in &windows {
        if hooks_by_tid.contains_key(&tid) {
            continue;
        }
        if let Ok(hook) =
            unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(hook_proc), Some((*dll_handle).into()), tid) }
        {
            hooks_by_tid.insert(tid, hook);
        }
    }

    let pid = std::process::id() as usize;
    for (hwnd, _tid) in windows {
        let mut _res = 0usize;
        unsafe {
            let _ = SendMessageTimeoutW(
                hwnd,
                attach_msg,
                WPARAM(pid),
                LPARAM(0),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                1500,
                Some(&mut _res),
            );
        }
    }

    for (_, hook) in hooks_by_tid {
        unsafe { UnhookWindowsHookEx(hook) }.log_error();
    }
    Ok(())
}

/// Detaches the `TaskbarGuard` subclass and clears `DWMWA_CLOAK` on all native taskbars.
pub fn detach_taskbar_guard() -> Result<()> {
    let detach_msg = unsafe {
        let name = HSTRING::from(slu_ipc::taskbar_guard::DETACH_MESSAGE);
        RegisterWindowMessageW(&name)
    };
    if detach_msg == 0 {
        return Ok(());
    }
    for (hwnd, _) in find_native_taskbar_windows() {
        let mut _res = 0usize;
        unsafe {
            let _ = SendMessageTimeoutW(
                hwnd,
                detach_msg,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                1500,
                Some(&mut _res),
            );
        }
    }
    Ok(())
}
