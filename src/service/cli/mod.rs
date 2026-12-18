pub mod processing;

use slu_ipc::{AppIpc, IPC, ServiceIpc, commands::{AppCli, AppCommand}, messages::{AppMessage, SvcAction}};
use clap::Parser;

use clap::{Arg, ArgAction, Command};

use crate::{
    SERVICE_DISPLAY_NAME,
    enviroment::{add_installation_dir_to_path, remove_installation_dir_from_path},
    error::Result,
    logger::SluServiceLogger,
    task_scheduler::TaskSchedulerHelper,
};

pub struct ServiceSubcommands;
impl ServiceSubcommands {
    pub const INSTALL: &str = "install";
    pub const INSTALL_WALLPAPER_CLEANUP: &str = "install-wallpaper-cleanup";
    pub const UNINSTALL: &str = "uninstall";
    pub const STOP: &str = "stop";
    pub const RESTORE_TASKBAR: &str = "restore-taskbar";
    pub const ENSURE_SHELL: &str = "ensure-shell";
    pub const QUIT_APP: &str = "quit-app";
    pub const WAIT_DOCK_READY: &str = "wait-dock-ready";
    pub const PACKAGE: &str = "package";
    pub const UPGRADE_HOLD: &str = "upgrade-hold";
}

pub fn get_cli() -> Command {
    Command::new(SERVICE_DISPLAY_NAME.to_string())
        .author("NAI")
        .about("NAI OS Command Line Interface.")
        .long_about("NAI OS Command Line Interface.")
        .before_help("")
        .after_help("To read more about NAI OS visit https://nai-os.app")
        .subcommands([
            Command::new(ServiceSubcommands::INSTALL)
                .about("Installs or repairs the service (elevation required)."),
            Command::new(ServiceSubcommands::INSTALL_WALLPAPER_CLEANUP).about(
                "Arms the out-of-package wallpaper uninstall cleanup \
                 (elevation registers the scheduled task; the HKCU logon entry is always written).",
            ),
            Command::new(ServiceSubcommands::UNINSTALL)
                .about("Uninstalls the service (elevation required)."),
            Command::new(ServiceSubcommands::STOP).about("Stops the service."),
            Command::new(ServiceSubcommands::RESTORE_TASKBAR).about(
                "Shows the native Windows taskbar (primary + secondary monitors) if a \
                 previous NAI OS process left it hidden.",
            ),
            Command::new(ServiceSubcommands::ENSURE_SHELL)
                .about("Ensures the Windows Desktop Shell (Shell_TrayWnd/Progman) is alive."),
            Command::new(ServiceSubcommands::QUIT_APP)
                .about("Gracefully exits the running NAI OS shell so the native taskbar restores cleanly."),
            Command::new(ServiceSubcommands::WAIT_DOCK_READY)
                .about("Waits until NAI OS widgetsReady and Dock visibility report healthy.")
                .arg(
                    Arg::new("timeout-secs")
                        .long("timeout-secs")
                        .value_parser(clap::value_parser!(u64))
                        .default_value("30"),
                ),
            Command::new(ServiceSubcommands::PACKAGE)
                .about("Forwards split component package commands to the running NAI OS instance.")
                .arg(
                    Arg::new("args")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true),
                ),
            Command::new(ServiceSubcommands::UPGRADE_HOLD)
                .about("Holds or releases native taskbar restoration during a brief core MSIX upgrade.")
                .arg(
                    Arg::new("clear")
                        .long("clear")
                        .action(clap::ArgAction::SetTrue),
                ),
        ])
        .args([Arg::new("startup")
            .short('S')
            .long("startup")
            .action(ArgAction::SetTrue)
            .help("Indicates that the app was invoked from the start up action.")])
}

/// Handles the CLI and exits the process with 0 if it should
pub async fn handle_console_client() -> Result<()> {
    let matches = get_cli().get_matches();
    let subcommand = matches.subcommand();

    match subcommand {
        Some((ServiceSubcommands::INSTALL, _)) => {
            restore_taskbar_best_effort();
            add_installation_dir_to_path()?;
            TaskSchedulerHelper::create_service_task()?;
            // Installers run elevated, which is the one context where Task
            // Scheduler creation is allowed. Arm the event-driven uninstall
            // cleanup here; the unprivileged service start still arms the HKCU
            // logon fallback on machines that deny task creation.
            crate::log_error!(
                crate::wallpaper_cleanup::ensure_registered(),
                "wallpaper cleanup registration"
            );
        }
        Some((ServiceSubcommands::INSTALL_WALLPAPER_CLEANUP, _)) => {
            // Elevated installers use this to arm the event-driven cleanup even
            // when they do not re-run the full service install. The HKCU logon
            // entry is written regardless; only the scheduled task needs power.
            crate::wallpaper_cleanup::ensure_registered_for_installer()?;
        }
        Some((ServiceSubcommands::UNINSTALL, _)) => {
            // The shell hides the native taskbar while it runs. Uninstalling
            // must hand a usable desktop back, even if the shell is dead.
            restore_taskbar_best_effort(); // MSIX itself has no uninstall hook; this explicit service
            // uninstall runs while the package still exists, so reset the
            // wallpaper here as well as in the out-of-package cleanup task.
            crate::wallpaper_cleanup::reset_for_uninstall();
            SluServiceLogger::uninstall_old_logging()?;
            remove_installation_dir_from_path()?;
            TaskSchedulerHelper::remove_service_task()?;
        }
        Some((ServiceSubcommands::STOP, _)) => {
            ServiceIpc::send(SvcAction::Stop).await?;
        }
        Some((ServiceSubcommands::RESTORE_TASKBAR, _)) => {
            restore_taskbar_best_effort();
        }
        Some((ServiceSubcommands::ENSURE_SHELL, _)) => {
            if !crate::shutdown::ensure_native_desktop_shell() {
                return Err("Windows Desktop Shell did not appear".into());
            }
        }
        Some((ServiceSubcommands::QUIT_APP, _)) => {
            if AppIpc::can_stablish_connection() {
                let _ = AppIpc::send(AppMessage::Command(AppCommand::Quit)).await;
                for _ in 0..25 {
                    if !AppIpc::can_stablish_connection() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }
        }
        Some((ServiceSubcommands::WAIT_DOCK_READY, sub_m)) => {
            let timeout_secs = sub_m.get_one::<u64>("timeout-secs").copied().unwrap_or(30);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
            loop {
                if AppIpc::can_stablish_connection()
                    && let Ok(Some(json)) = AppIpc::send_sync_for_payload(
                        &AppMessage::HealthQuery,
                        std::time::Duration::from_secs(2),
                    )
                    && let Ok(val) = serde_json::from_str::<serde_json::Value>(&json)
                {
                    let widgets_ready = val.get("widgetsReady").and_then(|v| v.as_bool()).unwrap_or(false);
                    let weg_enabled = val.get("wegEnabled").and_then(|v| v.as_bool()).unwrap_or(true);
                    let dock_visible = val.get("dockVisible").and_then(|v| v.as_bool()).unwrap_or(false);
                    if widgets_ready && (!weg_enabled || dock_visible) {
                        println!("{json}");
                        break;
                    }
                }
                if std::time::Instant::now() >= deadline {
                    return Err(format!("Timed out after {timeout_secs}s waiting for NAI OS Dock readiness").into());
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        }
        Some((ServiceSubcommands::UPGRADE_HOLD, sub_m)) => {
            let active = !sub_m.get_flag("clear");
            if ServiceIpc::can_stablish_connection() {
                ServiceIpc::send(SvcAction::SetUpgradeHold { active }).await?;
            }
        }
        Some((ServiceSubcommands::PACKAGE, sub_m)) => {
            let mut forwarded = vec!["nai-os-cli.exe".to_string(), "package".to_string()];
            if let Some(args) = sub_m.get_many::<String>("args") {
                forwarded.extend(args.cloned());
            }
            AppCli::try_parse_from(&forwarded).map_err(|e| e.to_string())?;
            if let Some(payload) = AppIpc::send_sync_for_payload(
                &AppMessage::Cli(forwarded),
                std::time::Duration::from_secs(30),
            )? {
                println!("{payload}");
            }
        }
        _ => {}
    }

    if subcommand.is_some() {
        std::process::exit(0);
    }
    Ok(())
}

/// Force-shows the native taskbars without needing the running service (and
/// without requiring that this process hid them). Never fails the caller: a
/// repair/uninstall must proceed even when there is no shell to talk to.
fn restore_taskbar_best_effort() {
    match crate::shutdown::force_restore_native_taskbar() {
        Ok(0) => log::debug!("No native taskbar windows found to restore"),
        Ok(count) => log::info!("Restored {count} native taskbar window(s)"),
        Err(err) => log::warn!("Could not restore the native taskbar: {err:?}"),
    }
}
