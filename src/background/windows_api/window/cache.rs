//! Windows have a lot of api to get information about the window.
//! Also provides events for theses to be listened, but some events like fullscreen, maximize, etc.
//! are not standard windows events, so we handle cached windows data to check for these changes, and emit
//! synthetic events for them.

use seelen_core::system_state::{
    FocusedApp, Relaunch, RelaunchArguments, UserAppWindow, WindowAttention,
};

use crate::{utils::get_parts_of_inline_command, windows_api::types::AppUserModelId};

use super::Window;

impl Window {
    /// `Relaunch` info and `prevent_pinning` both only apply to windows with a
    /// property-store assigned umid, so they're derived from it together.
    pub fn relaunch_info(&self, umid: &Option<AppUserModelId>) -> (Option<Relaunch>, bool) {
        let mut prevent_pinning = false;

        let relaunch = match umid {
            Some(AppUserModelId::PropertyStore(_)) => {
                if let Some(cmd) = self.relaunch_command() {
                    let (command, args) = get_parts_of_inline_command(&cmd);
                    let args = args.map(RelaunchArguments::String);

                    let icon = self.relaunch_icon();
                    prevent_pinning = self.prevent_pinning();

                    Some(Relaunch {
                        command,
                        args,
                        working_dir: None,
                        icon,
                    })
                } else {
                    None
                }
            }
            _ => None,
        };

        (relaunch, prevent_pinning)
    }

    pub fn to_serializable(self: &Window) -> UserAppWindow {
        let umid = self.app_user_model_id();
        let (relaunch, prevent_pinning) = self.relaunch_info(&umid);
        let prevent_pinning = prevent_pinning || self.is_uac_prompt();

        let app_name = if self.0.0.is_null() || self.is_desktop() {
            String::from("Desktop")
        } else {
            self.app_display_name().unwrap_or_default()
        };

        let mut data = UserAppWindow {
            hwnd: self.address(),
            monitor: self.monitor().stable_id().unwrap_or_default(),
            title: self.title(),
            app_name,
            is_iconic: self.is_minimized(),
            is_zoomed: self.is_maximized(),
            is_fullscreen: self.is_fullscreen(),
            umid: umid.map(|umid| umid.to_string()),
            process: self.process().to_serializable(),
            prevent_pinning,
            relaunch,
            rect: self.inner_rect().ok(),
            last_foreground_at: 0,
            attention: WindowAttention::None,
            is_pip: self.is_pip(),
            tab_name: self.tab_name(),
            logical_id: String::new(),
            app_key: String::new(),
        };

        // Hosted dock apps (the Lattice dashboard) carry their own identity:
        // the dock must render "NAI Lattice" with the Lattice icon instead of
        // the shell's process name/icon, and must not offer pinning of the
        // shell executable as if it were the panel.
        if let Some(dock) = crate::windows_api::dock_apps::get(self.address()) {
            data.app_name = dock.name;
            if let Some(umid) = dock.umid {
                data.umid = Some(umid);
            }
            data.prevent_pinning = false;
            data.relaunch = Some(Relaunch {
                command: dock.relaunch_command.unwrap_or_else(|| {
                    self.process()
                        .program_path()
                        .map(|path| path.to_string_lossy().to_string())
                        .unwrap_or_default()
                }),
                args: None,
                working_dir: None,
                icon: dock.icon.map(|icon| icon.to_string_lossy().to_string()),
            });
        }

        data
    }

    pub fn as_focused_app_information(&self) -> FocusedApp {
        let process = self.process();
        let is_desktop = self.0.0.is_null() || self.is_desktop();
        let title = self.title();
        let name = if is_desktop {
            String::from("Desktop")
        } else {
            self.app_display_name()
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!title.trim().is_empty()).then(|| title.clone()))
                .or_else(|| {
                    process
                        .program_display_name()
                        .ok()
                        .or_else(|| process.program_exe_name().ok())
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or_default()
        };

        FocusedApp {
            hwnd: self.address(),
            owner_hwnd: self.owner().map(|w| w.address()).unwrap_or(0),
            monitor: self.monitor().stable_id().unwrap_or_default(),
            title,
            class: self.class(),
            name,
            exe: if is_desktop {
                None
            } else {
                process.program_path().ok()
            },
            umid: if is_desktop {
                None
            } else {
                self.app_user_model_id().map(|umid| umid.to_string())
            },
            is_maximized: self.is_maximized(),
            is_fullscreened: self.is_fullscreen(),
            rect: self.inner_rect().ok(),
        }
    }
}
