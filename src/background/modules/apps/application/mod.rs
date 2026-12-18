mod flashing;
pub(crate) mod graphics_capture;
pub mod msix;
pub mod msix_manifest;
pub mod previews;
mod windows;

pub use windows::*;

use std::sync::{LazyLock, Once};

use seelen_core::system_state::UserAppWindow;

use crate::{event_manager, utils::lock_free::SyncVec, windows_api::window::Window};

pub static USER_APPS_MANAGER: LazyLock<UserAppsManager> = LazyLock::new(UserAppsManager::init);

/// Fill the stable logical identity (workspace/project or bounded browser
/// site) and the provider-owned application key. The VS Code parser reads the
/// user's real `window.title` template; caching lives in
/// `weg_core::vscode_title`, so this is cheap per window.
pub(crate) fn enrich_identity(window: &mut UserAppWindow) {
    use crate::modules::weg_core::identity::{self, IdentityProvider};
    // Installed PWAs are hosted by a browser process, so path/AUMID grouping
    // would collapse them into the browser. Publish the provider app key and
    // let every surface (dock, previews, predictions) group them as the app.
    // One probe: resolving the provider twice would clone the PWA table twice
    // for every added/renamed window.
    let (provider, pwa_key) = identity::provider_and_pwa_key(window);
    window.app_key = pwa_key.unwrap_or_default();
    // Only the VS Code family needs the user-template logical id here. Browser
    // and generic windows keep their existing matching path (site slots /
    // title parser); filling a generic id for them could disagree with the
    // prediction target (e.g. Edge's bounded site token).
    window.logical_id = if provider == IdentityProvider::VsCode {
        identity::logical_local_id(window, true)
    } else {
        String::new()
    };
}

/// True once the interactable-window manager is serving data. Identity
/// re-resolution from background refreshes must never force its lazy init.
static USER_APPS_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A provider-table refresh completed while the window manager was still
/// initializing; re-run identity resolution on first use instead of racing the
/// list construction (which could leave the first few windows unkeyed).
static PROVIDER_IDENTITIES_STALE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Re-resolve provider-owned identities after the installed-PWA table changed.
///
/// Windows that already existed when the provider was first probed were
/// enriched against an empty table (no app key), so their dock/preview
/// identity would stay collapsed into the hosting browser until an unrelated
/// title change. Re-enrich them in place and let the debounced window event
/// carry the update to every webview.
pub fn reapply_provider_identities() {
    if !USER_APPS_READY.load(std::sync::atomic::Ordering::Acquire) {
        PROVIDER_IDENTITIES_STALE.store(true, std::sync::atomic::Ordering::Release);
        return;
    }
    PROVIDER_IDENTITIES_STALE.store(false, std::sync::atomic::Ordering::Release);
    let mut changed = Vec::new();
    USER_APPS_MANAGER.interactable_windows.for_each(|window| {
        let previous = window.app_key.clone();
        enrich_identity(window);
        if window.app_key != previous {
            changed.push(window.hwnd);
        }
    });
    for hwnd in changed {
        UserAppsManager::send(UserAppWinEvent::Updated(hwnd));
    }
}

pub struct UserAppsManager {
    pub interactable_windows: SyncVec<UserAppWindow>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAppWinEvent {
    Added(isize),
    Updated(isize),
    Removed(isize),
}

event_manager!(UserAppsManager, UserAppWinEvent);

impl UserAppsManager {
    fn init() -> Self {
        let manager = Self {
            interactable_windows: SyncVec::from(Self::init_listing_app_windows()),
        };
        Self::init_flash_tracking();
        USER_APPS_READY.store(true, std::sync::atomic::Ordering::Release);
        manager
    }

    pub fn instance() -> &'static Self {
        static REAPPLY_ON_FIRST_USE: Once = Once::new();
        REAPPLY_ON_FIRST_USE.call_once(|| {
            if PROVIDER_IDENTITIES_STALE.swap(false, std::sync::atomic::Ordering::AcqRel) {
                reapply_provider_identities();
            }
        });
        &USER_APPS_MANAGER
    }

    pub fn contains_win(&self, window: &Window) -> bool {
        let hwnd = window.address();
        self.interactable_windows.any(|w| w.hwnd == hwnd)
    }

    /// Atomically inserts `window` if it isn't already tracked. Returns `true` if it was
    /// inserted. Using a single locked check-and-insert avoids the race between the WinEvent
    /// dispatcher thread and the `InteractableWindowsRevalidator` thread both observing the
    /// window as untracked and pushing a duplicate entry.
    fn add_win(&self, window: &Window) -> bool {
        let hwnd = window.address();
        let is_focused = window.is_focused();
        self.interactable_windows.get_or_insert_with(
            |w| w.hwnd == hwnd,
            || {
                log::trace!("Adding: {window}");
                let mut serialized = window.to_serializable();
                enrich_identity(&mut serialized);
                if is_focused {
                    serialized.last_foreground_at = windows::now_millis();
                }
                serialized
            },
        )
    }

    fn remove_win(&self, window: &Window) {
        log::trace!("Removing: {window}");
        let hwnd = window.address();
        self.interactable_windows.retain(|w| w.hwnd != hwnd);
    }
}
