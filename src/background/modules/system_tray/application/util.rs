use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    System::Threading::GetCurrentProcessId,
    UI::WindowsAndMessaging::{
        EnumWindows, GetCursorPos, GetWindowThreadProcessId, RegisterWindowMessageW,
        SendNotifyMessageW,
    },
};
use windows_core::BOOL;

use windows_core::w;

pub struct Util;
impl Util {
    /// Packs two 16-bit values into a 32-bit value. This is commonly used
    /// for `WPARAM` and `LPARAM` values.
    ///
    /// Equivalent to the Win32 `MAKELPARAM` and `MAKEWPARAM` macros.
    /// Uses unsigned halves so negative coordinates (monitors left/above primary)
    /// do not sign-extend into the high 16 bits.
    pub fn pack_u32(low: u16, high: u16) -> u32 {
        low as u32 | ((high as u32) << 16)
    }

    /// Gets the mouse position in screen coordinates.
    pub fn cursor_position() -> crate::Result<(i32, i32)> {
        let mut point = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut point) }?;
        Ok((point.x, point.y))
    }

    /// Refreshes the icons of the tray.
    ///
    /// Simulates the Windows taskbar being re-created. Some windows fail to
    /// re-add their icons, in which case it's an implementation error on
    /// their side. These windows that fail also do not re-add their icons
    /// to the Windows taskbar when `explorer.exe` is restarted ordinarily.
    ///
    /// Note: target external top-level windows instead of `HWND_BROADCAST`.
    /// Broadcasting `TaskbarCreated` to NAI OS's own HWNDs while widget
    /// webviews are still mid-creation triggers `tao`'s re-entrant
    /// `S_U_TASKBAR_RESTART` -> `window_state.lock()` + `ITaskbarList`
    /// STA COM deadlock before `guard_taskbar_restart_deadlock` can be
    /// installed on the new window.
    pub fn refresh_icons() -> crate::Result<()> {
        log::info!("Refreshing icons by sending `TaskbarCreated` message.");
        let msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if msg == 0 {
            return Err("Failed to register message".into());
        }
        struct BroadcastCtx {
            msg: u32,
            self_pid: u32,
        }
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &*(lparam.0 as *const BroadcastCtx) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid != 0 && pid != ctx.self_pid {
                let _ = unsafe {
                    SendNotifyMessageW(hwnd, ctx.msg, WPARAM::default(), LPARAM::default())
                };
            }
            BOOL(1)
        }
        let ctx = BroadcastCtx {
            msg,
            self_pid: unsafe { GetCurrentProcessId() },
        };
        unsafe { EnumWindows(Some(enum_proc), LPARAM(&ctx as *const BroadcastCtx as isize)) }?;
        Ok(())
    }
}
