use windows::Win32::{
    Foundation::{VARIANT_FALSE, VARIANT_TRUE},
    System::TaskScheduler::{
        IEventTrigger, IExecAction2, ITaskFolder, ITaskService, TASK_ACTION_EXEC,
        TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_LUA, TASK_TRIGGER_EVENT,
        TASK_TRIGGER_LOGON, TaskScheduler,
    },
    UI::Shell::FOLDERID_LocalAppData,
};
use windows_core::{BSTR, Interface};

use crate::{
    enviroment::was_installed_using_msix,
    error::Result,
    windows_api::{WindowsApi, com::Com},
};

pub struct TaskSchedulerHelper {}

static GROUP_FOLDER: &str = "\\NAI OS";
static OLD_APP_TASK_NAME: &str = "NAI OS";
static SERVICE_TASK_NAME: &str = "NAI OS Service";
/// names registered by older builds; cleaned up on every (re)registration
static LEGACY_TASK_NAMES: [&str; 3] = ["Seelen UI", "Seelen-UI", "Seelen UI Service"];

impl TaskSchedulerHelper {
    pub(crate) unsafe fn get_task_service() -> Result<ITaskService> {
        unsafe {
            let task_service: ITaskService = Com::create_instance(&TaskScheduler)?;
            task_service.Connect(
                &Default::default(),
                &Default::default(),
                &Default::default(),
                &Default::default(),
            )?;
            Ok(task_service)
        }
    }

    pub(crate) unsafe fn register_task(
        folder: &ITaskFolder,
        task_name: &str,
        task_xml: &BSTR,
    ) -> Result<()> {
        unsafe {
            folder.RegisterTask(
                &task_name.into(),
                task_xml,
                TASK_CREATE_OR_UPDATE.0,
                &Default::default(),
                &Default::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &Default::default(),
            )?;
            log::debug!("Registered task {}", task_name);
            Ok(())
        }
    }

    /// this task handles the startup of the service and the app on login
    pub fn create_service_task() -> Result<()> {
        log::debug!("Creating service task...");
        let service_path = if was_installed_using_msix() {
            WindowsApi::known_folder(FOLDERID_LocalAppData)?
                .join("Microsoft\\WindowsApps\\nai-os-service.exe")
        } else {
            std::env::current_exe()?
        };
        Com::run_with_context(|| unsafe {
            let task_service = Self::get_task_service()?;
            // remove old task as backwards compatibility
            let mut old_task = None;
            if let Ok(seelen_folder) = task_service.GetFolder(&GROUP_FOLDER.into()) {
                old_task = seelen_folder.GetTask(&OLD_APP_TASK_NAME.into()).ok();
                let _ = seelen_folder.DeleteTask(&OLD_APP_TASK_NAME.into(), 0);
                for legacy in LEGACY_TASK_NAMES {
                    old_task = old_task.or_else(|| seelen_folder.GetTask(&legacy.into()).ok());
                    let _ = seelen_folder.DeleteTask(&legacy.into(), 0);
                }
            };
            let root_folder = task_service.GetFolder(&"\\".into())?;

            let task = task_service.NewTask(0)?;
            // Least privilege: NAI OS is a user shell/launcher layer and must
            // not auto-start elevated. Running elevated breaks UIPI (clipboard,
            // window management on unelevated windows) AND makes every logon
            // start trip `warn_if_elevated`, showing a warning dialog on each
            // boot. The service does not perform admin-only work in `setup()` —
            // MSIX runFullTrust already runs it unelevated. TASK_RUNLEVEL_LUA
            // (0) is the non-elevated default.
            task.Principal()?.SetRunLevel(TASK_RUNLEVEL_LUA)?;

            let settings = task.Settings()?;
            settings.SetPriority(2)?;
            settings.SetHidden(VARIANT_TRUE)?;
            settings.SetAllowDemandStart(VARIANT_TRUE)?;
            settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
            settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;

            let triggers = task.Triggers()?;
            if let Some(old) = old_task {
                let old_triggers = old.Definition()?.Triggers()?;
                task.SetTriggers(&old_triggers)?;
            } else {
                triggers.Create(TASK_TRIGGER_LOGON)?;
            }

            let actions = task.Actions()?;
            let exec_action: IExecAction2 = actions.Create(TASK_ACTION_EXEC)?.cast()?;
            exec_action.SetPath(&service_path.to_string_lossy().to_string().into())?;
            exec_action.SetArguments(&"--startup".into())?;

            let mut task_xml = BSTR::new();
            task.XmlText(&mut task_xml)?;
            Self::register_task(
                &root_folder,
                &format!("{GROUP_FOLDER}\\{SERVICE_TASK_NAME}"),
                &task_xml,
            )?;
            Ok(())
        })
    }

    /// Registers the per-user uninstall wallpaper cleanup task. MSIX packages
    /// have no uninstall hook, so the action must live outside the package and
    /// survive its removal. It fires on AppX package-remove deployment events
    /// and at logon (event triggers can be disabled by policy); the script
    /// itself verifies that `NAI.NAIOS` is gone before touching the desktop.
    pub fn register_wallpaper_cleanup(script: &std::path::Path) -> Result<()> {
        let powershell = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        Com::run_with_context(|| unsafe {
            let task_service = Self::get_task_service()?;
            let task_folder = match task_service
                .GetFolder(&crate::wallpaper_cleanup::CLEANUP_TASK_FOLDER.into())
            {
                Ok(folder) => folder,
                Err(_) => {
                    // A raw MSIX install has no installer-created task folder.
                    // Create it; if policy forbids that, register the same task
                    // in the root folder (the cleanup script removes both).
                    let root = task_service.GetFolder(&"\\".into())?;
                    match root.CreateFolder(&"NAI OS".into(), &Default::default()) {
                        Ok(folder) => folder,
                        Err(err) => {
                            log::warn!(
                                "Could not create the \\NAI OS task folder ({err}); \
                                 wallpaper cleanup will be registered in the root task folder"
                            );
                            root
                        }
                    }
                }
            };
            let task = task_service.NewTask(0)?;
            task.RegistrationInfo()?.SetDescription(&BSTR::from(
                "Resets the NAI OS desktop wallpaper after the NAI.NAIOS package is removed.",
            ))?;
            let principal = task.Principal()?;
            principal.SetRunLevel(TASK_RUNLEVEL_LUA)?;
            principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;

            let settings = task.Settings()?;
            settings.SetHidden(VARIANT_TRUE)?;
            settings.SetAllowDemandStart(VARIANT_TRUE)?;
            settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
            settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
            settings.SetStartWhenAvailable(VARIANT_TRUE)?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT10M"))?;

            let triggers = task.Triggers()?;
            triggers.Create(TASK_TRIGGER_LOGON)?;
            let event_trigger: IEventTrigger = triggers.Create(TASK_TRIGGER_EVENT)?.cast()?;
            event_trigger
                .SetSubscription(&BSTR::from(crate::wallpaper_cleanup::APPX_REMOVE_QUERY))?;
            // Let a normal MSIX update remove the old package and register the
            // replacement before the script considers the product gone.
            event_trigger.SetDelay(&BSTR::from("PT1M"))?;

            let actions = task.Actions()?;
            let exec_action: IExecAction2 = actions.Create(TASK_ACTION_EXEC)?.cast()?;
            exec_action.SetPath(&powershell.to_string_lossy().to_string().into())?;
            let arguments = format!(
                "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{}\"",
                script.display()
            );
            exec_action.SetArguments(&arguments.into())?;

            let mut task_xml = BSTR::new();
            task.XmlText(&mut task_xml)?;
            Self::register_task(
                &task_folder,
                crate::wallpaper_cleanup::CLEANUP_TASK_NAME,
                &task_xml,
            )
        })
    }

    pub fn set_run_on_logon(enabled: bool) -> Result<()> {
        Com::run_with_context(|| unsafe {
            let task_service = Self::get_task_service()?;
            // The task is registered by `install` (installer hook), by the
            // settings toggle, or here when an MSIX install never created it.
            // A raw MSIX install has no installer hook; without this self-heal
            // the "start at login" toggle silently did nothing because there
            // was no task to edit. Never re-arm a dev-spawned service.
            let Ok(seelen_folder) = task_service.GetFolder(&GROUP_FOLDER.into()) else {
                if enabled && was_installed_using_msix() {
                    return Self::create_service_task();
                }
                return Ok(());
            };
            let Ok(task) = seelen_folder.GetTask(&SERVICE_TASK_NAME.into()) else {
                if enabled && was_installed_using_msix() {
                    return Self::create_service_task();
                }
                return Ok(());
            };
            let task = task.Definition()?;
            let triggers = task.Triggers()?;
            triggers.Clear()?;
            if enabled {
                triggers.Create(TASK_TRIGGER_LOGON)?;
            }
            let mut task_xml = BSTR::new();
            task.XmlText(&mut task_xml)?;
            Self::register_task(&seelen_folder, SERVICE_TASK_NAME, &task_xml)?;
            Ok(())
        })
    }

    pub fn remove_service_task() -> Result<()> {
        Com::run_with_context(|| unsafe {
            let task_service: ITaskService = Com::create_instance(&TaskScheduler)?;
            task_service.Connect(
                &Default::default(),
                &Default::default(),
                &Default::default(),
                &Default::default(),
            )?;
            if let Ok(seelen_folder) = task_service.GetFolder(&GROUP_FOLDER.into()) {
                let _ = seelen_folder.DeleteTask(&SERVICE_TASK_NAME.into(), 0);
            }
            Ok(())
        })
    }
}
