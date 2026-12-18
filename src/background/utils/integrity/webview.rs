use base64::Engine;
use tauri::webview_version;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_shell::ShellExt;

use crate::{app::get_app_handle, error::Result};

use super::IntegrityError;

pub fn validate_webview_runtime() -> std::result::Result<(), IntegrityError> {
    match webview_version() {
        Ok(version) => {
            let major: u32 = version
                .split('.')
                .next()
                .unwrap_or("0")
                .parse()
                .unwrap_or(0);
            if major < 110 {
                Err(IntegrityError::WebviewRuntimeOutdated)
            } else {
                Ok(())
            }
        }
        Err(_) => Err(IntegrityError::WebviewRuntimeNotInstalled),
    }
}

pub fn show_not_installed_dialog(app: &tauri::AppHandle) -> Result<()> {
    let ok_pressed = app
        .dialog()
        .message(t!("runtime.not_found_description"))
        .title(t!("runtime.not_found"))
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCustom(
            t!("runtime.download").to_string(),
        ))
        .blocking_show();
    if ok_pressed {
        open_webview2_download(app)?;
    }
    Ok(())
}

pub fn show_outdated_dialog(app: &tauri::AppHandle) -> Result<()> {
    let ok_pressed = app
        .dialog()
        .message(t!("runtime.outdated_description", min_version = "110"))
        .title(t!("runtime.outdated"))
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCustom(
            t!("runtime.download").to_string(),
        ))
        .blocking_show();
    if ok_pressed {
        open_webview2_download(app)?;
    }
    Ok(())
}

fn open_webview2_download(app: &tauri::AppHandle) -> Result<()> {
    let url = "https://developer.microsoft.com/en-us/microsoft-edge/webview2/?form=MA13LH#download";
    #[allow(deprecated)]
    app.shell().open(url, None)?;
    Ok(())
}

/// Try creating a webview window, tauri for some reason could panic stopping the setup hook and for some reason
/// the panic hook is not catching this so this implementation is a workaround for that.
/// Creating the first WebView2 environment can take longer on a cold profile.
const STARTUP_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// A single create/destroy round-trip through the event loop.
fn probe_webview_once() -> tokio::sync::oneshot::Receiver<std::result::Result<(), String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();

    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let label = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("@seelen/integrity");
            // Warm the SAME WebView2 user-data folder AND environment options the
            // widgets use (the `gpu` default; the wallpaper widget forces HW
            // acceleration onto it too). First environment/profile creation is the
            // most expensive webview cost on a fresh install — paying it here
            // overlaps with resource and state loading instead of stalling the
            // first widget webview.
            //
            // The environment options (additional browser args) are part of the
            // browser-process identity: a probe that warms the folder with default
            // options leaves a browser process that the widgets — which request the
            // same folder with different args — cannot join. WebView2 then fails
            // every widget creation with 0x8007139F ("the group or resource is not
            // in the correct state to perform the requested operation") until the
            // probe's browser process exits, which on a fast startup it never does
            // in time. The probe must be indistinguishable from the first widget.
            let args = crate::widgets::webview::WebviewArgs::create(true, false);
            let data_directory = args.data_directory();
            let window = tauri::WebviewWindowBuilder::new(
                get_app_handle(),
                &label,
                tauri::WebviewUrl::App("vanilla/integrity/index.html".into()),
            )
            .devtools(crate::utils::webview_security::are_devtools_authorized())
            .visible(false)
            .transparent(true)
            .data_directory(data_directory)
            .additional_browser_args(&args.to_string())
            .build()?;
            window.hwnd()?; // build could not fail so we check for the handle.
            window.destroy()?; // close the fake window
            Ok(())
        })();
        let _ = tx.send(result.map_err(|error| error.to_string()));
    });

    rx
}

fn evaluate_probe_result(
    outcome: std::result::Result<
        std::result::Result<std::result::Result<(), String>, tokio::sync::oneshot::error::RecvError>,
        tokio::time::error::Elapsed,
    >,
) -> bool {
    match outcome {
        Ok(Ok(Ok(()))) => {
            log::info!("Webview optimal state confirmed.");
            true
        }
        Ok(Ok(Err(error))) => {
            log::error!("Webview startup probe failed: {error}");
            false
        }
        Ok(Err(_)) => {
            log::error!("Webview startup probe exited before reporting its result.");
            false
        }
        Err(_) => {
            log::error!("Webview startup probe timed out after {STARTUP_PROBE_TIMEOUT:?}.");
            false
        }
    }
}

pub async fn check_for_webview_optimal_state() -> bool {
    log::info!("Testing webview optimal state...");
    let rx = probe_webview_once();
    evaluate_probe_result(tokio::time::timeout(STARTUP_PROBE_TIMEOUT, rx).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn webview_probe_distinguishes_success_error_disconnect_and_timeout() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(()));
        assert!(evaluate_probe_result(
            tokio::time::timeout(Duration::from_millis(50), rx).await
        ));

        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Err("creation failed".to_string()));
        assert!(!evaluate_probe_result(
            tokio::time::timeout(Duration::from_millis(50), rx).await
        ));

        let (tx, rx) = tokio::sync::oneshot::channel::<std::result::Result<(), String>>();
        drop(tx);
        assert!(!evaluate_probe_result(
            tokio::time::timeout(Duration::from_millis(50), rx).await
        ));

        let (_tx, rx) = tokio::sync::oneshot::channel::<std::result::Result<(), String>>();
        assert!(!evaluate_probe_result(
            tokio::time::timeout(Duration::from_millis(5), rx).await
        ));
    }

    use std::time::Duration;
}
