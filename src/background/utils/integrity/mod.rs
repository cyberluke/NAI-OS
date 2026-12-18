mod checksums;
mod webview;

pub use checksums::*;
pub use webview::*;

use itertools::Itertools;
use tauri::webview_version;
use tauri_plugin_dialog::DialogExt;
use windows::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
};

use crate::{
    error::Result,
    is_local_dev,
    utils::{has_fixed_runtime, is_running_as_appx},
    windows_api::{WindowsApi, string_utils::WindowsString},
};

#[derive(Debug)]
pub enum IntegrityError {
    WebviewRuntimeNotInstalled,
    WebviewRuntimeOutdated,
}

/// Prints information about the computer runtime context to help debugging.
#[rustfmt::skip]
pub fn print_initial_information() {
    let version = env!("CARGO_PKG_VERSION");
    let debug = if tauri::is_dev() { " (debug)" } else { "" };
    let local = if is_local_dev() { " (local)" } else { "" };

    let os = os_info::get();
    let sys_locale = seelen_core::state::Settings::get_system_locale();

    log::info!(
        "───────────────────── Starting NAI OS v{version}{local}{debug} ─────────────────────"
    );

    log::info!("Arguments        : {:?}", std::env::args().collect_vec());
    log::info!("Working Directory: {:?}", std::env::current_dir());

    log::info!("Operating System : {}", os.os_type());
    log::info!("  version        : {}", os.version());
    log::info!("  edition        : {}", os.edition().unwrap_or("None"));
    log::info!("  codename       : {}", os.codename().unwrap_or("None"));
    log::info!("  bitness        : {}", os.bitness());
    log::info!("  architecture   : {}", os.architecture().unwrap_or("Unknown"));
    log::info!("  locate         : {}", sys_locale.unwrap_or("Unknown".to_owned()));

    /* let mut sys_info = sysinfo::System::new();
    sys_info.refresh_cpu();
    sys_info.refresh_memory();
    log::info!("Specs");
    log::info!("  CPU Threads    : {}", sys_info.cpus().len());
    log::info!("  Memory         : {}GB", sys_info.total_memory() / 1024 / 1024 / 1024); */

    log::info!("WebView2 Runtime : {:?}", webview_version());
    log::info!("  Fixed          : {:?}", has_fixed_runtime());

    log::info!("Build Profile    : {}", if cfg!(debug_assertions) { "debug" } else { "release" });
    log::info!("  Bundled with   : {}", if is_running_as_appx() { "APPX/MSIX" } else { "NSIS" });
}

pub fn restart_as_appx() -> Result<!> {
    // Never go through explorer.exe / a hardcoded publisher hash: a stale
    // AUMID makes Explorer open This PC / Documents instead of NAI OS.
    let aumid = current_package_family_name()
        .filter(|family| !family.is_empty())
        .map(|family| format!("{family}!App"))
        .unwrap_or_else(|| "NAI.NAIOS_0kmxdvg8axcr2!App".to_string());
    activate_packaged_app(&aumid)?;
    std::process::exit(0);
}

fn current_package_family_name() -> Option<String> {
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;
    use windows::core::PWSTR;

    let mut len = 0u32;
    let _ = unsafe { GetCurrentPackageFamilyName(&mut len, None) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    if unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) }.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let name = String::from_utf16_lossy(&buf[..end]);
    (!name.is_empty()).then_some(name)
}

fn activate_packaged_app(aumid: &str) -> Result<()> {
    use crate::windows_api::Com;
    use windows::Win32::UI::Shell::{
        AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
    };
    Com::run_with_context(|| unsafe {
        let activator: IApplicationActivationManager =
            Com::create_instance(&ApplicationActivationManager)?;
        let app = WindowsString::from_str(aumid);
        let args = WindowsString::from_str("");
        activator.ActivateApplication(app.as_pcwstr(), args.as_pcwstr(), AO_NONE)?;
        Ok(())
    })
}

fn is_uac_enabled() -> bool {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(key) = hklm.open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System")
    else {
        return true; // assume enabled if we can't read
    };
    let enable_lua: u32 = key.get_value("EnableLUA").unwrap_or(1);
    enable_lua != 0
}

pub fn warn_if_elevated(app: &tauri::AppHandle) {
    if is_uac_enabled() && WindowsApi::is_elevated().unwrap_or(false) {
        app.dialog()
            .message(t!("elevated.description"))
            .title(t!("elevated.title"))
            .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
            .show(|_| {});
    }
}

// https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createmutexw
//
// Outcome of the per-session mutex acquisition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceOutcome {
    /// This process owns the mutex: it is the primary GUI instance.
    Primary,
    /// Another GUI instance already owns the mutex for this session.
    Secondary,
    /// The mutex could not be created / queried. Fail closed: the caller must
    /// not initialize widgets with an unknown instance state.
    Failed,
}

static INSTANCE_STATE: std::sync::OnceLock<(InstanceOutcome, u32, String)> =
    std::sync::OnceLock::new();

/// Diagnostics for `slu runtime instance`: (outcome, session id, mutex name).
pub fn instance_status() -> (bool, u32, String) {
    match INSTANCE_STATE.get() {
        Some((outcome, session, name)) => (
            matches!(outcome, InstanceOutcome::Primary),
            *session,
            name.clone(),
        ),
        None => (false, 0, "not-acquired".to_string()),
    }
}

#[allow(dead_code)]
pub fn is_already_running() -> bool {
    matches!(acquire_instance_mutex(), InstanceOutcome::Secondary)
}

pub fn acquire_instance_mutex() -> InstanceOutcome {
    let outcome = unsafe {
        let session_id = WindowsApi::current_session_id();
        let mutex_name = format!("Local\\NAI-OS-Instance-{}", session_id);
        let mutex_name_wide = WindowsString::from_str(&mutex_name);

        // Try to create a named mutex specific to the current session
        let handle = match CreateMutexW(None, true, mutex_name_wide.as_pcwstr()) {
            Ok(handle) => handle,
            Err(err) => {
                // Fail closed in production: with an unknown mutex state we can
                // not prove singleton-ness, so treat as non-primary.
                log::error!(
                    "Failed to create instance mutex ({mutex_name}) for session {session_id}, pid {}, failing closed: {err:?}",
                    std::process::id()
                );
                return {
                    let _ = INSTANCE_STATE.set((InstanceOutcome::Failed, session_id, mutex_name));
                    InstanceOutcome::Failed
                };
            }
        };

        // if mutex existed before, another instance is already running for this session
        let last_error = GetLastError();
        if last_error == ERROR_ALREADY_EXISTS {
            InstanceOutcome::Secondary
        } else {
            // This is the first instance for this session.
            // Keep the handle alive by leaking it (will be released when process exits)
            Box::leak(Box::new(handle));
            InstanceOutcome::Primary
        }
    };

    let session_id = INSTANCE_STATE
        .get()
        .map(|(_, s, _)| *s)
        .unwrap_or_else(WindowsApi::current_session_id);
    let _ = INSTANCE_STATE.set((outcome, session_id, {
        format!("Local\\NAI-OS-Instance-{}", session_id)
    }));

    log::info!(
        "Instance mutex: session={session_id}, pid={}, outcome={outcome:?}, mutex=Local\\NAI-OS-Instance-{session_id}",
        std::process::id()
    );
    outcome
}
