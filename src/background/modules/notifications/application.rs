use parking_lot::Mutex as ParkingLotMutex;
use seelen_core::system_state::{
    AppNotification, NotificationsMode, Toast, ToastBindingChild, ToastText,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::Manager;
use windows::{
    ApplicationModel::AppInfo,
    Foundation::{TypedEventHandler, Uri},
    UI::Notifications::{
        KnownNotificationBindings,
        Management::{UserNotificationListener, UserNotificationListenerAccessStatus},
        Notification, NotificationKinds, ToastNotification, ToastNotificationManager,
        ToastNotificationManagerForUser, ToastNotificationMode, UserNotification,
        UserNotificationChangedEventArgs, UserNotificationChangedKind,
    },
};
use windows_collections::IVectorView;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
};

use crate::{
    app::get_app_handle,
    error::{Result, ResultLogExt},
    event_manager,
    modules::{
        apps::application::msix::get_hightest_quality_posible_for_uwp_image,
        start::application::StartMenuManager,
    },
    utils::{
        convert_file_to_src, icon_extractor::request_icon_extraction_from_umid,
        lock_free::SyncHashMap, spawn_named_thread,
    },
    windows_api::{
        WindowsApi,
        event_window::IS_INTERACTIVE_SESSION,
        types::{AppUserModelId, DateTimeExt},
        undocumented::{
            QUIET_HOURS_PROFILE_ALARMS_ONLY, QUIET_HOURS_PROFILE_PRIORITY_ONLY,
            QUIET_HOURS_PROFILE_UNRESTRICTED,
        },
    },
};

static LOADED_NOTIFICATIONS: LazyLock<ParkingLotMutex<HashSet<u32>>> =
    LazyLock::new(|| ParkingLotMutex::new(HashSet::new()));
static RELEASED: AtomicBool = AtomicBool::new(true);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEvent {
    Added(u32),
    Removed(u32),
    Cleared,
    ModeChanged(NotificationsMode),
}

pub struct NotificationManager {
    notifications: SyncHashMap<u32, AppNotification>,
    manager: ToastNotificationManagerForUser,
    listener: UserNotificationListener,
    event_token: Option<i64>,
    mode_changed_token: Option<i64>,
}

unsafe impl Send for NotificationManager {}
unsafe impl Sync for NotificationManager {}

event_manager!(NotificationManager, NotificationEvent);

impl NotificationManager {
    fn new() -> Result<Self> {
        Ok(Self {
            notifications: SyncHashMap::new(),
            manager: ToastNotificationManager::GetDefault()?,
            listener: UserNotificationListener::Current()?,
            event_token: None,
            mode_changed_token: None,
        })
    }

    pub fn instance() -> &'static Self {
        static MANAGER: LazyLock<NotificationManager> = LazyLock::new(|| {
            let mut manager =
                NotificationManager::new().expect("Failed to create notification manager");
            manager.init().log_error();
            manager
        });
        &MANAGER
    }

    pub fn notifications(&self) -> Vec<AppNotification> {
        let mut notifications = self.notifications.values();
        notifications.sort_by_key(|b| std::cmp::Reverse(b.date));
        notifications
    }

    pub fn remove_notification(&self, id: u32) -> Result<()> {
        self.listener.RemoveNotification(id)?;
        Self::send(NotificationEvent::Removed(id));
        Ok(())
    }

    pub fn clear_notifications(&self) -> Result<()> {
        let ids: Vec<u32> = self.notifications.keys();
        for id in ids {
            self.listener.RemoveNotification(id).log_error();
        }
        Self::send(NotificationEvent::Cleared);
        Ok(())
    }

    fn init(&mut self) -> Result<()> {
        let access = self.listener.RequestAccessAsync()?.join()?;
        if access != UserNotificationListenerAccessStatus::Allowed {
            return Err("Failed to get notification access".into());
        }

        let u_notifications = self
            .listener
            .GetNotificationsAsync(NotificationKinds::Toast)?
            .join()?;
        for u_notification in u_notifications {
            self.load_notification(u_notification).log_error();
        }

        // TODO: this only works on MSIX/APPX/UWP builds so idk how to make it work on win32 apps
        match self
            .listener
            .NotificationChanged(&TypedEventHandler::new(Self::on_notifications_change))
        {
            Ok(token) => self.event_token = Some(token),
            Err(error) => {
                log::warn!("Failed to register winrt notification change handler: {error}");
                // intead we use a thread
                spawn_named_thread("Notification Manager", || -> Result<()> {
                    RELEASED.store(false, Ordering::SeqCst);
                    while !RELEASED.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        // Pause when session is not interactive to reduce CPU usage
                        if !IS_INTERACTIVE_SESSION.load(Ordering::Acquire) {
                            continue;
                        }
                        Self::manual_notifications_loop().log_error();
                    }
                    Ok(())
                });
            }
        }

        // `NotificationModeChanged` is only implemented on Windows 11. On Windows 10 the
        // call fails with E_NOINTERFACE, and propagating that error here would skip the
        // `subscribe` below. Without it every Added/Removed event goes unhandled and the
        // notification list silently freezes, so treat the mode API as optional.
        match self
            .manager
            .NotificationModeChanged(&TypedEventHandler::new(Self::on_mode_change))
        {
            Ok(token) => self.mode_changed_token = Some(token),
            Err(error) => {
                log::warn!(
                    "Notification mode is not supported on this OS, the do not disturb \
                     state will not be tracked in real time: {error}"
                );
            }
        }

        let eid = Self::subscribe(|e| Self::process_event(e).log_error());
        Self::set_event_handler_priority(&eid, 1);
        Ok(())
    }

    fn on_mode_change(
        sender: windows_core::Ref<ToastNotificationManagerForUser>,
        _args: windows_core::Ref<windows_core::IInspectable>,
    ) -> windows_core::Result<()> {
        let Some(sender) = sender.as_ref() else {
            return Ok(());
        };

        let mode = toast_mode_to_notifications_mode(sender.NotificationMode()?);
        Self::send(NotificationEvent::ModeChanged(mode));
        Ok(())
    }

    fn on_notifications_change(
        listener: windows_core::Ref<UserNotificationListener>,
        args: windows_core::Ref<UserNotificationChangedEventArgs>,
    ) -> windows_core::Result<()> {
        let (Some(_listener), Some(args)) = (listener.as_ref(), args.as_ref()) else {
            return Ok(());
        };

        let change_kind = args.ChangeKind()?;
        let changed_id = args.UserNotificationId()?;

        match change_kind {
            UserNotificationChangedKind::Added => {
                Self::send(NotificationEvent::Added(changed_id));
            }
            UserNotificationChangedKind::Removed => {
                Self::send(NotificationEvent::Removed(changed_id));
            }
            _ => {}
        }
        Ok(())
    }

    fn manual_notifications_loop() -> Result<()> {
        let listener = { UserNotificationListener::Current()? };
        let mut old_toasts = LOADED_NOTIFICATIONS.lock().clone();

        for u_notification in listener
            .GetNotificationsAsync(NotificationKinds::Toast)?
            .join()?
        {
            let id: u32 = u_notification.Id()?;
            if !old_toasts.contains(&id) {
                Self::send(NotificationEvent::Added(id))
            }
            old_toasts.remove(&id);
        }

        for id in old_toasts {
            Self::send(NotificationEvent::Removed(id))
        }
        Ok(())
    }

    fn process_event(event: NotificationEvent) -> Result<()> {
        let manager = NotificationManager::instance();
        match event {
            NotificationEvent::Added(id) => {
                let u_notification = UserNotificationListener::Current()?.GetNotification(id)?;
                manager.load_notification(u_notification)?;
            }
            NotificationEvent::Removed(id) => {
                manager.notifications.remove(&id);
                LOADED_NOTIFICATIONS.lock().remove(&id);
            }
            NotificationEvent::Cleared => {
                manager.notifications.clear();
                LOADED_NOTIFICATIONS.lock().clear();
            }
            NotificationEvent::ModeChanged(_) => {}
        }
        Ok(())
    }

    fn get_notification_content(
        notification: &Notification,
        toast_notifications: Option<IVectorView<ToastNotification>>,
        umid: &str,
    ) -> Result<Toast> {
        let visuals = notification.Visual()?;
        let binding = visuals.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
        let text_sequence = binding.GetTextElements()?;

        let mut plain_texts = Vec::new();
        for text in text_sequence {
            plain_texts.push(normalize_toast_text(&text.Text()?.to_string_lossy()));
        }
        let notification_text = plain_texts.concat();

        if let Some(toast_notifications) = toast_notifications {
            for toast_notification in toast_notifications {
                // this can be null when the notification count is bigger than the max allowed by default 20
                let Ok(content) = toast_notification.Content() else {
                    continue;
                };
                let Ok(toast_xml) = content.GetXml().map(|x| x.to_string()) else {
                    continue;
                };
                let Ok(mut toast) = quick_xml::de::from_str::<Toast>(&toast_xml) else {
                    continue;
                };
                if notification_text == get_text_from_toast_for_comparison(&toast) {
                    Self::clean_toast(&mut toast, umid);
                    return Ok(toast);
                }
            }
        }

        log::debug!("Toast content not found, generating one from plain text");
        let mut toast = fallback_toast_from_texts(plain_texts);
        Self::clean_toast(&mut toast, umid);
        Ok(toast)
    }

    /// Resolves the image sources of the toast into files the webviews can load without failing the toast.
    fn clean_toast(toast: &mut Toast, umid: &str) {
        let has_images = toast
            .visual
            .binding
            .children
            .iter()
            .any(|entry| matches!(entry, ToastBindingChild::Image(image) if !image.src.is_empty()));
        if !has_images {
            return;
        }

        let package_path = AppInfo::GetFromAppUserModelId(&umid.into())
            .and_then(|info| info.Package())
            .and_then(|package| package.InstalledPath())
            .map(|path| PathBuf::from(path.to_os_string()))
            .ok();

        for entry in &mut toast.visual.binding.children {
            let ToastBindingChild::Image(image) = entry else {
                continue;
            };

            if image.src.is_empty() {
                continue;
            }

            log::trace!("Resolving image src: \"{}\"", image.src);
            match resolve_image_src(&image.src, package_path.as_deref(), umid) {
                Ok(Some(resolved)) => image.src = resolved,
                Ok(None) => {}
                Err(err) => {
                    log::debug!("Failed to resolve toast image src \"{}\": {err}", image.src);
                    image.src.clear();
                }
            }
        }
    }

    // this function an in general all the notification system can still be improved on usability and performance
    fn load_notification(&self, u_notification: UserNotification) -> Result<()> {
        let notification_id = u_notification.Id()?;
        LOADED_NOTIFICATIONS.lock().insert(notification_id);
        let notification = u_notification.Notification()?;

        let app_info = match u_notification.AppInfo() {
            Ok(info) => info,
            Err(_) => {
                // will fail if the notification was added by an uninstalled app
                // log::error!("Unable to get app info: {}", error);
                return Ok(());
            }
        };

        let display_info = app_info.DisplayInfo()?;
        let app_umid = app_info.AppUserModelId()?;

        let toast_notifications = self
            .manager
            .History()
            .ok()
            .and_then(|history| history.GetHistoryWithId(&app_umid).ok());

        log::trace!(
            "Loading notification, ID: {}, AppID: {}",
            u_notification.Id()?,
            app_umid
        );

        let notification_content = Self::get_notification_content(
            &notification,
            toast_notifications,
            &app_umid.to_string(),
        )?;

        // pre-extraction to avoid flickering on the ui
        request_icon_extraction_from_umid(&app_umid.to_string().into());

        self.notifications.upsert(
            notification_id,
            AppNotification {
                id: notification_id,
                app_umid: app_umid.to_string(),
                app_name: display_info.DisplayName()?.to_string(),
                app_description: display_info.Description()?.to_string(),
                date: u_notification.CreationTime()?.to_unix_ms(),
                content: notification_content,
            },
        );
        Ok(())
    }

    pub fn get_notifications_mode(&self) -> Result<NotificationsMode> {
        // Only available on Windows 11. This backs the do not disturb toggle, so degrade to
        // `All` on systems without the API instead of failing the command: the frontend
        // awaits it at module top level, and a rejection there prevents the widget from
        // mounting, which surfaces to the user as "notifications never show up".
        if let Ok(mode) = self.manager.NotificationMode() {
            return Ok(toast_mode_to_notifications_mode(mode));
        }

        // Windows 10 fallback: read the focus assist profile directly
        match WindowsApi::get_quiet_hours_profile() {
            Ok(profile) => Ok(quiet_hours_profile_to_notifications_mode(&profile)),
            Err(error) => {
                log::debug!("Failed to read the quiet hours profile: {error}");
                Ok(NotificationsMode::All)
            }
        }
    }

    /// Changes the "Do not disturb" (Windows 11) / "Focus assist" (Windows 10) state.
    pub fn set_notifications_mode(&self, mode: NotificationsMode) -> Result<()> {
        let profile = notifications_mode_to_quiet_hours_profile(mode);
        log::debug!("Setting notifications mode to {mode:?} ({profile})");

        // there is no official api to do this, so if the undocumented one fails
        // we let the user change it by hand
        if let Err(error) = WindowsApi::set_quiet_hours_profile(profile) {
            log::warn!("Failed to set the quiet hours profile, opening system settings: {error}");
            std::process::Command::new("explorer.exe")
                .arg("ms-settings:notifications")
                .spawn()?;
            return Ok(());
        }

        // without `NotificationModeChanged` (Windows 10) the change would never be notified
        if self.mode_changed_token.is_none() {
            Self::send(NotificationEvent::ModeChanged(mode));
        }
        Ok(())
    }
}

impl Drop for NotificationManager {
    fn drop(&mut self) {
        if let Some(token) = self.event_token.take() {
            self.listener.RemoveNotificationChanged(token).log_error();
        }
        if let Some(token) = self.mode_changed_token.take() {
            self.manager
                .RemoveNotificationModeChanged(token)
                .log_error();
        }
        RELEASED.store(true, Ordering::Release);
    }
}

fn toast_mode_to_notifications_mode(mode: ToastNotificationMode) -> NotificationsMode {
    match mode {
        ToastNotificationMode::AlarmsOnly => NotificationsMode::AlarmsOnly,
        ToastNotificationMode::PriorityOnly => NotificationsMode::PriorityOnly,
        _ => NotificationsMode::All,
    }
}

fn quiet_hours_profile_to_notifications_mode(profile: &str) -> NotificationsMode {
    match profile {
        QUIET_HOURS_PROFILE_ALARMS_ONLY => NotificationsMode::AlarmsOnly,
        QUIET_HOURS_PROFILE_PRIORITY_ONLY => NotificationsMode::PriorityOnly,
        _ => NotificationsMode::All,
    }
}

fn notifications_mode_to_quiet_hours_profile(mode: NotificationsMode) -> &'static str {
    match mode {
        NotificationsMode::All => QUIET_HOURS_PROFILE_UNRESTRICTED,
        NotificationsMode::PriorityOnly => QUIET_HOURS_PROFILE_PRIORITY_ONLY,
        NotificationsMode::AlarmsOnly => QUIET_HOURS_PROFILE_ALARMS_ONLY,
    }
}

fn resolve_image_src(src: &str, package_path: Option<&Path>, umid: &str) -> Result<Option<String>> {
    if is_raw_local_windows_path(src) {
        let path = Path::new(src);
        return Ok(Some(if path.exists() {
            convert_file_to_src(path)
        } else {
            String::new()
        }));
    }

    if is_unc_or_device_path(src) {
        log::debug!("Skipping UNC toast image src \"{src}\" to avoid blocking network lookup");
        return Ok(Some(String::new()));
    }

    let uri = Uri::CreateUri(&src.into())?;
    let scheme = uri.SchemeName()?.to_string_lossy();
    let uri_path_str = Uri::UnescapeComponent(&uri.Path()?)?
        .to_string_lossy()
        .trim_start_matches('/')
        .to_owned();
    let uri_path = PathBuf::from(&uri_path_str);

    // https://learn.microsoft.com/en-us/windows/uwp/app-resources/uri-schemes
    // https://learn.microsoft.com/en-us/windows/uwp/schemas/tiles/toastschema/element-image
    match scheme.as_str() {
        "http" | "https" => Ok(None),
        "ms-appx" | "ms-appx-web" => {
            let Some(package_path) = package_path else {
                return Ok(Some(String::new()));
            };
            let path = package_path.join(uri_path);
            if let Some((path, _)) = get_hightest_quality_posible_for_uwp_image(&path) {
                log::debug!("  Resolved path: {}", path.display());
                Ok(Some(convert_file_to_src(&path)))
            } else {
                log::warn!("  Unable to resolve path {}", path.display());
                Ok(Some(String::new()))
            }
        }
        "ms-appdata" => {
            let parent = if uri_path.starts_with("local") {
                "LocalState"
            } else if uri_path.starts_with("roaming") {
                "LocalCache"
            } else {
                return Ok(None);
            };

            let uri_path = PathBuf::from(
                Uri::UnescapeComponent(&uri.Path()?)?
                    .to_string_lossy()
                    .to_lowercase()
                    .trim_start_matches('/')
                    .trim_start_matches("local/")
                    .trim_start_matches("roaming/"),
            );

            let package_family_name = AppInfo::GetFromAppUserModelId(&umid.into())?
                .PackageFamilyName()?
                .to_string_lossy();

            let path = get_app_handle()
                .path()
                .local_data_dir()?
                .join("Packages")
                .join(package_family_name)
                .join(parent)
                .join(uri_path);

            log::debug!("  Resolved path: {}", path.display());
            Ok(Some(convert_file_to_src(&path)))
        }
        "file" => Ok(Some(
            if !is_unc_or_device_path(&uri_path_str) && uri_path.exists() {
                convert_file_to_src(&uri_path)
            } else {
                // telegram desktop from ms store uses file intead of ms-appdata
                // so this causes the image to be missing, windows doesn't show image as well
                // so we decide to follow same behavior.
                String::new()
            },
        )),
        _ => Ok(None),
    }
}

fn is_raw_local_windows_path(src: &str) -> bool {
    if let Some(rest) = src.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        return bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\';
    }
    let bytes = src.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_unc_or_device_path(src: &str) -> bool {
    !is_raw_local_windows_path(src) && (src.starts_with(r"\\") || src.starts_with("//"))
}

fn fallback_toast_from_texts(texts: impl IntoIterator<Item = String>) -> Toast {
    let mut toast = Toast::default();
    toast.visual.binding.children = texts
        .into_iter()
        .map(|content| ToastBindingChild::Text(ToastText { id: None, content }))
        .collect();
    toast
}

fn normalize_toast_text(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

fn get_text_from_toast_for_comparison(toast: &Toast) -> String {
    let mut text = String::new();
    // only the first two top-level text entries are exposed by UserNotification::Visual,
    // so only those are relevant for comparison
    for entry in toast
        .visual
        .binding
        .children
        .iter()
        .filter_map(|entry| match entry {
            ToastBindingChild::Text(entry) => Some(entry),
            _ => None,
        })
        .take(2)
    {
        text.push_str(&normalize_toast_text(&entry.content));
    }
    text
}

pub fn get_toast_activator_clsid(app_umid: &AppUserModelId) -> Result<String> {
    match app_umid {
        AppUserModelId::PropertyStore(umid) => {
            // Win32 apps using a dedicated toast AUMID (Firefox's `FirefoxToast-*`,
            // FanControl, DSX...) have no start menu shortcut carrying that AUMID, so
            // the shortcut lookup below can't find them. Their CLSID lives in the
            // registry instead.
            if let Some(clsid) = get_registered_custom_activator(umid) {
                return Ok(clsid);
            }

            let guard = StartMenuManager::instance();
            if let Some(item) = guard.get_by_file_umid(umid) {
                let clsid = WindowsApi::get_file_toast_activator(&item.path)?;
                return Ok(clsid);
            }
        }
        AppUserModelId::Appx(umid) => {
            return get_appx_toast_activator_clsid(umid);
        }
    };
    Err(format!("Unable to get toast activator clsid for: {app_umid:?}").into())
}

/// Reads `CustomActivator` from `SOFTWARE\Classes\AppUserModelId\<aumid>`, where
/// Win32 apps register the CLSID of their `INotificationActivationCallback` when they
/// use a dedicated toast AUMID. HKCU takes precedence over HKLM, matching how the
/// shell resolves `Classes`.
fn get_registered_custom_activator(umid: &str) -> Option<String> {
    let roots = [
        (HKEY_CURRENT_USER, r"SOFTWARE\Classes\AppUserModelId"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Classes\AppUserModelId"),
    ];

    for (root, subkey) in roots {
        let Ok(key) = RegKey::predef(root).open_subkey(subkey) else {
            continue;
        };
        let Ok(key) = key.open_subkey(umid) else {
            continue;
        };
        let Ok(clsid) = key.get_value::<String, _>("CustomActivator") else {
            continue;
        };
        let clsid = clsid.trim().trim_start_matches('{').trim_end_matches('}');
        if !clsid.is_empty() {
            return Some(clsid.to_owned());
        }
    }
    None
}

/// Reads the package's `AppxManifest.xml` (via the shared `PackageManifest`
/// deserializer) and returns the `ToastActivatorCLSID` declared by the
/// `windows.toastNotificationActivation` extension for the given AppId.
/// This is what enables MSIX/APPX apps (WhatsApp, Telegram, Teams, etc.)
/// to handle toast action activation.
fn get_appx_toast_activator_clsid(app_umid: &str) -> Result<String> {
    let (_family, app_id) = app_umid
        .split_once('!')
        .ok_or("Invalid Appx AUMID (missing '!')")?;

    let app_info = AppInfo::GetFromAppUserModelId(&app_umid.into())?;
    let package = app_info.Package()?;
    let manifest =
        crate::modules::apps::application::msix_manifest::PackageManifest::try_read_for(&package)?;

    let app = manifest
        .get_app(app_id)
        .ok_or_else(|| format!("AppId {app_id} not found in manifest"))?;

    let extensions = app
        .extensions
        .as_ref()
        .ok_or("Application has no <Extensions> block")?;

    for extension in &extensions.extension {
        if extension.category != "windows.toastNotificationActivation" {
            continue;
        }
        if let Some(activation) = &extension.toast_notification_activation {
            let clsid = activation
                .toast_activator_clsid
                .trim()
                .trim_start_matches('{')
                .trim_end_matches('}')
                .to_string();
            return Ok(clsid);
        }
    }

    Err(format!("ToastActivatorCLSID not found in manifest for {app_umid}").into())
}

#[cfg(test)]
mod tests {
    use seelen_core::system_state::{Toast, ToastBindingChild, ToastImage, ToastText};

    use super::{
        NotificationManager, fallback_toast_from_texts, get_text_from_toast_for_comparison,
        is_raw_local_windows_path, is_unc_or_device_path,
    };

    #[test]
    fn recognizes_raw_local_windows_paths_only() {
        assert!(is_raw_local_windows_path(r"C:\Users\test\icon.png"));
        assert!(is_raw_local_windows_path("C:/Users/test/icon.png"));
        assert!(is_raw_local_windows_path(r"\\?\C:\Users\test\icon.png"));
        assert!(!is_raw_local_windows_path(r"\\server\share\icon.png"));
        assert!(!is_raw_local_windows_path("//server/share/icon.png"));
        assert!(!is_raw_local_windows_path(r"\\?\UNC\server\share\icon.png"));
        assert!(!is_raw_local_windows_path("ms-appx:///Assets/icon.png"));
        assert!(!is_raw_local_windows_path("https://example.com/icon.png"));
    }

    #[test]
    fn recognizes_unc_or_device_paths() {
        assert!(is_unc_or_device_path(r"\\server\share\icon.png"));
        assert!(is_unc_or_device_path("//server/share/icon.png"));
        assert!(is_unc_or_device_path(r"\\?\UNC\server\share\icon.png"));
        assert!(!is_unc_or_device_path(r"C:\Users\test\icon.png"));
        assert!(!is_unc_or_device_path("https://example.com/icon.png"));
    }

    fn test_image(src: &str) -> ToastImage {
        ToastImage {
            id: None,
            src: src.to_owned(),
            alt: None,
            add_image_query: false,
            placement: None,
            hint_crop: None,
        }
    }

    #[test]
    fn clears_unc_image_sources_without_probing_network() {
        let mut toast = Toast::default();
        toast.visual.binding.children = vec![
            ToastBindingChild::Image(test_image(r"\\nonexistent-server\share\avatar.png")),
            ToastBindingChild::Image(test_image("file://server/share/avatar.png")),
        ];

        NotificationManager::clean_toast(&mut toast, "Contoso.Win32App");

        assert!(toast.visual.binding.children.iter().all(|child| matches!(
            child,
            ToastBindingChild::Image(image) if image.src.is_empty()
        )));
    }

    #[test]
    fn text_for_comparison_uses_first_two_normalized_top_level_texts() {
        let mut toast = Toast::default();
        toast.visual.binding.children = vec![
            ToastBindingChild::Text(ToastText {
                id: Some(1),
                content: "  Title\r\nLine  ".to_owned(),
            }),
            ToastBindingChild::Image(test_image("")),
            ToastBindingChild::Text(ToastText {
                id: Some(2),
                content: "\tBody\r\nText ".to_owned(),
            }),
            ToastBindingChild::Text(ToastText {
                id: Some(3),
                content: "Ignored".to_owned(),
            }),
        ];

        assert_eq!(
            get_text_from_toast_for_comparison(&toast),
            "Title\nLineBody\nText"
        );
    }

    #[test]
    fn fallback_toast_preserves_plain_text_entries() {
        let toast = fallback_toast_from_texts(["Title".to_owned(), "Message".to_owned()]);
        assert_eq!(toast.visual.binding.children.len(), 2);
        assert_eq!(get_text_from_toast_for_comparison(&toast), "TitleMessage");
    }

    #[test]
    fn parses_toast_xml_and_rejects_malformed_xml() {
        let valid_xml =
            r#"<toast><visual><binding template="ToastGeneric"><text>Hello</text></binding></visual></toast>"#;
        let toast: Toast = quick_xml::de::from_str(valid_xml).unwrap();
        assert_eq!(get_text_from_toast_for_comparison(&toast), "Hello");
        assert!(quick_xml::de::from_str::<Toast>("<toast><broken").is_err());
    }
}
