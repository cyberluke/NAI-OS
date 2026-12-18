/// Exported `WH_CALLWNDPROC` hook procedure in `sluhk.dll` that attaches the
/// taskbar hide guard subclass to `Shell_TrayWnd` / `Shell_SecondaryTrayWnd`.
pub const HOOK_PROC: &str = "TaskbarGuardCallWndProc";

/// Registered window message sent to a native taskbar window to attach the guard.
/// `wParam` must be the PID of the owning NAI OS process so the subclass
/// automatically detaches if NAI OS exits or crashes.
pub const ATTACH_MESSAGE: &str = "SeelenUI.TaskbarGuard.Attach";

/// Registered window message sent to a native taskbar window to detach the guard
/// and clear `DWMWA_CLOAK` before showing the taskbar.
pub const DETACH_MESSAGE: &str = "SeelenUI.TaskbarGuard.Detach";
