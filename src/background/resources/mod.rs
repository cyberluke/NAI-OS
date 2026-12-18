pub mod cli;
pub mod commands;
mod emitters;
pub mod icon_theme;
mod system_icon_pack;
pub mod user_icon_pack;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use seelen_core::{
    handlers::SeelenEvent,
    resource::{
        IconPackId, PluginId, ResourceId, ResourceKind, SluResource, ThemeId, WallpaperId, WidgetId,
    },
    state::{IconPack, Plugin, Theme, Wallpaper, WallpaperCollection, Widget},
};
use uuid::Uuid;

use crate::{
    app::emit_to_webviews,
    error::{Result, ResultLogExt},
    state::application::FULL_STATE,
    utils::{constants::SEELEN_COMMON, date_based_hex_id, lock_free::TracedMutex},
};

pub static RESOURCES: LazyLock<Arc<ResourceManager>> =
    LazyLock::new(|| Arc::new(ResourceManager::default()));

#[derive(Default)]
pub struct ResourceManager {
    pub themes: scc::HashMap<ThemeId, Arc<Theme>>,
    pub plugins: scc::HashMap<PluginId, Arc<Plugin>>,
    pub widgets: scc::HashMap<WidgetId, Arc<Widget>>,
    pub wallpapers: scc::HashMap<WallpaperId, Arc<Wallpaper>>,
    /// this list doesn't include the system icon pack, this is managed by the system_icon_pack field.
    pub icon_packs: scc::HashMap<IconPackId, Arc<IconPack>>,
    /// current system icon pack
    pub system_icon_pack: Arc<TracedMutex<Option<IconPack>>>,
    /// list of manual loaded resources
    pub manual: scc::HashSet<PathBuf>,
}

impl ResourceManager {
    #[rustfmt::skip]
    pub async fn initialize(&self) {
        // measuring here doesn't make sense because all are loaded in parallel
        // using all available cores/threads acting as single task, so all finish at the same time.
        tokio::try_join!(
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::Theme, true).await.log_error()
            }),
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::Plugin, true).await.log_error()
            }),
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::Widget, true).await.log_error()
            }),
            tokio::spawn(async move {
               RESOURCES.load_all_of_type(ResourceKind::Wallpaper, true).await.log_error()
            }),
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::IconPack, true).await.log_error()
            }),
        ).log_error();

        /* crate::measure!("Themes", self.load_all_of_type(ResourceKind::Theme, true).await).log_error();
        crate::measure!("Plugins", self.load_all_of_type(ResourceKind::Plugin, true).await).log_error();
        crate::measure!("Widgets", self.load_all_of_type(ResourceKind::Widget, true).await).log_error();
        crate::measure!("Wallpapers", self.load_all_of_type(ResourceKind::Wallpaper, true).await).log_error();
        crate::measure!("IconPacks", self.load_all_of_type(ResourceKind::IconPack, true).await).log_error(); */
    }

    /// Reload static/package-backed resource collections after an automatic
    /// package rollback or overlay refresh without touching user wallpapers.
    pub async fn reload(&self) {
        tokio::try_join!(
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::Theme, false).await.log_error()
            }),
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::Plugin, false).await.log_error()
            }),
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::Widget, false).await.log_error()
            }),
            tokio::spawn(async move {
                RESOURCES.load_all_of_type(ResourceKind::IconPack, false).await.log_error()
            }),
        )
        .log_error();
        self.emit_themes();
        self.emit_plugins();
        self.emit_widgets().log_error();
        self.emit_icon_packs();
    }

    /// Returns the id of the resource that was loaded, if any (e.g. a deprecated theme
    /// or the system icon pack are loaded but don't produce an activatable resource id).
    pub async fn load(&self, kind: &ResourceKind, path: &Path) -> Result<Option<ResourceId>> {
        let id = match kind {
            ResourceKind::Theme => {
                let mut theme = Theme::load(path).await?;
                if theme.id.starts_with("@deprecated") {
                    return Ok(None);
                }
                theme.metadata.internal.bundled =
                    path.starts_with(SEELEN_COMMON.bundled_themes_path())
                        || crate::modules::packages::is_package_override_path(path);
                let id = (*theme.id).clone();
                self.themes
                    .upsert_async(theme.id.clone(), Arc::new(theme))
                    .await;
                id
            }
            ResourceKind::Widget => {
                let mut widget = Widget::load(path).await?;
                widget.metadata.internal.bundled =
                    path.starts_with(SEELEN_COMMON.bundled_widgets_path())
                        || crate::modules::packages::is_package_override_path(path);

                widget
                    .plugins
                    .retain(|plugin| !plugin.metadata.internal.path.starts_with(path));

                for mut plugin in widget.plugins.clone() {
                    plugin.metadata.internal = widget.metadata.internal.clone();
                    // plugins inherit the parent widget's premium flag
                    plugin.metadata.premium |= widget.metadata.premium;
                    self.plugins
                        .upsert_async(plugin.id.clone(), Arc::new(plugin))
                        .await;
                }

                let id = (*widget.id).clone();
                self.widgets
                    .upsert_async(widget.id.clone(), Arc::new(widget))
                    .await;
                id
            }
            ResourceKind::Plugin => {
                let mut plugin = Plugin::load(path).await?;
                plugin.metadata.internal.bundled =
                    path.starts_with(SEELEN_COMMON.bundled_plugins_path())
                        || crate::modules::packages::is_package_override_path(path);
                let id = (*plugin.id).clone();
                self.plugins
                    .upsert_async(plugin.id.clone(), Arc::new(plugin))
                    .await;
                id
            }
            ResourceKind::Wallpaper => {
                let path_is_file = tokio::fs::metadata(path)
                    .await
                    .map(|m| m.is_file())
                    .unwrap_or(false);
                if path_is_file {
                    let Some(extension) = path.extension() else {
                        return Err("Wallpaper has no extension".into());
                    };

                    let extension = extension.to_string_lossy().to_lowercase();
                    if Wallpaper::SUPPORTED_IMAGES.contains(&extension.as_ref())
                        || Wallpaper::SUPPORTED_VIDEOS.contains(&extension.as_ref())
                    {
                        let wallpaper = Wallpaper::create_from_file(
                            path,
                            &SEELEN_COMMON
                                .user_wallpapers_path()
                                .join(date_based_hex_id()),
                            // copy if file is outside of user wallpapers (ex: Desktop)
                            !path.starts_with(SEELEN_COMMON.user_wallpapers_path()),
                        )
                        .await?;
                        let id = (*wallpaper.id).clone();
                        self.wallpapers
                            .upsert_async(wallpaper.id.clone(), Arc::new(wallpaper))
                            .await;
                        return Ok(Some(id));
                    }
                    return Ok(None);
                }

                let wallpaper = Wallpaper::load(path).await?;
                let id = (*wallpaper.id).clone();
                self.wallpapers
                    .upsert_async(wallpaper.id.clone(), Arc::new(wallpaper))
                    .await;
                id
            }
            ResourceKind::IconPack => {
                let is_system = path == SEELEN_COMMON.system_icon_pack_path();
                if is_system {
                    // Check before awaiting — never hold MutexGuard across an await point
                    let needs_load = self.system_icon_pack.lock().is_none();
                    if needs_load {
                        let mut icon_pack = IconPack::load(path).await?;
                        icon_pack.metadata.internal.bundled = true;
                        // we only read the system icon pack once, after that it is entirely runtime managed
                        *self.system_icon_pack.lock() = Some(icon_pack);
                    }
                    return Ok(None);
                }

                let mut icon_pack = IconPack::load(path).await?;
                icon_pack.metadata.internal.bundled =
                    path.starts_with(SEELEN_COMMON.bundled_icons_path())
                        || crate::modules::packages::is_package_override_path(path);
                let id = (*icon_pack.id).clone();
                self.icon_packs
                    .upsert_async(icon_pack.id.clone(), Arc::new(icon_pack))
                    .await;
                id
            }
            ResourceKind::SoundPack => {
                // feature not implemented
                return Ok(None);
            }
        };
        Ok(Some(id))
    }

    pub fn unload(&self, kind: &ResourceKind, path: &Path) {
        match kind {
            ResourceKind::Theme => {
                self.themes
                    .retain_sync(|_, v| v.metadata.internal.path != path);
            }
            ResourceKind::Widget => {
                self.plugins
                    .retain_sync(|_, v| v.metadata.internal.path != path);
                self.widgets
                    .retain_sync(|_, v| v.metadata.internal.path != path);
            }
            ResourceKind::Plugin => {
                self.plugins
                    .retain_sync(|_, v| v.metadata.internal.path != path);
            }
            ResourceKind::Wallpaper => {
                self.wallpapers
                    .retain_sync(|_, v| v.metadata.internal.path != path);
            }
            ResourceKind::IconPack => {
                self.icon_packs
                    .retain_sync(|_, v| v.metadata.internal.path != path);
            }
            ResourceKind::SoundPack => {
                // feature not implemented
            }
        }
    }

    pub fn unload_all(&self, kind: &ResourceKind) {
        match kind {
            ResourceKind::Theme => self
                .themes
                .retain_sync(|_, v| self.manual.contains_sync(&v.metadata.internal.path)),
            ResourceKind::Plugin => self
                .plugins
                .retain_sync(|_, v| self.manual.contains_sync(&v.metadata.internal.path)),
            ResourceKind::Widget => self
                .widgets
                .retain_sync(|_, v| self.manual.contains_sync(&v.metadata.internal.path)),
            ResourceKind::IconPack => self
                .icon_packs
                .retain_sync(|_, v| self.manual.contains_sync(&v.metadata.internal.path)),
            ResourceKind::Wallpaper => self
                .wallpapers
                .retain_sync(|_, v| self.manual.contains_sync(&v.metadata.internal.path)),
            ResourceKind::SoundPack => {
                // feature not implemented
            }
        }
    }

    /// returns a flat list of paths to be loaded for this kind
    async fn get_entries_for_type(kind: &ResourceKind) -> Result<Vec<PathBuf>> {
        let dirs: Vec<PathBuf> = match kind {
            ResourceKind::Theme => vec![
                SEELEN_COMMON.bundled_themes_path().to_path_buf(),
                SEELEN_COMMON.user_themes_path().to_path_buf(),
            ],
            ResourceKind::Widget => vec![
                SEELEN_COMMON.bundled_widgets_path().to_path_buf(),
                SEELEN_COMMON.user_widgets_path().to_path_buf(),
            ],
            ResourceKind::Plugin => vec![
                SEELEN_COMMON.bundled_plugins_path().to_path_buf(),
                SEELEN_COMMON.user_plugins_path().to_path_buf(),
            ],
            ResourceKind::Wallpaper => vec![SEELEN_COMMON.user_wallpapers_path().to_path_buf()],
            ResourceKind::IconPack => vec![
                SEELEN_COMMON.bundled_icons_path().to_path_buf(),
                SEELEN_COMMON.user_icons_path().to_path_buf(),
            ],
            ResourceKind::SoundPack => vec![SEELEN_COMMON.user_sounds_path().to_path_buf()],
        };

        async fn read_dir_entries(dir: PathBuf) -> Result<Vec<PathBuf>> {
            let mut rd = tokio::fs::read_dir(dir).await?;
            let mut entries = Vec::new();
            while let Some(entry) = rd.next_entry().await? {
                entries.push(entry.path());
            }
            entries.sort();
            Ok(entries)
        }

        let mut paths: Vec<PathBuf> = futures::future::try_join_all(dirs.into_iter().map(read_dir_entries))
            .await?
            .into_iter()
            .flatten()
            .collect();

        // Layer active split-package static overrides AFTER bundled entries and
        // BEFORE user resources so updated widgets/plugins/themes override
        // bundled definitions while user customizations still win.
        let pkg_entries = match kind {
            ResourceKind::Theme => crate::modules::packages::resolve_static_override_dirs("themes"),
            ResourceKind::Widget => crate::modules::packages::resolve_static_override_dirs("widgets"),
            ResourceKind::Plugin => crate::modules::packages::resolve_static_override_dirs("plugins"),
            ResourceKind::IconPack => crate::modules::packages::resolve_static_override_dirs("iconpacks"),
            _ => Vec::new(),
        };
        if !pkg_entries.is_empty() {
            let bundled_end = match kind {
                ResourceKind::Theme => paths
                    .iter()
                    .position(|p| p.starts_with(SEELEN_COMMON.user_themes_path()))
                    .unwrap_or(paths.len()),
                ResourceKind::Widget => paths
                    .iter()
                    .position(|p| p.starts_with(SEELEN_COMMON.user_widgets_path()))
                    .unwrap_or(paths.len()),
                ResourceKind::Plugin => paths
                    .iter()
                    .position(|p| p.starts_with(SEELEN_COMMON.user_plugins_path()))
                    .unwrap_or(paths.len()),
                ResourceKind::IconPack => paths
                    .iter()
                    .position(|p| p.starts_with(SEELEN_COMMON.user_icons_path()))
                    .unwrap_or(paths.len()),
                _ => paths.len(),
            };
            paths.splice(bundled_end..bundled_end, pkg_entries);
        }

        Ok(paths)
    }

    /// `on_mount` should be true only when called during app startup. It only affects
    /// `ResourceKind::IconPack`: when true, bundled default icons overwrite existing files
    /// on disk (so an updated app version replaces stale cached icons); otherwise they're
    /// only written if missing, avoiding redundant writes on the frequent icon-pack-changed
    /// reload.
    pub async fn load_all_of_type(&self, kind: ResourceKind, on_mount: bool) -> Result<()> {
        log::trace!("Loading {kind:?}s");

        let paths = Self::get_entries_for_type(&kind).await?;
        self.unload_all(&kind);

        if kind == ResourceKind::IconPack {
            // Parse concurrently, commit in source order: bundled < disk-pkg < naip-mem < user <
            // manually loaded. Completion timing must not decide which Candy
            // manifest owns an ID after a resource refresh.
            let mut manual = Vec::new();
            self.icon_packs.iter_sync(|id, pack| {
                manual.push((id.clone(), pack.clone()));
                true
            });
            let user_icons_root = SEELEN_COMMON.user_icons_path();
            let parsed = futures::future::join_all(paths.into_iter().map(|path| async move {
                let result = IconPack::load(&path).await;
                (path, result)
            }))
            .await;
            let mut deferred_user = Vec::new();
            for (path, result) in parsed {
                if path.starts_with(user_icons_root) {
                    deferred_user.push((path, result));
                    continue;
                }
                match result {
                    Ok(mut pack) => {
                        pack.metadata.internal.bundled =
                            path.starts_with(SEELEN_COMMON.bundled_icons_path())
                                || crate::modules::packages::is_package_override_path(&path);
                        self.icon_packs
                            .upsert_async(pack.id.clone(), Arc::new(pack))
                            .await;
                    }
                    Err(error) => log::error!("Failed to load icon pack {path:?}: {error}"),
                }
            }
            self.load_in_memory_overrides(&kind).await;
            for (path, result) in deferred_user {
                match result {
                    Ok(mut pack) => {
                        pack.metadata.internal.bundled =
                            path.starts_with(SEELEN_COMMON.bundled_icons_path())
                                || crate::modules::packages::is_package_override_path(&path);
                        self.icon_packs
                            .upsert_async(pack.id.clone(), Arc::new(pack))
                            .await;
                    }
                    Err(error) => log::error!("Failed to load icon pack {path:?}: {error}"),
                }
            }
            for (id, pack) in manual {
                self.icon_packs.upsert_async(id, pack).await;
            }
        } else {
            let user_root = match kind {
                ResourceKind::Theme => Some(SEELEN_COMMON.user_themes_path()),
                ResourceKind::Widget => Some(SEELEN_COMMON.user_widgets_path()),
                ResourceKind::Plugin => Some(SEELEN_COMMON.user_plugins_path()),
                ResourceKind::Wallpaper => Some(SEELEN_COMMON.user_wallpapers_path()),
                ResourceKind::SoundPack => Some(SEELEN_COMMON.user_sounds_path()),
                ResourceKind::IconPack => None,
            };
            let (user_paths, base_paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
                .into_iter()
                .partition(|p| user_root.is_some_and(|root| p.starts_with(root)));

            let base_handles = base_paths.into_iter().map(|path| {
                tokio::spawn(async move {
                    if let Err(e) = RESOURCES.load(&kind, &path).await {
                        log::error!("Failed to load {kind:?}, error: {e}");
                    }
                })
            });
            futures::future::join_all(base_handles).await;

            self.load_in_memory_overrides(&kind).await;

            let user_handles = user_paths.into_iter().map(|path| {
                tokio::spawn(async move {
                    if let Err(e) = RESOURCES.load(&kind, &path).await {
                        log::error!("Failed to load {kind:?}, error: {e}");
                    }
                })
            });
            futures::future::join_all(user_handles).await;
        }

        if kind == ResourceKind::Plugin {
            // Preserve widget-owned plugins (defined inside static/widgets/*/metadata.yml
            // and toolbar-plugin.yml, e.g. @seelen/tb-system-tray, @seelen/tb-network-popup)
            // whenever plugins are reloaded independently of widgets.
            let mut widget_plugins = Vec::new();
            self.widgets.iter_sync(|_, widget| {
                for mut plugin in widget.plugins.clone() {
                    plugin.metadata.internal = widget.metadata.internal.clone();
                    plugin.metadata.premium |= widget.metadata.premium;
                    widget_plugins.push(plugin);
                }
                true
            });
            for plugin in widget_plugins {
                self.plugins
                    .upsert_async(plugin.id.clone(), Arc::new(plugin))
                    .await;
            }
        }

        if kind == ResourceKind::IconPack {
            // try load system icon pack
            let _ = self
                .load(&kind, SEELEN_COMMON.system_icon_pack_path())
                .await;
            // creates the system icon pack if not loaded
            std::thread::spawn(move || RESOURCES.ensure_system_icon_pack(on_mount).log_error());
        }
        Ok(())
    }

    async fn load_in_memory_overrides(&self, kind: &ResourceKind) {
        let kind_dir = match kind {
            ResourceKind::Theme => "themes",
            ResourceKind::Widget => "widgets",
            ResourceKind::Plugin => "plugins",
            ResourceKind::IconPack => "iconpacks",
            _ => return,
        };
        let snap = crate::modules::packages::current_snapshot();
        let Some(entries) = snap.in_memory_static_entries.get(kind_dir) else {
            return;
        };
        for folder_key in entries {
            match kind {
                ResourceKind::Theme => {
                    match Theme::load_from_memory_folder(folder_key, &snap.in_memory_static_files) {
                        Ok(theme) => {
                            if !theme.id.starts_with("@deprecated") {
                                self.themes
                                    .upsert_async(theme.id.clone(), Arc::new(theme))
                                    .await;
                            }
                        }
                        Err(e) => log::error!("Failed to load in-memory theme {folder_key}: {e}"),
                    }
                }
                ResourceKind::Widget => {
                    match Widget::load_from_memory_folder(folder_key, &snap.in_memory_static_files)
                    {
                        Ok(mut widget) => {
                            let vpath = widget.metadata.internal.path.clone();
                            widget
                                .plugins
                                .retain(|p| !p.metadata.internal.path.starts_with(&vpath));
                            for mut plugin in widget.plugins.clone() {
                                plugin.metadata.internal = widget.metadata.internal.clone();
                                plugin.metadata.premium |= widget.metadata.premium;
                                self.plugins
                                    .upsert_async(plugin.id.clone(), Arc::new(plugin))
                                    .await;
                            }
                            self.widgets
                                .upsert_async(widget.id.clone(), Arc::new(widget))
                                .await;
                        }
                        Err(e) => log::error!("Failed to load in-memory widget {folder_key}: {e}"),
                    }
                }
                ResourceKind::Plugin => {
                    match Plugin::load_from_memory_folder(folder_key, &snap.in_memory_static_files)
                    {
                        Ok(plugin) => {
                            self.plugins
                                .upsert_async(plugin.id.clone(), Arc::new(plugin))
                                .await;
                        }
                        Err(e) => log::error!("Failed to load in-memory plugin {folder_key}: {e}"),
                    }
                }
                ResourceKind::IconPack => {
                    match IconPack::load_from_memory_folder(
                        folder_key,
                        &snap.in_memory_static_files,
                    ) {
                        Ok(pack) => {
                            self.icon_packs
                                .upsert_async(pack.id.clone(), Arc::new(pack))
                                .await;
                        }
                        Err(e) => {
                            log::error!("Failed to load in-memory icon pack {folder_key}: {e}")
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Activates a loaded resource the same way the "Enable" button does after installing
    /// a resource from the marketplace (via a `nai-os:` deep link or a dropped
    /// `.slu` file).
    pub fn enable_resource(&self, kind: ResourceKind, id: ResourceId) {
        let plugin_events: Vec<PluginId> = match &kind {
            ResourceKind::Plugin => vec![PluginId::from(id.clone())],
            ResourceKind::Widget => {
                let widget_id = WidgetId::from(id.clone());
                self.widgets
                    .read_sync(&widget_id, |_, w| {
                        w.plugins.iter().map(|p| p.id.clone()).collect()
                    })
                    .unwrap_or_default()
            }
            _ => vec![],
        };

        std::thread::spawn(move || {
            FULL_STATE.rcu(move |state| {
                let mut state = state.cloned();
                match kind {
                    ResourceKind::Theme => {
                        let theme_id = ThemeId::from(id.clone());
                        let has_shared_styles = RESOURCES
                            .themes
                            .read_sync(&theme_id, |_, t| {
                                t.shared_styles.as_ref().is_some_and(|s| !s.is_empty())
                            })
                            .unwrap_or(false);
                        if has_shared_styles {
                            state.settings.active_themes.clear();
                            state.settings.active_themes.push("@default/theme".into());
                        }
                        state.settings.active_themes.push(theme_id);
                    }
                    ResourceKind::IconPack => {
                        state
                            .settings
                            .active_icon_packs
                            .push(IconPackId::from(id.clone()));
                    }
                    ResourceKind::Widget => {
                        state
                            .settings
                            .set_widget_enabled(&WidgetId::from(id.clone()), true);
                    }
                    ResourceKind::Wallpaper => {
                        let collection = WallpaperCollection {
                            id: Uuid::new_v4(),
                            name: "-".to_owned(),
                            wallpapers: vec![WallpaperId::from(id.clone())],
                            hidden: true,
                        };
                        state.settings.by_widget.wall.default_collection = Some(collection.id);
                        state.settings.wallpaper_collections.push(collection);
                    }
                    _ => {}
                }
                state
            });

            for plugin_id in plugin_events {
                emit_to_webviews(SeelenEvent::PluginEnabled, plugin_id);
            }

            FULL_STATE.load().write_settings().log_error();
        });
    }
}

unsafe impl Send for ResourceManager {}
unsafe impl Sync for ResourceManager {}
