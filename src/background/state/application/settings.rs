use std::path::Path;

use seelen_core::{
    handlers::SeelenEvent,
    state::{CssStyles, Dialog, DialogContent, Settings},
};

use crate::{
    app::{SeelenUI, emit_to_webviews},
    error::{Result, ResultLogExt},
    resources::ResourceManager,
    utils::constants::SEELEN_COMMON,
    widgets::{
        manager::WIDGET_MANAGER, trigger_dialog_backend, window_manager::state_v2::WM_STATE,
    },
};

use super::AppSettings;

impl AppSettings {
    pub(super) fn emit_settings(&self) -> Result<()> {
        emit_to_webviews(SeelenEvent::StateSettingsChanged, &self.settings);
        SeelenUI::on_settings_change(self)?;
        WIDGET_MANAGER.reconcile().log_error();
        WM_STATE.lock().on_settings_changed();
        Ok(())
    }

    pub(super) fn read_settings() -> Settings {
        let path = SEELEN_COMMON.settings_path();
        if path.exists() {
            match Settings::load(path) {
                Ok(mut settings) => {
                    // Baseline dock: flush against the screen edge (no margin —
                    // the Y2K panel sits right on the edge, square corners).
                    // Deliberately only resets the margin, not user layout
                    // (positions / pinned apps stay as configured).
                    settings.by_widget.weg.margin = 0;
                    return settings;
                }
                Err(err) => {
                    log::error!("Failed to read settings: {err}");
                    show_corrupted_state_to_user(SEELEN_COMMON.settings_path());
                }
            }
        }
        // First-run seed: if a curated OS seed bundle ships with the package,
        // initialize new installations from its `settings` block.
        let seed_path = SEELEN_COMMON
            .app_resource_dir()
            .join("static/provision/default-os-seed.json");
        if let Ok(raw) = std::fs::read_to_string(&seed_path)
            && let Ok(root) = serde_json::from_str::<serde_json::Value>(&raw)
        {
            let candidate = root.get("settings").cloned().unwrap_or(root);
            if let Ok(mut seeded) = serde_json::from_value::<Settings>(candidate) {
                seeded.monitors_v3.clear();
                seeded.by_widget.weg.margin = 0;
                // A packaged seed bundle is still a *first-run* default, not a
                // user choice: NAI Solaris is the shell theme new installs get.
                seeded.activate_solaris_default_theme();
                let _ = seeded.save(path);
                return seeded;
            }
        }
        Settings::default()
    }

    /// Resources id changed for remote/downloaded resources.
    pub(super) fn migration_v2_5_0(&mut self, resources: &ResourceManager) -> Result<()> {
        resources.themes.iter_sync(|new_id, theme| {
            let Some(remote) = &theme.metadata.internal.remote else {
                return true;
            };

            let Some(old_id) = remote.deprecated_id.clone() else {
                return true;
            };
            let old_id = old_id.into();

            if let Some(config) = self.settings.by_theme.remove(&old_id) {
                self.settings.by_theme.insert(new_id.clone(), config);
            };

            for id in &mut self.settings.active_themes {
                if id == &old_id {
                    *id = new_id.clone();
                }
            }
            true
        });

        resources.wallpapers.iter_sync(|new_id, wallpaper| {
            let Some(remote) = &wallpaper.metadata.internal.remote else {
                return true;
            };

            let Some(old_id) = remote.deprecated_id.clone() else {
                return true;
            };
            let old_id = old_id.into();

            if let Some(config) = self.settings.by_wallpaper.remove(&old_id) {
                self.settings.by_wallpaper.insert(new_id.clone(), config);
            };

            for collection in &mut self.settings.wallpaper_collections {
                for id in &mut collection.wallpapers {
                    if id == &old_id {
                        *id = new_id.clone();
                    }
                }
            }
            true
        });

        resources.widgets.iter_sync(|k, v| {
            let Some(remote) = &v.metadata.internal.remote else {
                return true;
            };

            let Some(old_id) = remote.deprecated_id.clone() else {
                return true;
            };
            let old_id = old_id.into();

            if let Some(config) = self.settings.by_widget.others.remove(&old_id) {
                self.settings.by_widget.others.insert(k.clone(), config);
            };

            self.settings.monitors_v3.values_mut().for_each(|monitor| {
                if let Some(config) = monitor.by_widget.remove(&old_id) {
                    monitor.by_widget.insert(k.clone(), config);
                };
            });
            true
        });

        Ok(())
    }

    /// Sanitize wallpaper collections to remove non-existent wallpaper IDs
    pub(super) fn sanitize_wallpaper_collections(&mut self, resources: &ResourceManager) -> bool {
        let mut changed = false;
        for collection in &mut self.settings.wallpaper_collections {
            let original_len = collection.wallpapers.len();
            collection
                .wallpapers
                .retain(|wallpaper_id| resources.wallpapers.contains_sync(wallpaper_id));
            if collection.wallpapers.len() != original_len {
                changed = true;
            }
        }
        changed
    }

    /// Ensure new installations have `nai_os_wallpaper_3.png` provisioned,
    /// enabled (`by_widget.wall.enabled = true`), and bound as `default_collection`
    /// in `settings.json` once `ResourceManager` has imported the seeded asset.
    pub(super) fn ensure_default_wallpaper_collection(
        &mut self,
        resources: &ResourceManager,
    ) -> bool {
        let has_valid_default = self
            .settings
            .by_widget
            .wall
            .default_collection
            .and_then(|id| {
                self.settings
                    .wallpaper_collections
                    .iter()
                    .find(|c| c.id == id)
            })
            .is_some_and(|c| !c.wallpapers.is_empty());
        if has_valid_default {
            return false;
        }

        let mut default_wall_id = None;
        resources.wallpapers.iter_sync(|id, wall| {
            let matches_file = wall.filename.as_deref() == Some("nai_os_wallpaper_3.png");
            let matches_name = wall
                .metadata
                .display_name
                .values()
                .any(|v| v == "nai_os_wallpaper_3.png");
            if matches_file || matches_name {
                default_wall_id = Some(id.clone());
                return false;
            }
            true
        });

        let Some(wall_id) = default_wall_id else {
            return false;
        };

        let collection_id = if let Some(existing) = self
            .settings
            .wallpaper_collections
            .iter()
            .find(|c| c.wallpapers.contains(&wall_id))
        {
            existing.id
        } else {
            let collection = seelen_core::state::WallpaperCollection {
                id: uuid::Uuid::new_v4(),
                name: "nai_os_wallpaper_3.png".to_owned(),
                wallpapers: vec![wall_id],
                hidden: true,
            };
            let id = collection.id;
            self.settings.wallpaper_collections.push(collection);
            id
        };

        self.settings.by_widget.wall.default_collection = Some(collection_id);
        self.settings.by_widget.wall.enabled = true;
        true
    }

    pub fn write_settings(&self) -> Result<()> {
        // Publish the live state FIRST. The dock, wallpaper manager and WM read
        // from `StateSettingsChanged`; if the disk write fails (locked/readonly
        // profile, AV, MSIX redirection) the user must still get the setting
        // they just changed instead of being stranded on the previous config.
        let emit_result = self.emit_settings();
        let save_result = self.settings.save(SEELEN_COMMON.settings_path());
        if let Err(err) = &save_result {
            log::error!(
                "Failed to persist settings to {}: {err} (live settings were still emitted)",
                SEELEN_COMMON.settings_path().display()
            );
        }
        if let Err(err) = &emit_result {
            log::error!("Failed to emit settings change: {err}");
        }
        save_result
            .map_err(crate::error::AppError::from)
            .and(emit_result)
    }
}

fn show_corrupted_state_to_user(path: &Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let dialog = Dialog {
            title: vec![DialogContent::Group {
                items: vec![
                    DialogContent::Icon {
                        name: "BiSolidError".to_string(),
                        styles: Some(
                            CssStyles::new()
                                .add("color", "var(--color-red-800)")
                                .add("height", "1.2rem"),
                        ),
                    },
                    DialogContent::Text {
                        value: t!("runtime.corrupted_data").to_string(),
                        styles: None,
                    },
                ],
                styles: Some(CssStyles::new().add("alignItems", "center")),
            }],
            content: vec![
                DialogContent::Text {
                    value: t!("runtime.corrupted_file").to_string(),
                    styles: None,
                },
                DialogContent::Text {
                    value: format!("{}: {:?}", t!("runtime.corrupted_file_path"), path),
                    styles: None,
                },
            ],
            ..Default::default()
        };

        trigger_dialog_backend(dialog).log_error();
    });
}
