use clap::Parser;
use slu_ipc::{
    AppIpc,
    commands::{AppCli, AppCommand},
    messages::{AppMessage, IpcResponse},
};
use tauri::Manager;

use crate::{
    cli::{process_app_command, uri::process_uri},
    error::{Result, ResultLogExt},
    modules::system_tray::SystemTrayManager,
    widgets::manager::WIDGET_MANAGER,
};

pub struct SelfPipe;
impl SelfPipe {
    async fn handle_raw_cli_message(argv: Vec<String>) -> Result<Option<String>> {
        if argv.is_empty() {
            return Ok(None);
        }

        // Normalize argv: always use a fixed program name as argv[0] for clap.
        // The first element may be an executable path (NAI-OS.exe, nai-os-cli.exe, etc.)
        // or already a subcommand when called internally.
        let normalized: Vec<String> =
            if argv[0].ends_with(".exe") || argv[0].contains('\\') || argv[0].contains('/') {
                std::iter::once("NAI-OS.exe".to_string())
                    .chain(argv.into_iter().skip(1))
                    .collect()
            } else {
                std::iter::once("NAI-OS.exe".to_string())
                    .chain(argv)
                    .collect()
            };

        match AppCli::try_parse_from(&normalized) {
            Ok(cli) => {
                if let Some(command) = cli.command {
                    return process_app_command(command).await;
                }

                let mut values = vec![];
                if cli.boot {
                    values.push(crate::boot::snapshot(None));
                }
                if cli.instances {
                    values.push(crate::boot::instance_count());
                }
                match values.len() {
                    0 => Ok(None),
                    1 => Ok(Some(values[0].to_string())),
                    _ => Ok(Some(
                        serde_json::json!({
                            "boot": values[0],
                            "instances": values[1],
                        })
                        .to_string(),
                    )),
                }
            }
            Err(_) => Ok(None),
        }
    }

    async fn handle_message(message: AppMessage) -> IpcResponse {
        match message {
            AppMessage::Cli(argv) => match Self::handle_raw_cli_message(argv).await {
                Ok(Some(data)) => return IpcResponse::Data(data),
                Ok(None) => {}
                Err(err) => {
                    log::error!("Failed to process command: {err}");
                    return IpcResponse::Err(err.to_string());
                }
            },
            AppMessage::Command(cmd) => match process_app_command(cmd).await {
                Ok(Some(data)) => return IpcResponse::Data(data),
                Ok(None) => {}
                Err(err) => {
                    log::error!("Failed to process command: {err}");
                    return IpcResponse::Err(err.to_string());
                }
            },
            AppMessage::OpenUri(uri) => {
                tokio::spawn(async move {
                    process_uri(&uri).await.log_error();
                });
            }
            AppMessage::TrayChanged(event) => {
                SystemTrayManager::handle_tray_event(event);
            }
            AppMessage::Debug(_msg) => {}
            AppMessage::HealthQuery => {
                // Widgets ready = at least one pod mounted. A shell whose IPC
                // pipe is up while every webview creation failed (transient
                // boot-time WebView2 failure) answers `false` here, which lets
                // the service watchdog restore the native taskbar and restart
                // the app instead of leaving the desktop without any taskbar.
                //
                // With the dock enabled, "healthy" additionally requires a
                // ready `@seelen/weg` pod: the dock is the taskbar replacement,
                // and a shell that mounted other widgets while the dock is dead
                // would otherwise keep the native taskbar hidden with nothing
                // to replace it. With the dock disabled the native taskbar is
                // visible, so any mounted widget proves the shell is alive.
                let any_ready = WIDGET_MANAGER.has_any_ready();
                let weg_enabled = crate::state::application::FULL_STATE
                    .load()
                    .is_weg_enabled();
                let dock_ready =
                    WIDGET_MANAGER.is_widget_ready(&seelen_core::resource::WidgetId::known_weg());
                // Pod readiness is NOT window visibility: the dock webview window
                // can vanish while its pod stays Ready, leaving the native
                // taskbar hidden with nothing to replace it. The service
                // supervisor reconciles the taskbar from this real state.
                //
                // Enumerate ONLY once the WEG pod is ready. During widget
                // creation Tauri's manager lock is held by the builder, and
                // enumerating from this IPC thread then blocks this handler; the
                // frontend's `Widget.self.ready` call queues behind it and the
                // boot deadlocks (first boot after an install). The window state
                // is only meaningful after mount anyway.
                let (dock_windows, dock_visible_count, dock_visible) = if dock_ready {
                    let windows: Vec<_> = crate::app::get_app_handle()
                        .webview_windows()
                        .into_iter()
                        .filter(|(label, _)| {
                            crate::widgets::webview::WidgetWebviewLabel::try_from_raw(label)
                                .is_ok_and(|parsed| {
                                    parsed.is_widget(&seelen_core::resource::WidgetId::known_weg())
                                })
                        })
                        .collect();
                    // EVERY dock window must be visible: one visible monitor must
                    // not hide both native taskbars while the other has no dock.
                    let visible_count = windows
                        .iter()
                        .filter(|(_, window)| window.is_visible().unwrap_or(false))
                        .count();
                    let visible = !windows.is_empty() && visible_count == windows.len();
                    (windows.len(), visible_count, visible)
                } else {
                    (0usize, 0usize, false)
                };
                let ready = any_ready && (!weg_enabled || dock_ready);
                log::trace!(
                    "Health query answered: widgets_ready={ready} (any={any_ready} weg_enabled={weg_enabled} dock={dock_ready} dock_visible={dock_visible} dock_visible_count={dock_visible_count} dock_windows={dock_windows})"
                );
                return IpcResponse::Data(
                    serde_json::json!({
                        "widgetsReady": ready,
                        "dockVisible": dock_visible,
                        "dockVisibleCount": dock_visible_count,
                        "dockWindows": dock_windows,
                        "wegEnabled": weg_enabled,
                    })
                    .to_string(),
                );
            }
        }

        IpcResponse::Success
    }

    pub fn start_listener() -> Result<()> {
        AppIpc::start(Self::handle_message)?;
        Ok(())
    }

    pub async fn request_open_settings() -> Result<()> {
        AppIpc::send(AppMessage::Command(AppCommand::Settings)).await?;
        Ok(())
    }
}
