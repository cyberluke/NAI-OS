use std::collections::HashMap;

use seelen_core::{
    rect::Rect,
    state::{Settings, shortcuts::ResolvedShortcut},
};
use serde::{Deserialize, Serialize};

use crate::{
    commands::AppCommand,
    error::{Error, Result},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcResponse {
    Success,
    /// Structured payload (json string) for commands that return data.
    Data(String),
    Err(String),
}

impl IpcResponse {
    pub fn ok(self) -> Result<()> {
        match self {
            IpcResponse::Success | IpcResponse::Data(_) => Ok(()),
            IpcResponse::Err(err) => Err(Error::IpcResponse(err)),
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() {
            return Err(Error::IpcResponse(
                "No response received (server may have crashed or disconnected)".to_string(),
            ));
        }
        Ok(serde_json::from_slice(bytes)?)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }
}

// ==============================================

#[derive(Debug, Serialize, Deserialize)]
pub enum AppMessage {
    /// Raw command line messages
    Cli(Vec<String>),
    Command(AppCommand),
    /// Open a URI or file path in the main instance
    OpenUri(String),
    /// System tray change event
    TrayChanged(Win32TrayEvent),
    /// Debug message for logging and diagnostics
    Debug(String),
    /// Service health probe: asks the app whether its widgets are actually
    /// mounted (not just the IPC pipe being up). Responds with a JSON payload
    /// `{"widgetsReady": bool}` so the service watchdog can tell a healthy
    /// shell from a zombie that holds the pipe open while every widget webview
    /// failed to create (leaving the native taskbar hidden and no dock up).
    HealthQuery,
}

impl AppMessage {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(bytes)?)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }

    /// Whether the sender does not depend on the handler finishing — the IPC server
    /// can acknowledge receipt immediately and process the event asynchronously.
    pub fn is_notification(&self) -> bool {
        matches!(self, Self::TrayChanged(_) | Self::Debug(_))
    }
}

// ==============================================

/// NAI OS Service Actions
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SvcAction {
    Stop,
    SetStartup(bool),
    SetSettings(Box<Settings>),
    /// Sends the resolved shortcuts list to the service for hotkey registration.
    /// Pass an empty `Vec` to unregister all hotkeys (e.g. when shortcuts are disabled).
    SetShortcuts(Vec<ResolvedShortcut>),
    ShowWindow {
        hwnd: isize,
        command: i32,
    },
    ShowWindowAsync {
        hwnd: isize,
        command: i32,
    },
    SetWindowPosition {
        hwnd: isize,
        rect: Rect,
        flags: u32,
    },
    DeferWindowPositions {
        list: HashMap<isize, Rect>,
        animated: bool,
        animation_duration: u64,
        easing: String,
    },
    SetForeground(isize),
    /// Posts an arbitrary window message from the elevated service context. Used
    /// to close windows owned by elevated (high integrity) processes, which
    /// a medium-integrity background process cannot reach directly (UIPI). The
    /// service runs with enough rights to reach the same user's elevated apps.
    PostWindowMessage {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
    },
    StartShortcutRegistration,
    StopShortcutRegistration,
    HideNativeTaskbar,
    RestoreNativeTaskbar,
    /// Sent by `NAI-OS` immediately before an intentional `AppHandle::restart()`:
    /// restores the native taskbar and arms a startup grace window in the
    /// supervisor so the restarting process is never killed mid-boot.
    NotifyRestarting,
    /// Ensures the Windows Desktop Shell (`Shell_TrayWnd` / `Progman`) is running
    /// when `GetShellWindow()` and all taskbar windows are absent.
    EnsureNativeShell,
    /// Temporarily holds native taskbar un-hiding for up to 30s during an
    /// automated core MSIX swap so Explorer does not resize maximized
    /// desktop windows while NAI OS swaps in-place.
    SetUpgradeHold { active: bool },
    /// Adds a DER/Base64 `.cer` to `LocalMachine\TrustedPeople` so a sideloaded
    /// MSIX signed with it (the bundled Files file manager) can be installed for
    /// the user without elevation. Requires the elevated service.
    TrustPackageCertificate {
        /// Absolute path of the certificate file (inside the NAI OS resource dir).
        cer_path: String,
        /// Expected SHA-256 (hex, case-insensitive) of the certificate file; the
        /// service refuses to trust a file whose content does not match.
        sha256: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SvcMessage {
    pub token: String,
    pub action: SvcAction,
}

impl SvcMessage {
    pub fn signature() -> &'static str {
        std::env!("SLU_SERVICE_CONNECTION_TOKEN")
    }

    pub fn is_signature_valid(&self) -> bool {
        self.token == SvcMessage::signature()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(bytes)?)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }
}

// ========== Launcher ==========

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LauncherMessage {
    GuiStarted,
    Quit,
}

impl LauncherMessage {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(bytes)?)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }
}

// ========== Tray ==========

/// System tray icon data
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IconEventData {
    pub uid: Option<u32>,
    pub window_handle: Option<isize>,
    pub guid: Option<uuid::Uuid>,
    pub tooltip: Option<String>,
    /// `NIF_ICON`. `Some(0)` is a null `HICON`: the icon was cleared, apps alternate
    /// it with their icon to blink it.
    pub icon_handle: Option<isize>,
    pub callback_message: Option<u32>,
    pub version: Option<u32>,
    /// `NIF_STATE` with `NIS_HIDDEN` bit set in `state_mask`; `None` if state wasn't changed.
    pub is_visible: Option<bool>,
}

/// System tray events captured by the hook
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum Win32TrayEvent {
    IconAdd { data: IconEventData },
    IconUpdate { data: IconEventData },
    IconRemove { data: IconEventData },
}
