mod taskbar_guard;

use std::{
    sync::{OnceLock, mpsc},
    time::Duration,
};

use slu_ipc::{
    AppIpc,
    messages::{AppMessage, IconEventData, Win32TrayEvent},
};
pub use taskbar_guard::TaskbarGuardCallWndProc;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::DataExchange::COPYDATASTRUCT,
    UI::{
        Shell::{
            NIF_GUID, NIF_ICON, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIM_SETVERSION, NIS_HIDDEN, NOTIFY_ICON_DATA_FLAGS, NOTIFY_ICON_INFOTIP_FLAGS,
            NOTIFY_ICON_MESSAGE, NOTIFY_ICON_STATE, NOTIFYICONDATAW_0,
        },
        WindowsAndMessaging::{CWPSTRUCT, CallNextHookEx, GetClassNameW, WM_COPYDATA},
    },
};
use windows_core::GUID;

/// Bounded tray IPC queue capacity so `CallWndProc` never blocks `explorer.exe`
/// even when NAI OS is restarting or stalled.
const TRAY_IPC_QUEUE_CAPACITY: usize = 256;
const TRAY_IPC_SEND_TIMEOUT: Duration = Duration::from_secs(2);

static TRAY_IPC_SENDER: OnceLock<mpsc::SyncSender<Win32TrayEvent>> = OnceLock::new();

pub(crate) fn pin_this_module() {
    taskbar_guard::pin_module_at(CallWndProc as *const core::ffi::c_void);
}

// ============================================================================
// Native Windows Structures
// ============================================================================

/// Tray message sent to `Shell_TrayWnd` (`SHELLTRAYDATA` — 964 bytes on Windows).
#[repr(C)]
#[derive(Clone, Copy)]
struct ShellTrayMessage {
    magic_number: i32,
    message_type: u32,
    icon_data: NotifyIconData,
}

/// Contains the data for a system tray icon (`NOTIFYICONDATA32` inside `SHELLTRAYDATA`).
#[repr(C)]
#[derive(Clone, Copy)]
struct NotifyIconData {
    callback_size: u32,
    window_handle: u32,
    uid: u32,
    flags: NOTIFY_ICON_DATA_FLAGS,
    callback_message: u32,
    icon_handle: u32,
    tooltip: [u16; 128],
    state: NOTIFY_ICON_STATE,
    state_mask: NOTIFY_ICON_STATE,
    size_info: [u16; 256],
    anonymous: NOTIFYICONDATAW_0,
    info_title: [u16; 64],
    info_flags: NOTIFY_ICON_INFOTIP_FLAGS,
    guid_item: GUID,
    balloon_icon_handle: u32,
}

impl NotifyIconData {
    /// Whether `bit` is set in `state` when `NIF_STATE` is present and `state_mask` selects it.
    fn state_bit(&self, bit: NOTIFY_ICON_STATE) -> Option<bool> {
        let has_state = self.flags.contains(NIF_STATE) && self.state_mask.contains(bit);
        has_state.then_some(self.state.contains(bit))
    }

    /// `NIF_ICON`, including a null `HICON` (`Some(0)`) which clears the icon (used to blink it).
    fn icon_handle_or_clear(&self) -> Option<isize> {
        self.flags
            .contains(NIF_ICON)
            .then_some(self.icon_handle as isize)
    }
}

impl From<NotifyIconData> for IconEventData {
    fn from(icon_data: NotifyIconData) -> Self {
        let icon_handle = icon_data.icon_handle_or_clear();

        let guid = if icon_data.guid_item != GUID::default() && icon_data.flags.0 & NIF_GUID.0 != 0
        {
            Some(uuid::Uuid::from_u128(icon_data.guid_item.to_u128()))
        } else {
            None
        };

        let tooltip = if icon_data.flags.0 & NIF_TIP.0 != 0 {
            let tooltip_len = icon_data.tooltip.iter().position(|&c| c == 0).unwrap_or(0);
            let tooltip_str = String::from_utf16_lossy(&icon_data.tooltip[..tooltip_len])
                .replace('\r', "")
                .to_string();
            (!tooltip_str.is_empty()).then_some(tooltip_str)
        } else {
            None
        };

        let (window_handle, uid) = if icon_data.window_handle != 0 {
            (Some(icon_data.window_handle as isize), Some(icon_data.uid))
        } else {
            (None, None)
        };

        let callback_message = if icon_data.flags.contains(NIF_MESSAGE) {
            Some(icon_data.callback_message)
        } else {
            None
        };

        let version = if unsafe { icon_data.anonymous.uVersion } > 0
            && unsafe { icon_data.anonymous.uVersion } <= 4
        {
            Some(unsafe { icon_data.anonymous.uVersion })
        } else {
            None
        };

        let is_visible = icon_data.state_bit(NIS_HIDDEN).map(|hidden| !hidden);

        IconEventData {
            uid,
            window_handle,
            guid,
            tooltip,
            icon_handle,
            callback_message,
            version,
            is_visible,
        }
    }
}

fn get_window_class(hwnd: HWND) -> String {
    let mut text: [u16; 512] = [0; 512];
    let len = unsafe { GetClassNameW(hwnd, &mut text) };
    let length = usize::try_from(len).unwrap_or(0);
    String::from_utf16_lossy(&text[..length])
}

// ============================================================================
// Hook Implementation
// ============================================================================

/// https://learn.microsoft.com/en-us/windows/win32/winmsg/about-hooks
/// https://learn.microsoft.com/en-us/windows/win32/winmsg/callwndproc
///
/// # Safety
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CallWndProc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let next = || CallNextHookEx(None, code, wparam, lparam);
        if code < 0 {
            return next();
        }

        let Some(msg) = (lparam.0 as *const CWPSTRUCT).as_ref() else {
            return next();
        };

        if msg.message != WM_COPYDATA {
            return next();
        }

        let class = get_window_class(msg.hwnd);
        if class != "Shell_TrayWnd" {
            return next();
        }

        if let Some(event) = process_tray_message(msg) {
            send_event_via_ipc(event);
        }

        next()
    }
}

/// Processes a tray message and returns an event if relevant
unsafe fn process_tray_message(msg: &CWPSTRUCT) -> Option<Win32TrayEvent> {
    unsafe {
        if msg.message != WM_COPYDATA {
            return None;
        }

        let copy_data = (msg.lParam.0 as *const COPYDATASTRUCT).as_ref()?;
        parse_tray_copy_data(copy_data)
    }
}

/// Validates `COPYDATASTRUCT` bounds before reading `ShellTrayMessage`.
unsafe fn parse_tray_copy_data(copy_data: &COPYDATASTRUCT) -> Option<Win32TrayEvent> {
    // Type 1 is the tray icon message
    if copy_data.dwData != 1
        || copy_data.lpData.is_null()
        || (copy_data.cbData as usize) < size_of::<ShellTrayMessage>()
    {
        return None;
    }

    let tray_message = unsafe { copy_data.lpData.cast::<ShellTrayMessage>().read_unaligned() };
    let icon_data: IconEventData = tray_message.icon_data.into();

    match NOTIFY_ICON_MESSAGE(tray_message.message_type) {
        NIM_ADD => Some(Win32TrayEvent::IconAdd { data: icon_data }),
        NIM_MODIFY | NIM_SETVERSION => Some(Win32TrayEvent::IconUpdate { data: icon_data }),
        NIM_DELETE => Some(Win32TrayEvent::IconRemove { data: icon_data }),
        _ => None,
    }
}

// ============================================================================
// IPC Implementation
// ============================================================================

fn tray_ipc_sender() -> &'static mpsc::SyncSender<Win32TrayEvent> {
    TRAY_IPC_SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Win32TrayEvent>(TRAY_IPC_QUEUE_CAPACITY);
        let _ = std::thread::Builder::new()
            .name("sluhk-tray-ipc".into())
            .spawn(move || {
                // Keep this DLL mapped in explorer.exe while the worker thread exists
                // so UnhookWindowsHookEx never unloads code out from under it.
                pin_this_module();
                while let Ok(event) = rx.recv() {
                    let _ = AppIpc::send_sync_with_timeout(
                        &AppMessage::TrayChanged(event),
                        TRAY_IPC_SEND_TIMEOUT,
                    );
                }
            });
        tx
    })
}

/// Enqueues a tray event onto the non-blocking worker queue so `explorer.exe`'s
/// tray thread never stalls on named-pipe I/O.
fn send_event_via_ipc(event: Win32TrayEvent) {
    let _ = tray_ipc_sender().try_send(event);
}

// ============================================================================
// DLL Entry Point
// ============================================================================

/// DLL entry point
/// This is called when the DLL is loaded/unloaded in any process
///
/// # Safety
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(
    _hinst_dll: windows::Win32::Foundation::HINSTANCE,
    _fdw_reason: u32,
    _lpv_reserved: *const std::ffi::c_void,
) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_tray_message_matches_win32_shelltraydata_size() {
        assert_eq!(size_of::<NotifyIconData>(), 956);
        assert_eq!(size_of::<ShellTrayMessage>(), 964);
    }

    #[test]
    fn parse_tray_copy_data_rejects_undersized_or_null_buffers() {
        let mut buf = [0u8; size_of::<ShellTrayMessage>()];
        let undersized = COPYDATASTRUCT {
            dwData: 1,
            cbData: (size_of::<ShellTrayMessage>() - 1) as u32,
            lpData: buf.as_mut_ptr().cast(),
        };
        assert!(unsafe { parse_tray_copy_data(&undersized) }.is_none());

        let null_ptr = COPYDATASTRUCT {
            dwData: 1,
            cbData: size_of::<ShellTrayMessage>() as u32,
            lpData: std::ptr::null_mut(),
        };
        assert!(unsafe { parse_tray_copy_data(&null_ptr) }.is_none());
    }

    #[test]
    fn parse_tray_copy_data_accepts_exact_size_nim_add() {
        let mut msg = ShellTrayMessage {
            magic_number: 0x34753423,
            message_type: NIM_ADD.0,
            icon_data: NotifyIconData {
                callback_size: size_of::<NotifyIconData>() as u32,
                window_handle: 0x1234,
                uid: 7,
                flags: NOTIFY_ICON_DATA_FLAGS(0),
                callback_message: 0,
                icon_handle: 0,
                tooltip: [0; 128],
                state: NOTIFY_ICON_STATE(0),
                state_mask: NOTIFY_ICON_STATE(0),
                size_info: [0; 256],
                anonymous: NOTIFYICONDATAW_0::default(),
                info_title: [0; 64],
                info_flags: NOTIFY_ICON_INFOTIP_FLAGS(0),
                guid_item: GUID::default(),
                balloon_icon_handle: 0,
            },
        };
        let valid = COPYDATASTRUCT {
            dwData: 1,
            cbData: size_of::<ShellTrayMessage>() as u32,
            lpData: (&raw mut msg).cast(),
        };
        assert!(matches!(
            unsafe { parse_tray_copy_data(&valid) },
            Some(Win32TrayEvent::IconAdd { .. })
        ));
    }
}
