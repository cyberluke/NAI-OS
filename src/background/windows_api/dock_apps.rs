//! Windows that NAI OS intentionally surfaces as DOCK APPLICATIONS.
//!
//! Every window owned by the NAI OS process is normally filtered out of the
//! dock (`is_interactable_window`): widgets, popups and panels are shell
//! chrome, not apps. A hosted panel is different — the Lattice dashboard is a
//! real, decorated app window the user expects to find in the dock.
//!
//! A hosted window registered here is allowed through the interactable-window
//! filter and gets its dock identity (display name + relaunch icon/command)
//! overlaid in [`Window::to_serializable`], so the dock renders "NAI Lattice"
//! with the Lattice icon instead of "NAI-OS".
//!
//! [`Window::to_serializable`]: crate::windows_api::window::Window::to_serializable

use std::{collections::HashMap, path::PathBuf, sync::LazyLock};

use crate::utils::lock_free::TracedMutex;

#[derive(Clone, Debug)]
pub struct DockApp {
    /// Display name shown by the dock.
    pub name: String,
    /// Icon-pack identity used to resolve the dock artwork (a curated entry in
    /// an active icon pack). `None` falls back to the process icon.
    pub umid: Option<String>,
    /// Icon file used for the dock tile (PNG/ICO/EXE). `None` falls back to the
    /// process executable icon.
    pub icon: Option<PathBuf>,
    /// Program used if the item is launched while no window exists. The dock
    /// focuses the live window first, so this is only a fallback.
    pub relaunch_command: Option<String>,
}

static REGISTRY: LazyLock<TracedMutex<HashMap<isize, DockApp>>> =
    LazyLock::new(|| TracedMutex::new(HashMap::new()));

pub fn register(hwnd: isize, app: DockApp) {
    log::info!(
        "dock-app registered: hwnd={hwnd} name={} icon={:?}",
        app.name,
        app.icon
    );
    REGISTRY.lock().insert(hwnd, app);
}

pub fn unregister(hwnd: isize) {
    if REGISTRY.lock().remove(&hwnd).is_some() {
        log::info!("dock-app unregistered: hwnd={hwnd}");
    }
}

pub fn get(hwnd: isize) -> Option<DockApp> {
    REGISTRY.lock().get(&hwnd).cloned()
}

/// Whether this NAI OS window is an intentional dock app (and may bypass the
/// process-wide "Seelen windows are chrome" filter).
pub fn is_registered(hwnd: isize) -> bool {
    REGISTRY.lock().contains_key(&hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> DockApp {
        DockApp {
            name: name.to_string(),
            umid: None,
            icon: None,
            relaunch_command: None,
        }
    }

    #[test]
    fn register_get_and_unregister_roundtrip() {
        let hwnd = -987_654;
        assert!(!is_registered(hwnd));
        register(hwnd, app("Test Hosted App"));
        assert!(is_registered(hwnd));
        assert_eq!(get(hwnd).unwrap().name, "Test Hosted App");
        unregister(hwnd);
        assert!(!is_registered(hwnd));
        assert!(get(hwnd).is_none());
    }

    #[test]
    fn registering_the_same_hwnd_replaces_the_identity() {
        let hwnd = -987_655;
        register(hwnd, app("Old"));
        register(hwnd, app("New"));
        assert_eq!(get(hwnd).unwrap().name, "New");
        unregister(hwnd);
    }
}
