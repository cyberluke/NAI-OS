use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentPackageDef {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub widgets: &'static [&'static str],
    pub catalogs: &'static [&'static str],
    pub has_static_resources: bool,
    pub hot_reloadable: bool,
}

pub const COMPONENT_PACKAGES: &[ComponentPackageDef] = &[
    ComponentPackageDef {
        id: "apps-launcher",
        title: "NAI Apps Launcher",
        description: "Launcher shell, Home grid, AI Apps & Agentic Apps Store views, and app launch integration.",
        widgets: &["@seelen/apps-menu"],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "store-catalog",
        title: "AI & Agentic Store Catalog",
        description: "Curated AI Apps catalog, Agentic Apps manifests, and store artwork.",
        widgets: &["@seelen/apps-menu", "@seelen/settings"],
        catalogs: &["ai-apps", "agentic-apps"],
        has_static_resources: false,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "fancy-toolbar",
        title: "Fancy Toolbar & Modules",
        description: "Top Fancy Toolbar shell, Lattice module host, Transfer Manager, ticker, and built-in toolbar plugins.",
        widgets: &[
            "@seelen/fancy-toolbar",
            "@seelen/download-manager",
            "@seelen/bluetooth-popup",
            "@seelen/network-popup",
            "@seelen/calendar-popup",
            "@seelen/media-popup",
            "@seelen/notifications",
            "@seelen/quick-settings",
            "@seelen/system-tray",
            "@seelen/user-menu",
            "@seelen/keyboard-selector",
            "@seelen/icon-editor",
        ],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "dock",
        title: "Dock, Previews & Switcher",
        description: "Bottom Dock/Taskbar, live window previews, context menu, and task switcher.",
        widgets: &[
            "@seelen/weg",
            "@seelen/weg-preview",
            "@seelen/context-menu",
            "@seelen/task-switcher",
        ],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "npilot",
        title: "N-Pilot Companion",
        description: "N-Pilot flyout UI, avatar/voice controls, and companion runtime overlay.",
        widgets: &["@seelen/npilot-flyout"],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "desktop-shell",
        title: "Desktop Shell Widgets",
        description: "Wallpaper Manager, Window Manager overlays, Flyouts, Workspaces Viewer, Power Menu, Tooltip, and Predictor Overlay.",
        widgets: &[
            "@seelen/wallpaper-manager",
            "@seelen/window-manager",
            "@seelen/flyouts",
            "@seelen/workspaces-viewer",
            "@seelen/power-menu",
            "@seelen/tooltip",
            "@seelen/media-host",
            "@seelen/predictor-overlay",
            "@seelen/lusi-widgets",
        ],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "settings-ui",
        title: "Settings UI",
        description: "NAI OS Settings experience and component management surfaces.",
        widgets: &["@seelen/settings"],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
    ComponentPackageDef {
        id: "shared-assets",
        title: "Shared Themes, Bootstrap & Icons",
        description: "Default themes, widget entry-point bootstrap, icon packs, fonts, and system popups.",
        widgets: &[
            "@seelen/apps-menu",
            "@seelen/fancy-toolbar",
            "@seelen/weg",
            "@seelen/weg-preview",
            "@seelen/settings",
            "@seelen/wallpaper-manager",
        ],
        catalogs: &[],
        has_static_resources: true,
        hot_reloadable: true,
    },
];

pub fn find_package_def(id: &str) -> Option<&'static ComponentPackageDef> {
    COMPONENT_PACKAGES.iter().find(|pkg| pkg.id == id)
}
