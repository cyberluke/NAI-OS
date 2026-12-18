use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};

use seelen_core::system_state::{
    SysTrayIcon, SysTrayIconId, SystrayIconAction, TrayLogicalIdentity,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE},
        Shell::{NIN_POPUPCLOSE, NIN_POPUPOPEN, NIN_SELECT},
        WindowsAndMessaging::{
            AllowSetForegroundWindow, GetWindowThreadProcessId, HICON, SendNotifyMessageW,
            WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
            WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
        },
    },
};

use crate::{
    error::ResultLogExt,
    modules::system_tray::{
        application::{SystemTrayEvent, SystemTrayManager, util::Util},
        domain as tray_domain,
    },
    utils::{constants::SEELEN_COMMON, icon_extractor::convert_hicon_to_rgba_image},
    windows_api::{WindowsApi, process::Process, window::Window},
};
use slu_ipc::messages::{IconEventData, Win32TrayEvent};

    /// Icon image written to disk by `save_icon_image`.
#[derive(Clone)]
pub(super) struct SavedIconImage {
    pub hash: String,
    pub path: PathBuf,
    pub is_glyph: bool,
}

/// Events that can be emitted by `Systray`.
#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(clippy::enum_variant_names)]
pub enum SystrayEvent {
    IconAdd(SysTrayIcon),
    IconUpdate(SysTrayIcon),
    IconRemove(SysTrayIconId),
}

impl SystemTrayManager {
    /// Returns all icons managed by the `Systray`.
    pub fn icons(&self) -> Vec<SysTrayIcon> {
        self.icons.values()
    }

    /// Removes icons whose owner window no longer exists.
    ///
    /// When a process dies without calling `NIM_DELETE` (crash, forced kill,
    /// in-place update), Explorer drops its icons internally, so the hook never
    /// sees an `IconRemove` for them and they would stay here forever.
    ///
    /// Returns `true` if any icon was removed.
    pub fn prune_dead_icons(&self) -> bool {
        let mut removed = Vec::new();
        self.icons.retain(|(id, icon)| {
            let alive = icon
                .window_handle
                .is_none_or(|handle| self.is_owner_alive(id, handle));
            if !alive {
                log::trace!("Tray icon removed, its window no longer exists: {}", id);
                removed.push(id.clone());
            }
            alive
        });
        for id in &removed {
            self.owners.remove(id);
        }
        if removed.is_empty() {
            return false;
        }
        self.release_unused_images();
        true
    }

    /// Image of the icon handle, converted and written to disk only the first time
    /// it is seen for the owner.
    fn icon_image(&self, owner_key: &str, icon_handle: isize) -> Option<SavedIconImage> {
        if let Some(image) = self
            .images
            .get(owner_key, |images| images.get(&icon_handle).cloned())
            .flatten()
        {
            return Some(image);
        }

        let image = save_icon_image(owner_key, icon_handle)?;
        self.images.with_lock(|images| {
            images
                .entry(owner_key.to_string())
                .or_default()
                .insert(icon_handle, image.clone());
        });
        Some(image)
    }

    /// Drops (and deletes from disk) cached images of owners that no longer have icons.
    fn release_unused_images(&self) {
        let active_owners: HashSet<String> = self
            .icons
            .values()
            .into_iter()
            .map(|icon| image_owner_key(icon.window_handle, &icon.stable_id))
            .collect();
        let mut released = Vec::new();
        self.images.retain(|(owner, images)| {
            let keep = active_owners.contains(owner);
            if !keep {
                released.extend(images.drain().map(|(_, image)| image.path));
            }
            keep
        });
        for path in released {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Remembers the protocol version (`NIM_SETVERSION`) negotiated by an icon,
    /// persisting it so restarts keep v3/v4 interaction semantics on `NIM_MODIFY`.
    fn remember_version(&self, logical_id: &str, version: u32) {
        if logical_id.is_empty() {
            return;
        }
        if self.known_versions.upsert(logical_id.to_string(), version) != Some(version)
            && self.persist_versions
        {
            let snapshot = self.known_versions.with_lock(|m| m.clone());
            tray_domain::save_known_versions(&snapshot).log_error();
        }
    }

    /// Whether the icon's window still exists and still belongs to the process
    /// that registered the icon (window handles can be recycled).
    fn is_owner_alive(&self, id: &SysTrayIconId, handle: isize) -> bool {
        if !WindowsApi::is_window(HWND(handle as _)) {
            return false;
        }
        match self.owners.get(id, |pid| *pid) {
            Some(pid) => window_pid(handle) == Some(pid),
            None => true,
        }
    }

    /// Remembers which process owns the icon's window.
    fn track_owner(&self, id: &SysTrayIconId, handle: isize) {
        match window_pid(handle) {
            Some(pid) => {
                self.owners.upsert(id.clone(), pid);
            }
            None => {
                self.owners.remove(id);
            }
        }
    }

    fn delay_blink_end(&self, id: &SysTrayIconId) {
        if let Some(blink_end) = self.blink_end.get() {
            blink_end.call(id.clone());
        }
    }

    /// Returns the icon with the given handle and uid.
    pub fn icon_by_handle(&self, handle: isize, uid: u32) -> Option<SysTrayIcon> {
        self.icons
            .get(&SysTrayIconId::HandleUid(handle, uid), |v| v.clone())
    }

    /// Returns the icon with the given guid.
    pub fn icon_by_guid(&self, guid: uuid::Uuid) -> Option<SysTrayIcon> {
        self.icons.get(&SysTrayIconId::Guid(guid), |v| v.clone())
    }

    fn find_icon(&self, icon_data: &IconEventData) -> Option<SysTrayIcon> {
        let by_guid = icon_data.guid.and_then(|guid| self.icon_by_guid(guid));
        if by_guid.is_some() {
            return by_guid;
        }
        match (icon_data.window_handle, icon_data.uid) {
            (Some(handle), Some(uid)) => {
                let direct = self.icon_by_handle(handle, uid);
                if direct.is_some() {
                    return direct;
                }
                // Cross-restart rebind: same exe path + same uid under a new HWND.
                // Never hijack a live icon owned by another running instance/HWND.
                self.icons.values().into_iter().find(|existing| {
                    existing.uid == Some(uid)
                        && same_exe(existing, icon_data)
                        && can_rebind_owner(existing, handle, |h| {
                            self.is_owner_alive(&existing.stable_id, h)
                        })
                })
            }
            _ => None,
        }
    }

    /// Handles an event from the `Systray`.
    ///
    /// Returns `None` if the event should be ignored (e.g. if an icon that
    /// doesn't exist was removed).
    pub(super) fn process_event(&self, mut event: Win32TrayEvent) -> Option<SystrayEvent> {
        // set application name if not tooltip is set
        match &mut event {
            Win32TrayEvent::IconAdd { data: icon_data }
            | Win32TrayEvent::IconUpdate { data: icon_data }
                if icon_data.tooltip.as_ref().is_none() =>
            {
                if let Some(window_handle) = icon_data.window_handle {
                    let window = Window::from(window_handle);
                    if let Ok(name) = window.app_display_name() {
                        icon_data.tooltip = Some(name);
                    }
                }
            }
            _ => {}
        }

        let is_update_event = matches!(&event, Win32TrayEvent::IconUpdate { .. });
        match &event {
            Win32TrayEvent::IconAdd { data: icon_data }
            | Win32TrayEvent::IconUpdate { data: icon_data } => {
                let found_icon_id = self.find_icon(icon_data).map(|icon| icon.stable_id.clone());

                let found_icon = match found_icon_id {
                    Some(id) => self.icons.get(&id, |v| v.clone()),
                    None => None,
                };

                // Update the icon in-place if found.
                if let Some(found_icon) = found_icon {
                    // Every real image received while blinking delays the end of the blink.
                    if found_icon.is_blinking
                        && icon_data.icon_handle.is_some_and(|handle| handle != 0)
                    {
                        self.delay_blink_end(&found_icon.stable_id);
                    }

                    // Avoid emitting update events for no-op changes.
                    if !has_change(&found_icon, icon_data) {
                        return None;
                    }

                    let mut to_update = found_icon.clone();

                    if let Some(uid) = icon_data.uid {
                        to_update.uid = Some(uid);
                    }

                    let mut owner_changed = false;
                    if let Some(window_handle) = icon_data.window_handle
                        && to_update.window_handle != Some(window_handle)
                    {
                        to_update.window_handle = Some(window_handle);
                        to_update.exe_path = window_exe_path(window_handle);
                        self.track_owner(&to_update.stable_id, window_handle);
                        owner_changed = true;
                    }

                    if let Some(guid) = icon_data.guid {
                        to_update.guid = Some(guid);
                    }

                    if let Some(tooltip) = &icon_data.tooltip {
                        to_update.tooltip = tooltip.clone();
                    }

                    // A null image clears the icon to blink it; keep the last image meanwhile.
                    if icon_data.icon_handle == Some(0) && !to_update.is_blinking {
                        log::trace!("Tray icon started blinking: {}", to_update.stable_id);
                        to_update.is_blinking = true;
                    }

                    if let Some(icon_handle) = icon_data.icon_handle
                        && icon_handle != 0
                        // Avoid re-reading the icon image if it's the same as the existing icon.
                        && (to_update.icon_handle != Some(icon_handle) || owner_changed)
                        && let Some(image) = self.icon_image(
                            &image_owner_key(to_update.window_handle, &to_update.stable_id),
                            icon_handle,
                        )
                    {
                        to_update.icon_handle = Some(icon_handle);
                        to_update.icon_image_hash = Some(image.hash);
                        to_update.icon_path = Some(image.path);
                        to_update.is_glyph = image.is_glyph;
                    }

                    if let Some(callback_message) = icon_data.callback_message {
                        to_update.callback_message = Some(callback_message);
                    }

                    if let Some(version) = icon_data.version {
                        to_update.version = Some(version);
                    }

                    if let Some(is_visible) = icon_data.is_visible {
                        to_update.is_visible = is_visible;
                    }

                    // Refresh cached logical identity + process metadata.
                    refresh_identity(&mut to_update);
                    if let Some(version) = icon_data.version {
                        self.remember_version(&to_update.logical_id, version);
                    }

                    self.icons
                        .upsert(to_update.stable_id.clone(), to_update.clone());
                    if owner_changed {
                        self.release_unused_images();
                    }
                    Some(SystrayEvent::IconUpdate(to_update.clone()))
                } else {
                    // Icon doesn't exist yet, so add new icon. Skip icons that
                    // cannot be identified.
                    let stable_id = icon_data.guid.map(SysTrayIconId::Guid).or({
                        match (icon_data.window_handle, icon_data.uid) {
                            (Some(handle), Some(uid)) => {
                                Some(SysTrayIconId::HandleUid(handle, uid))
                            }
                            _ => None,
                        }
                    })?;

                    log::trace!("Tray icon added: {}", stable_id);

                    let is_blinking = icon_data.icon_handle == Some(0);
                    let icon_handle = icon_data.icon_handle.filter(|handle| *handle != 0);
                    let image = icon_handle.and_then(|handle| {
                        self.icon_image(
                            &image_owner_key(icon_data.window_handle, &stable_id),
                            handle,
                        )
                    });

                    let mut icon = SysTrayIcon {
                        stable_id,
                        logical_id: String::new(),
                        uid: icon_data.uid,
                        window_handle: icon_data.window_handle,
                        exe_path: icon_data.window_handle.and_then(window_exe_path),
                        guid: icon_data.guid,
                        tooltip: icon_data.tooltip.clone().unwrap_or_default(),
                        icon_handle,
                        icon_path: image.as_ref().map(|img| img.path.clone()),
                        icon_image_hash: image.as_ref().map(|img| img.hash.clone()),
                        callback_message: icon_data.callback_message,
                        version: icon_data.version,
                        is_visible: icon_data.is_visible.unwrap_or(true),
                        is_glyph: image.as_ref().is_some_and(|img| img.is_glyph),
                        is_blinking,
                        process_id: None,
                        process_path: None,
                        process_name: None,
                        app_user_model_id: None,
                        application_display_name: None,
                    };

                    refresh_identity(&mut icon);
                    // Restore protocol version for icons discovered via NIM_MODIFY after a
                    // restart (apps that ignore TaskbarCreated don't re-send NIM_SETVERSION).
                    match icon.version {
                        Some(version) => self.remember_version(&icon.logical_id, version),
                        None if is_update_event => {
                            icon.version = self.known_versions.get(&icon.logical_id, |v| *v);
                        }
                        None => {}
                    }

                    if let Some(window_handle) = icon.window_handle {
                        self.track_owner(&icon.stable_id, window_handle);
                    }
                    self.icons.upsert(icon.stable_id.clone(), icon.clone());
                    Some(SystrayEvent::IconAdd(icon))
                }
            }
            Win32TrayEvent::IconRemove { data: icon_data } => {
                let icon_id = self.find_icon(icon_data).map(|icon| icon.stable_id.clone());
                if let Some(icon_id) = icon_id {
                    log::trace!("Tray icon removed: {}", icon_id);
                    self.icons.remove(&icon_id);
                    self.owners.remove(&icon_id);
                    self.release_unused_images();
                    Some(SystrayEvent::IconRemove(icon_id))
                } else {
                    None
                }
            }
        }
    }

    /// Sends an action to the systray icon.
    pub fn send_action(
        &self,
        icon_id: &SysTrayIconId,
        action: &SystrayIconAction,
    ) -> crate::Result<()> {
        log::trace!("Sending icon action: {:?} to: {:?}", action, icon_id);
        let icon = self
            .icons
            .get(icon_id, |v| v.clone())
            .ok_or("Icon not found")?;

        // Early return if we don't have the required fields.
        let window_handle = icon
            .window_handle
            .ok_or("Inoperable icon, missing window handle")?;
        let uid = icon.uid.ok_or("Inoperable icon, missing uid")?;
        let callback = icon
            .callback_message
            .ok_or("Inoperable icon, missing callback")?;

        if !self.is_owner_alive(&icon.stable_id, window_handle) {
            // The owner died without removing its icon, drop it (Explorer does
            // the same when the mouse passes over a dead icon).
            if self.prune_dead_icons() {
                SystemTrayManager::send(SystemTrayEvent::Changed);
            }
            return Ok(());
        }

        let is_mouse_click = matches!(
            action,
            SystrayIconAction::LeftClick
                | SystrayIconAction::RightClick
                | SystrayIconAction::MiddleClick
        );

        // For mouse clicks, there is often a menu that appears after the
        // click. Allow the notify icon to gain focus so that the menu can be
        // dismissed after clicking outside.
        if is_mouse_click {
            let mut proc_id = u32::default();
            unsafe { GetWindowThreadProcessId(HWND(window_handle as _), Some(&mut proc_id)) };
            let _ = unsafe { AllowSetForegroundWindow(proc_id) };
        }

        match action {
            SystrayIconAction::LeftClick => {
                vec![WM_LBUTTONDOWN, WM_LBUTTONUP]
            }
            SystrayIconAction::LeftDoubleClick => {
                vec![WM_LBUTTONDBLCLK, WM_LBUTTONUP]
            }
            SystrayIconAction::RightClick => {
                vec![WM_RBUTTONDOWN, WM_RBUTTONUP]
            }
            SystrayIconAction::MiddleClick => {
                vec![WM_MBUTTONDOWN, WM_MBUTTONUP]
            }
            SystrayIconAction::HoverEnter => vec![WM_MOUSEHOVER],
            SystrayIconAction::HoverLeave => vec![WM_MOUSELEAVE],
            SystrayIconAction::HoverMove => vec![WM_MOUSEMOVE],
        }
        .iter()
        .for_each(|m| {
            let _ = Self::notify_icon(window_handle, callback, uid, icon.version, *m);
        });

        // Additional messages are sent for version 4 and above. Explorer sends
        // these for version 3 as well though, so we do the same.
        // Ref: https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shell_notifyicona#remarks
        if icon.version.is_some_and(|version| version >= 3) {
            let v3_message = match action {
                SystrayIconAction::HoverEnter => NIN_POPUPOPEN,
                SystrayIconAction::HoverLeave => NIN_POPUPCLOSE,
                SystrayIconAction::LeftClick => NIN_SELECT,
                SystrayIconAction::RightClick => WM_CONTEXTMENU,
                _ => return Ok(()),
            };

            Self::notify_icon(window_handle, callback, uid, icon.version, v3_message)?;
        }

        Ok(())
    }

    /// Sends a message to the systray icon window.
    fn notify_icon(
        window_handle: isize,
        callback: u32,
        uid: u32,
        version: Option<u32>,
        message: u32,
    ) -> crate::Result<()> {
        // The wparam is the mouse position for version > 3 (with the low and
        // high word being the x and y-coordinates respectively), and the UID
        // for version <= 3.
        let wparam = if version.is_some_and(|version| version > 3) {
            let cursor_pos = Util::cursor_position()?;
            Util::pack_u32(cursor_pos.0 as u16, cursor_pos.1 as u16)
        } else {
            uid
        };

        // The high word for the lparam is the UID for version > 3, and 0 for
        // version <= 3. The low word is always the message.
        let lparam = if version.is_some_and(|version| version > 3) {
            Util::pack_u32(message as u16, uid as u16)
        } else {
            Util::pack_u32(message as u16, 0)
        };

        unsafe {
            SendNotifyMessageW(
                HWND(window_handle as _),
                callback,
                WPARAM(wparam as _),
                LPARAM(lparam as _),
            )
        }?;

        Ok(())
    }
}

fn can_rebind_owner(
    existing: &SysTrayIcon,
    incoming_handle: isize,
    is_alive: impl FnOnce(isize) -> bool,
) -> bool {
    existing.window_handle == Some(incoming_handle)
        || !existing.window_handle.is_some_and(is_alive)
}

fn same_exe(icon: &SysTrayIcon, data: &IconEventData) -> bool {
    let Some(handle) = data.window_handle else {
        return false;
    };
    let incoming = Process::from_window(&Window::from(handle));
    let Ok(incoming_path) = incoming.program_path() else {
        return false;
    };
    icon.process_path.as_deref() == Some(incoming_path.to_string_lossy().as_ref())
}

/// Populates the identity fields of `icon` from its owner process.
fn refresh_identity(icon: &mut SysTrayIcon) {
    if let Some(handle) = icon.window_handle {
        let window = Window::from(handle);
        let process = Process::from_window(&window);
        icon.process_id = Some(process.id());
        icon.process_path = process
            .program_path()
            .ok()
            .map(|p| p.to_string_lossy().to_string());
        icon.process_name = process.program_exe_name().ok();
        icon.application_display_name = window
            .app_display_name()
            .ok()
            .or_else(|| process.program_display_name().ok());
        // Win32 apps often do not populate `packageAppUserModelId`. Fall back
        // to the window's (best effort) name.
        icon.app_user_model_id = process
            .package_app_user_model_id()
            .ok()
            .map(|v| v.to_string());
    }
    icon.logical_id = TrayLogicalIdentity::resolve(icon).key;
}

/// Returns the id of the process that owns the window, if it exists.
fn window_pid(handle: isize) -> Option<u32> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(handle as _), Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Path of the executable of the process that owns the window.
fn window_exe_path(handle: isize) -> Option<PathBuf> {
    let pid = window_pid(handle)?;
    WindowsApi::exe_path_by_process(pid).ok().map(PathBuf::from)
}

/// Key the icon images are cached and named by: the owner window handle (as `HICON` handles
/// are only unique per process lifetime) or the stable id for windowless GUID icons.
fn image_owner_key(window_handle: Option<isize>, stable_id: &SysTrayIconId) -> String {
    match window_handle {
        Some(handle) => format!("hwnd_{:x}", handle as usize),
        None => format!("id_{stable_id}"),
    }
}

/// Saves the icon image as png in the temp dir, unless it is already cached on disk.
fn save_icon_image(owner_key: &str, icon_handle: isize) -> Option<SavedIconImage> {
    let img = convert_hicon_to_rgba_image(&HICON(icon_handle as _)).ok()?;
    let temp_dir = SEELEN_COMMON.app_temp_dir();
    let _ = std::fs::create_dir_all(temp_dir);
    let path = temp_dir.join(format!("{owner_key}__{:x}.png", icon_handle as usize));
    if !path.exists() {
        img.save(&path).ok()?;
    }
    Some(SavedIconImage {
        hash: image_to_hash(&img),
        path,
        is_glyph: is_glyph_image(&img),
    })
}

/// Checks if every visible pixel shares the same color, so the shape only lives in the
/// alpha channel (theme-dependent glyphs drawn for the taskbar) and can be used as mask.
fn is_glyph_image(icon_image: &image::RgbaImage) -> bool {
    let mut visible = icon_image
        .pixels()
        .filter(|p| p[3] > 0)
        .map(|p| [p[0], p[1], p[2]]);
    let Some(base) = visible.next() else {
        return false;
    };
    visible.all(|rgb| rgb == base)
}

/// Computes a hash of the icon image.
fn image_to_hash(icon_image: &image::RgbaImage) -> String {
    let mut hasher = DefaultHasher::new();
    icon_image.as_raw().hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// Checks if the icon would change from the given icon data.
fn has_change(icon: &SysTrayIcon, data: &IconEventData) -> bool {
    data.uid.is_some_and(|uid| icon.uid != Some(uid))
        || data
            .window_handle
            .is_some_and(|handle| icon.window_handle != Some(handle))
        || data.guid.is_some_and(|guid| icon.guid != Some(guid))
        || data.tooltip.as_ref().is_some_and(|t| &icon.tooltip != t)
        || data.icon_handle.is_some_and(|handle| match handle {
            0 => !icon.is_blinking,
            handle => icon.icon_handle != Some(handle),
        })
        || data
            .callback_message
            .is_some_and(|msg| icon.callback_message != Some(msg))
        || data.version.is_some_and(|ver| icon.version != Some(ver))
        || data
            .is_visible
            .is_some_and(|visible| icon.is_visible != visible)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn add_guid(guid: uuid::Uuid) -> Win32TrayEvent {
        Win32TrayEvent::IconAdd {
            data: IconEventData {
                uid: Some(0),
                window_handle: None,
                guid: Some(guid),
                tooltip: Some("App".to_string()),
                icon_handle: None,
                callback_message: Some(0x8000),
                version: None,
                is_visible: Some(true),
            },
        }
    }

    fn update_guid(guid: uuid::Uuid, version: Option<u32>, tooltip: Option<&str>) -> Win32TrayEvent {
        Win32TrayEvent::IconUpdate {
            data: IconEventData {
                uid: Some(0),
                window_handle: None,
                guid: Some(guid),
                tooltip: tooltip.map(str::to_string),
                icon_handle: None,
                callback_message: None,
                version,
                is_visible: None,
            },
        }
    }

    fn version_of(event: Option<SystrayEvent>) -> Option<u32> {
        match event {
            Some(SystrayEvent::IconAdd(icon) | SystrayEvent::IconUpdate(icon)) => icon.version,
            _ => None,
        }
    }

    #[test]
    fn restores_known_version_only_on_icons_found_again_via_update() {
        let found_again = uuid::Uuid::from_u128(1);
        let re_added = uuid::Uuid::from_u128(2);
        let mut versions = HashMap::new();
        versions.insert(format!("guid:{found_again}"), 4);
        versions.insert(format!("guid:{re_added}"), 3);

        let manager = SystemTrayManager::new_for_test(versions);

        // Added before NAI OS started, discovered on its next NIM_MODIFY.
        let event = manager.process_event(update_guid(found_again, None, Some("Updated")));
        assert!(matches!(event, Some(SystrayEvent::IconAdd(_))));
        assert_eq!(version_of(event), Some(4));

        // Fresh NIM_ADD starts on legacy protocol until its own NIM_SETVERSION.
        assert_eq!(version_of(manager.process_event(add_guid(re_added))), None);
        assert_eq!(
            manager
                .icon_by_guid(re_added)
                .and_then(|icon| icon.version),
            None
        );

        // Explicit NIM_SETVERSION updates and caches the negotiated version.
        assert_eq!(
            version_of(manager.process_event(update_guid(re_added, Some(4), None))),
            Some(4)
        );
        assert_eq!(
            manager
                .known_versions
                .get(&format!("guid:{re_added}"), |v| *v),
            Some(4)
        );
    }

    #[test]
    fn find_icon_does_not_hijack_live_hwnd_from_second_instance() {
        let existing = SysTrayIcon {
            stable_id: SysTrayIconId::HandleUid(100, 1),
            logical_id: "exe:c:/app.exe|uid:1".to_string(),
            uid: Some(1),
            window_handle: Some(100),
            exe_path: None,
            guid: None,
            tooltip: "Instance 1".to_string(),
            icon_handle: None,
            icon_path: None,
            icon_image_hash: None,
            callback_message: None,
            version: None,
            is_visible: true,
            is_glyph: false,
            is_blinking: false,
            process_id: None,
            process_path: None,
            process_name: None,
            app_user_model_id: None,
            application_display_name: None,
        };

        // Live first-instance HWND must never be rebound to a second instance's HWND.
        assert!(!can_rebind_owner(&existing, 200, |_| true));
        // Dead first-instance HWND allows cross-restart rebind to the new HWND.
        assert!(can_rebind_owner(&existing, 200, |_| false));
        // Same HWND always matches even if alive.
        assert!(can_rebind_owner(&existing, 100, |_| true));
    }

    #[test]
    fn detects_single_color_glyph_images() {
        let mut glyph = image::RgbaImage::new(2, 2);
        glyph.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
        glyph.put_pixel(1, 0, image::Rgba([255, 255, 255, 128]));
        glyph.put_pixel(0, 1, image::Rgba([0, 0, 0, 0]));
        assert!(is_glyph_image(&glyph));

        let mut colored = glyph.clone();
        colored.put_pixel(0, 1, image::Rgba([255, 0, 0, 255]));
        assert!(!is_glyph_image(&colored));
    }

    #[test]
    fn update_without_nif_state_preserves_hidden_visibility() {
        let guid = uuid::Uuid::from_u128(3);
        let manager = SystemTrayManager::new_for_test(HashMap::new());
        manager.process_event(Win32TrayEvent::IconAdd {
            data: IconEventData {
                uid: Some(0),
                window_handle: None,
                guid: Some(guid),
                tooltip: Some("Hidden".to_string()),
                icon_handle: None,
                callback_message: Some(0x8000),
                version: None,
                is_visible: Some(false),
            },
        });
        assert_eq!(manager.icon_by_guid(guid).map(|i| i.is_visible), Some(false));

        // Update without NIF_STATE (`is_visible: None`) keeps the icon hidden.
        manager.process_event(update_guid(guid, None, Some("Still hidden")));
        assert_eq!(manager.icon_by_guid(guid).map(|i| i.is_visible), Some(false));
    }

    #[test]
    fn null_icon_starts_blinking_preserving_existing_image() {
        let guid = uuid::Uuid::from_u128(4);
        let manager = SystemTrayManager::new_for_test(HashMap::new());
        manager.process_event(add_guid(guid));
        manager.icons.get(&SysTrayIconId::Guid(guid), |icon| {
            icon.icon_handle = Some(0x1234);
            icon.icon_path = Some(PathBuf::from("icon.png"));
        });

        let event = manager.process_event(Win32TrayEvent::IconUpdate {
            data: IconEventData {
                uid: None,
                window_handle: None,
                guid: Some(guid),
                tooltip: None,
                icon_handle: Some(0),
                callback_message: None,
                version: None,
                is_visible: None,
            },
        });
        assert!(event.is_some());
        let icon = manager.icon_by_guid(guid).unwrap();
        assert!(icon.is_blinking);
        assert_eq!(icon.icon_handle, Some(0x1234));
        assert_eq!(icon.icon_path, Some(PathBuf::from("icon.png")));
    }
}
