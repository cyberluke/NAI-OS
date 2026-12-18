use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, WAIT_TIMEOUT, WPARAM},
        Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
        System::{
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
                GetModuleHandleExW,
            },
            Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                CWPSTRUCT, CallNextHookEx, GetWindowLongPtrW, GWL_STYLE, RegisterWindowMessageW,
                SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
                SWP_SHOWWINDOW, SetWindowPos, WINDOWPOS, WM_ACTIVATE, WM_NCDESTROY,
                WM_SHOWWINDOW, WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WS_VISIBLE,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR},
};

const SUBCLASS_ID: usize = 0x534C_5548;

struct OwnerHandle(HANDLE);
// Win32 process handles with PROCESS_SYNCHRONIZE are safe to store and wait on across threads.
unsafe impl Send for OwnerHandle {}

impl Drop for OwnerHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

static OWNERS: LazyLock<Mutex<HashMap<isize, OwnerHandle>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static ATTACH_MSG: LazyLock<u32> = LazyLock::new(|| unsafe {
    let name = HSTRING::from(slu_ipc::taskbar_guard::ATTACH_MESSAGE);
    RegisterWindowMessageW(&name)
});

static DETACH_MSG: LazyLock<u32> = LazyLock::new(|| unsafe {
    let name = HSTRING::from(slu_ipc::taskbar_guard::DETACH_MESSAGE);
    RegisterWindowMessageW(&name)
});

/// `WH_CALLWNDPROC` hook procedure injected into `explorer.exe`'s taskbar threads.
/// Attaches the window subclass on `ATTACH_MESSAGE` (`wParam = owner_pid`).
///
/// # Safety
/// Standard Win32 `CallWndProc` hook ABI.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn TaskbarGuardCallWndProc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if code >= 0
            && let Some(msg) = (lparam.0 as *const CWPSTRUCT).as_ref()
        {
            let attach_msg = *ATTACH_MSG;
            if attach_msg != 0 && msg.message == attach_msg {
                attach(msg.hwnd, msg.wParam.0 as u32);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

unsafe fn attach(hwnd: HWND, owner_pid: u32) {
    unsafe {
        if owner_pid == 0 {
            return;
        }

        let Ok(owner) = OpenProcess(PROCESS_SYNCHRONIZE, false, owner_pid) else {
            return;
        };

        // Once the subclass is installed inside explorer.exe, the DLL must stay
        // mapped even after NAI OS removes the installation WH_CALLWNDPROC hook.
        crate::pin_this_module();

        // If an older copy of sluhk.dll already subclassed this taskbar, ask it
        // to remove its subclass first so two versions never fight each other.
        take_over(hwnd);

        {
            let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
            owners.insert(hwnd.0 as isize, OwnerHandle(owner));
        }

        if SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0).as_bool() {
            hide_now(hwnd);
        } else {
            let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
            owners.remove(&(hwnd.0 as isize));
        }
    }
}

unsafe fn take_over(hwnd: HWND) {
    unsafe {
        let detach_msg = *DETACH_MSG;
        if detach_msg != 0 {
            let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                detach_msg,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            );
        }
    }
}

unsafe fn detach(hwnd: HWND) {
    unsafe {
        {
            let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
            owners.remove(&(hwnd.0 as isize));
        }
        let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
        set_cloaked(hwnd, false);
    }
}

fn is_owner_alive(hwnd: HWND) -> bool {
    let owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(owner) = owners.get(&(hwnd.0 as isize)) else {
        return false;
    };
    unsafe { WaitForSingleObject(owner.0, 0) == WAIT_TIMEOUT }
}

unsafe fn set_cloaked(hwnd: HWND, cloak: bool) {
    unsafe {
        let val = BOOL::from(cloak);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            (&raw const val).cast(),
            size_of::<BOOL>() as u32,
        );
    }
}

unsafe fn hide_now(hwnd: HWND) {
    unsafe {
        set_cloaked(hwnd, true);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe fn is_window_visible_style(hwnd: HWND) -> bool {
    unsafe { (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0) != 0 }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid_subclass: usize,
    _dw_ref_data: usize,
) -> LRESULT {
    unsafe {
        let detach_msg = *DETACH_MSG;
        if detach_msg != 0 && msg == detach_msg {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            detach(hwnd);
            return res;
        }

        if msg == WM_NCDESTROY {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            detach(hwnd);
            return res;
        }

        if msg == WM_WINDOWPOSCHANGING {
            if !is_owner_alive(hwnd) {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                detach(hwnd);
                return res;
            }
            if let Some(pos) = (lparam.0 as *mut WINDOWPOS).as_mut() {
                if pos.flags.contains(SWP_SHOWWINDOW) || is_window_visible_style(hwnd) {
                    pos.flags &= !SWP_SHOWWINDOW;
                    pos.flags |= SWP_HIDEWINDOW;
                }
            }
            set_cloaked(hwnd, true);
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }

        if msg == WM_WINDOWPOSCHANGED || (msg == WM_SHOWWINDOW && wparam.0 != 0) {
            if !is_owner_alive(hwnd) {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                detach(hwnd);
                return res;
            }
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            if is_window_visible_style(hwnd) {
                hide_now(hwnd);
            }
            return res;
        }

        if msg == WM_ACTIVATE && !is_owner_alive(hwnd) {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            detach(hwnd);
            return res;
        }

        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

/// Ensures `GetModuleHandleExW` pins this DLL in the host process (`explorer.exe`).
pub(crate) fn pin_module_at(addr: *const core::ffi::c_void) {
    unsafe {
        let mut hmod = HMODULE::default();
        let _ = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            PCWSTR(addr.cast()),
            &mut hmod,
        );
    }
}
