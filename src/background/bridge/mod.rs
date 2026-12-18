//! Desktop Host -> Workstation ABI bridge module (`SeelenWin32Bridge`, `UnixDeskHost`) and GoF extension boundary (`NaiExtensionRegistry`).

pub mod extension_registry;
pub mod infrastructure;
pub mod seelen_win32_bridge;
pub mod unix_desk_host;

use nai_desk_abi::desk::WorkstationPlane;

pub use extension_registry::{
    ExtensionBundleFactory, ExtensionEventSink, ExtensionIpcTransport, ExtensionManifest,
    ExtensionPortKind, ExtensionPortStatus, ExtensionRegistryStatus,
    ManagedWorkerJsonLineTransport, NaiExtensionRegistry, NamedPipeJsonLineTransport,
    NullExtensionBundle, ProcessProxyExtensionBundle,
};
pub use infrastructure::register_bridge_hooks;
pub use seelen_win32_bridge::{
    ProcessProxySeatDriver, SeatDriverRegistry, SeatManifestEntry, SeatTransportKind,
    SeelenWin32Bridge,
};
pub use unix_desk_host::{
    DockEdge, EwmhWindowMetadata, EwmhWindowState, EwmhWindowType, UnixDeskHost,
    decode_ewmh_xid_array, ewmh_strut_for_dock, parse_ewmh_window_list, parse_wm_class_property,
};

/// Returns the active platform [`WorkstationPlane`] singleton via [`crate::platform::platform_factory()`].
#[must_use]
pub fn active_workstation_plane() -> &'static dyn WorkstationPlane {
    crate::platform::platform_factory().workstation_plane()
}
