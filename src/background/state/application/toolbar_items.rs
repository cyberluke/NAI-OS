use std::{collections::HashSet, sync::LazyLock};

use parking_lot::Mutex;
use seelen_core::{
    resource::WidgetId,
    state::{ToolbarItem, ToolbarItem2, ToolbarState},
};

use crate::{
    error::{Result, ResultLogExt},
    utils::{atomic_write_file, constants::SEELEN_COMMON},
};

pub static TOOLBAR_ITEMS_MANAGER: LazyLock<ToolbarItemsManager> = LazyLock::new(|| {
    let manager = ToolbarItemsManager {
        items: Mutex::new(ToolbarState::default()),
    };
    manager.load().log_error();
    manager
});

pub struct ToolbarItemsManager {
    items: Mutex<ToolbarState>,
}

impl ToolbarItemsManager {
    pub fn get(&self) -> ToolbarState {
        self.items.lock().clone()
    }

    pub fn write(&self, mut items: ToolbarState) -> Result<()> {
        // Curated NAI modules are non-removable: preserve all default plugins across writes.
        items = merge_defaults(items);
        items.sanitize();
        let path = SEELEN_COMMON
            .widget_data_dir(&WidgetId::known_toolbar())
            .join("state.yml");
        // Hold the lock while writing so concurrent saves (one webview per
        // monitor) are serialized instead of racing on the same file.
        let mut guard = self.items.lock();
        atomic_write_file(&path, serde_yaml::to_string(&items)?.as_bytes())?;
        *guard = items;
        Ok(())
    }

    pub fn load(&self) -> Result<()> {
        let path = SEELEN_COMMON
            .widget_data_dir(&WidgetId::known_toolbar())
            .join("state.yml");

        let items = if path.exists() {
            let mut items: ToolbarState = serde_yaml::from_str(&std::fs::read_to_string(&path)?)?;
            // Merge-upgrade: seed any NEW default items into an existing toolbar
            // state, so a shipped default plugin appears for existing users too
            // (not only fresh installs). Missing defaults are appended to their
            // group; existing user-removed items are never re-added here (they
            // are simply absent from the merged defaults).
            items = merge_defaults(items);
            items.sanitize();
            let _ = atomic_write_file(&path, serde_yaml::to_string(&items)?.as_bytes());
            items
        } else {
            let mut items = initial_items();
            items.sanitize();
            atomic_write_file(&path, serde_yaml::to_string(&items)?.as_bytes())?;
            items
        };

        *self.items.lock() = items;
        Ok(())
    }
}

fn initial_items() -> ToolbarState {
    ToolbarState {
        left: vec![
            ToolbarItem2::Plugin("@seelen/tb-user-menu".into()),
            ToolbarItem2::Inline(Box::new(ToolbarItem {
                template: "return \"|\"".into(),
                ..Default::default()
            })),
            ToolbarItem2::Plugin("@default/focused-app".into()),
            ToolbarItem2::Inline(Box::new(ToolbarItem {
                scopes: HashSet::from(["FocusedApp".to_owned()]),
                template: "return focusedApp.title ? \"-\" : \"\"".into(),
                ..Default::default()
            })),
            ToolbarItem2::Plugin("@default/focused-app-title".into()),
        ],
        center: vec![ToolbarItem2::Plugin("@seelen/tb-calendar-popup".into())],
        right: vec![
            ToolbarItem2::Plugin("@default/nai-lattice".into()),
            ToolbarItem2::Plugin("@seelen/tb-seelen-launcher".into()),
            ToolbarItem2::Plugin("@seelen/tb-theselfie".into()),
            ToolbarItem2::Plugin("@seelen/tb-system-tray".into()),
            ToolbarItem2::Plugin("@default/dock-predictor".into()),
            ToolbarItem2::Plugin("@seelen/tb-notifications".into()),
            ToolbarItem2::Plugin("@seelen/tb-bluetooth-popup".into()),
            ToolbarItem2::Plugin("@seelen/tb-network-popup".into()),
            ToolbarItem2::Plugin("@seelen/tb-media-popup".into()),
            ToolbarItem2::Plugin("@default/power".into()),
            ToolbarItem2::Plugin("@seelen/tb-keyboard-selector".into()),
            ToolbarItem2::Plugin("@seelen/tb-quick-settings".into()),
            ToolbarItem2::Plugin("@seelen/tb-agentic-queue".into()),
        ],
        ..Default::default()
    }
}

/// Item id used to dedupe during the merge-upgrade.
fn item_key(item: &ToolbarItem2) -> Option<String> {
    match item {
        // `ToolbarItem2::Plugin` holds a `PluginId` (a `ResourceId` newtype); the
        // dedupe key is its string form (`Display` impl via `identifier_impl!`).
        ToolbarItem2::Plugin(id) => Some(id.to_string()),
        ToolbarItem2::Inline(_) => None,
    }
}

/// Merge the DEFAULT toolbar items into an existing saved state, appending only
/// the defaults missing by plugin id. Preserves user order; a missing default is
/// re-seeded on every load, so removing one is not permanent. Best-effort: the
/// caller persists the result; a failure to persist is non-fatal on load.
fn merge_defaults(mut items: ToolbarState) -> ToolbarState {
    let defaults = initial_items();
    for (group, default_items) in [
        (&mut items.left, &defaults.left),
        (&mut items.center, &defaults.center),
        (&mut items.right, &defaults.right),
    ] {
        let existing: HashSet<String> = group.iter().filter_map(item_key).collect();
        for d in default_items {
            if let Some(key) = item_key(d)
                && !existing.contains(&key)
            {
                group.push(d.clone());
            }
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_right_toolbar_order_matches_canonical_spec() {
        let defaults = initial_items();
        let right_ids: Vec<String> = defaults.right.iter().filter_map(item_key).collect();
        assert_eq!(
            right_ids,
            vec![
                "@default/nai-lattice",
                "@seelen/tb-seelen-launcher",
                "@seelen/tb-theselfie",
                "@seelen/tb-system-tray",
                "@default/dock-predictor",
                "@seelen/tb-notifications",
                "@seelen/tb-bluetooth-popup",
                "@seelen/tb-network-popup",
                "@seelen/tb-media-popup",
                "@default/power",
                "@seelen/tb-keyboard-selector",
                "@seelen/tb-quick-settings",
                "@seelen/tb-agentic-queue",
            ]
        );
    }
}
