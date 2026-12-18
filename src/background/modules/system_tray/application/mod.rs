pub mod tray_hook_loader;
pub mod tray_icon;
mod util;

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, Once, OnceLock},
    time::Duration,
};

use seelen_core::system_state::{SysTrayIcon, SysTrayIconId};
use slu_ipc::messages::Win32TrayEvent;

use crate::{
    event_manager, hook::HookManager,
    modules::system_tray::{
        application::tray_hook_loader::TrayHookLoader,
        domain as tray_domain,
    },
    utils::{keyed_debounce::KeyedDebounce, lock_free::SyncHashMap},
    windows_api::window::event::WinEvent,
};

const BLINK_END_DELAY: Duration = Duration::from_millis(1500);

pub struct SystemTrayManager {
    icons: SyncHashMap<SysTrayIconId, SysTrayIcon>,
    /// Process that owned each icon's window when it was registered, used to
    /// detect a recycled window handle.
    owners: SyncHashMap<SysTrayIconId, u32>,
    /// Icon images already written to disk, keyed by owner and `HICON`.
    /// Apps like Task Manager alternate between a few handles on every update,
    /// so each `HICON` is converted and written only once.
    images: SyncHashMap<String, HashMap<isize, tray_icon::SavedIconImage>>,
    /// Protocol version last negotiated (`NIM_SETVERSION`) per `logical_id`,
    /// persisted across restarts so apps that ignore `TaskbarCreated` and are
    /// rediscovered via `NIM_MODIFY` keep v3/v4 interaction semantics.
    known_versions: SyncHashMap<String, u32>,
    persist_versions: bool,
    blink_end: OnceLock<KeyedDebounce<SysTrayIconId>>,
    _loader: Mutex<Option<TrayHookLoader>>,
}

#[derive(Debug, Clone)]
pub enum SystemTrayEvent {
    Changed,
}

event_manager!(SystemTrayManager, SystemTrayEvent);

impl SystemTrayManager {
    fn create() -> Self {
        log::trace!("Creating system tray manager");

        let known_versions = SyncHashMap::new();
        known_versions.replace(tray_domain::load_known_versions());

        let loader = match TrayHookLoader::new() {
            Ok(loader) => Some(loader),
            Err(err) => {
                log::error!("Failed to create tray hook loader: {:?}", err);
                None
            }
        };

        Self {
            icons: SyncHashMap::new(),
            owners: SyncHashMap::new(),
            images: SyncHashMap::new(),
            known_versions,
            persist_versions: true,
            blink_end: OnceLock::new(),
            _loader: Mutex::new(loader),
        }
    }

    /// Ensures the Explorer taskbar hook DLL is loaded once `Shell_TrayWnd`
    /// appears (e.g. after Explorer desktop shell recovery via `TaskbarCreated`).
    pub fn ensure_hook_loader(&self) {
        let mut guard = self._loader.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            match TrayHookLoader::new() {
                Ok(loader) => {
                    log::info!("Tray hook loader attached after shell recovery");
                    *guard = Some(loader);
                }
                Err(err) => {
                    log::debug!("Tray hook loader retry deferred: {:?}", err);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn new_for_test(versions: HashMap<String, u32>) -> Self {
        let known_versions = SyncHashMap::new();
        known_versions.replace(versions);
        Self {
            icons: SyncHashMap::new(),
            owners: SyncHashMap::new(),
            images: SyncHashMap::new(),
            known_versions,
            persist_versions: false,
            blink_end: OnceLock::new(),
            _loader: Mutex::new(None),
        }
    }

    pub fn instance() -> &'static Self {
        static SYSTEM_TRAY_MANAGER: LazyLock<SystemTrayManager> =
            LazyLock::new(SystemTrayManager::create);
        static WIN_EVENTS: Once = Once::new();

        let manager = &*SYSTEM_TRAY_MANAGER;
        // Subscribed only after the manager is fully created: the callback calls
        // `instance()`, so doing it inside `create` could re-enter the LazyLock.
        WIN_EVENTS.call_once(|| {
            let _ = manager.blink_end.set(KeyedDebounce::new(
                BLINK_END_DELAY,
                move |icon_id: SysTrayIconId| {
                    Self::instance().stop_blinking(&icon_id);
                },
            ));
            // Explorer drops the icons of dead windows without notifying the
            // hook, so react to the owner window being destroyed instead.
            HookManager::subscribe(|(event, window)| {
                if event == WinEvent::ObjectDestroy {
                    Self::on_window_destroyed(window.address());
                }
            });
        });
        manager
    }

    pub(super) fn stop_blinking(&self, id: &SysTrayIconId) {
        let stopped = self.icons.get(id, |icon| {
            if icon.is_blinking {
                icon.is_blinking = false;
                true
            } else {
                false
            }
        });
        if stopped == Some(true) {
            log::trace!("Tray icon stopped blinking: {id}");
            Self::send(SystemTrayEvent::Changed);
        }
    }

    /// Drops the icons owned by a window that was just destroyed.
    fn on_window_destroyed(address: isize) {
        let manager = Self::instance();
        let owns_icon = manager
            .icons
            .any(|(_, icon)| icon.window_handle == Some(address));
        if owns_icon && manager.prune_dead_icons() {
            Self::send(SystemTrayEvent::Changed);
        }
    }

    /// Handles a tray event received via IPC
    /// This method should be called from the AppIpc handler
    pub fn handle_tray_event(event: Win32TrayEvent) {
        let manager = Self::instance();
        let changed = manager.process_event(event).is_some();
        let pruned = manager.prune_dead_icons();
        if changed || pruned {
            Self::send(SystemTrayEvent::Changed);
        }
    }
}
