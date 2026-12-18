use std::sync::LazyLock;

use positioning::{AnimationOrchestrator, PositionerBuilder, easings::Easing};
use slu_ipc::messages::{IpcResponse, SvcAction};

use crate::{error::Result, task_scheduler::TaskSchedulerHelper, windows_api::WindowsApi};

static ANIMATION_ORCHESTRATOR: LazyLock<AnimationOrchestrator> =
    LazyLock::new(AnimationOrchestrator::new);

async fn _process_action(command: SvcAction) -> Result<()> {
    match command {
        SvcAction::Stop => crate::exit(0),
        // -----------------------------------------------------------------------
        SvcAction::SetStartup(enabled) => TaskSchedulerHelper::set_run_on_logon(enabled)?,
        SvcAction::ShowWindow { hwnd, command } => WindowsApi::show_window(hwnd, command)?,
        SvcAction::ShowWindowAsync { hwnd, command } => {
            WindowsApi::show_window_async(hwnd, command)?
        }
        SvcAction::SetWindowPosition { hwnd, rect, flags } => WindowsApi::set_position(
            hwnd,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            flags,
        )?,
        SvcAction::DeferWindowPositions {
            list,
            animated,
            animation_duration,
            easing,
        } => {
            let fallback = list.clone();
            let mut builder = PositionerBuilder::new();
            for (hwnd, rect) in list {
                builder.add(
                    hwnd,
                    positioning::rect::Rect {
                        x: rect.left,
                        y: rect.top,
                        width: rect.right - rect.left,
                        height: rect.bottom - rect.top,
                    },
                );
            }

            if !animated {
                builder.place()?;
                return Ok(());
            }

            let easing = Easing::from_name(&easing).unwrap_or(Easing::Linear);
            // The orchestrator will automatically interrupt only the windows in this batch
            // if they're already animating, without affecting other windows.
            // Elevated/UIPI-protected windows can reject the animated placement
            // (Access denied). Fall back to an instant placement for the batch
            // so the layout still lands instead of leaving windows unmoved.
            // on_end is invoked once per failed window; the fallback must run
            // only once or N failures cause N full-batch placements.
            let fell_back = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let fell_back_cb = fell_back.clone();
            ANIMATION_ORCHESTRATOR.animate_batch(
                builder.build(),
                animation_duration,
                easing,
                move |result| {
                    if let Err(err) = result {
                        if fell_back_cb.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            return;
                        }
                        log::warn!(
                            "Animated window placement failed: {err}; falling back to instant placement"
                        );
                        let mut fallback_builder = PositionerBuilder::new();
                        for (hwnd, rect) in fallback.clone() {
                            fallback_builder.add(
                                hwnd,
                                positioning::rect::Rect {
                                    x: rect.left,
                                    y: rect.top,
                                    width: rect.right - rect.left,
                                    height: rect.bottom - rect.top,
                                },
                            );
                        }
                        if let Err(place_err) = fallback_builder.place() {
                            log::error!("Fallback window placement failed: {place_err}");
                        }
                    }
                },
            )?;
        }
        SvcAction::SetForeground(hwnd) => WindowsApi::set_foreground(hwnd)?,
        SvcAction::PostWindowMessage {
            hwnd,
            message,
            wparam,
            lparam,
        } => WindowsApi::post_message(hwnd, message, wparam, lparam)?,
        SvcAction::SetSettings(_settings) => {
            // Full settings are no longer used by the service for shortcut registration.
            // The background sends a pre-resolved SetShortcuts action instead.
        }
        SvcAction::SetShortcuts(shortcuts) => {
            if shortcuts.is_empty() {
                crate::hotkeys::stop_app_shortcuts();
            } else {
                crate::hotkeys::apply_shortcuts(shortcuts)?;
            }
        }
        SvcAction::StartShortcutRegistration => {
            crate::hotkeys::start_shortcut_registration().await?;
        }
        SvcAction::StopShortcutRegistration => {
            crate::hotkeys::stop_shortcut_registration().await?;
        }
        SvcAction::HideNativeTaskbar => crate::shutdown::hide_native_taskbar(),
        SvcAction::RestoreNativeTaskbar => crate::shutdown::restore_native_taskbar()?,
        SvcAction::NotifyRestarting => crate::app_management::notify_restarting(),
        SvcAction::EnsureNativeShell => {
            crate::shutdown::ensure_native_desktop_shell();
        }
        SvcAction::SetUpgradeHold { active } => {
            crate::shutdown::set_upgrade_hold(active);
        }
        SvcAction::TrustPackageCertificate { cer_path, sha256 } => {
            trust_package_certificate(&cer_path, &sha256)?
        }
    }
    Ok(())
}

/// Adds a package signing certificate to `LocalMachine\TrustedPeople` so the
/// bundled MSIX (Files) signed with it can be sideloaded per user. The file
/// content is pinned by SHA-256 so the unprivileged app cannot make the elevated
/// service trust an arbitrary certificate.
fn trust_package_certificate(_cer_path: &str, expected_sha256: &str) -> Result<()> {
    use base64::Engine;
    use std::os::windows::process::CommandExt;
    // No filesystem access to the caller's path, including UNC paths. Import
    // the immutable bytes embedded by OUR build, eliminating replacement races.
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/files-certificate.der"));
    let pinned = env!("NAI_FILES_CERT_SHA256");
    if bytes.is_empty() || pinned.is_empty() || !pinned.eq_ignore_ascii_case(expected_sha256.trim())
    {
        return Err(
            "certificate is not authorized by this service build; rerun the matching installer"
                .into(),
        );
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let script = format!(
        "$ErrorActionPreference='Stop';$certificate=[System.Security.Cryptography.X509Certificates.X509Certificate2]::new([Convert]::FromBase64String('{encoded}'));$store=[System.Security.Cryptography.X509Certificates.X509Store]::new('TrustedPeople','LocalMachine');try{{$store.Open('ReadWrite');$store.Add($certificate)}}finally{{$store.Close();$certificate.Dispose()}}"
    );
    let system32 = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let powershell =
        std::path::Path::new(&system32).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output = std::process::Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x08000000)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "bundled certificate import failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    log::info!("Trusted bundled Files certificate ({pinned}) in LocalMachine\\TrustedPeople");
    Ok(())
}

pub async fn process_action(command: SvcAction) -> IpcResponse {
    log::trace!("Processing action: {:?}", command);
    match _process_action(command).await {
        Ok(()) => IpcResponse::Success,
        Err(err) => IpcResponse::Err(err.to_string()),
    }
}

#[cfg(test)]
mod certificate_tests {
    #[test]
    fn caller_cannot_authorize_a_certificate_or_make_service_read_a_remote_path() {
        let error = super::trust_package_certificate(
            r"\\untrusted.invalid\share\certificate.cer",
            "caller-controlled-pin",
        )
        .unwrap_err();
        assert!(error.to_string().contains("not authorized"));
    }
}
