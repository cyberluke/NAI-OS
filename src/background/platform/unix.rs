//! Unix / XFCE + X11 Concrete Factory & Shell Platform Bridge (`#[cfg(not(target_os = "windows"))]`).

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use nai_desk_abi::desk::{Rect2D, WorkstationPlane};
use parking_lot::Mutex;

use crate::bridge::unix_desk_host::{DockEdge, UnixDeskHost, ewmh_strut_for_dock};
use crate::error::Result;

use super::naf_stream::NafStreamHub;
use super::ports::{DesktopShellPlatformPort, PlatformFactory, StreamBinaryChannelPort};

pub struct UnixShellPlatform {
    struts: Mutex<Vec<(DockEdge, [u32; 12])>>,
    work_area: Mutex<Option<seelen_core::Rect>>,
    native_panel_hidden: AtomicBool,
}

impl UnixShellPlatform {
    #[must_use]
    pub fn instance() -> &'static Self {
        static SHELL: LazyLock<UnixShellPlatform> = LazyLock::new(|| UnixShellPlatform {
            struts: Mutex::new(Vec::new()),
            work_area: Mutex::new(None),
            native_panel_hidden: AtomicBool::new(false),
        });
        &SHELL
    }

    #[must_use]
    pub fn recorded_struts(&self) -> Vec<(DockEdge, [u32; 12])> {
        self.struts.lock().clone()
    }

    #[must_use]
    pub fn cached_work_area(&self) -> Option<seelen_core::Rect> {
        self.work_area.lock().clone()
    }

    #[must_use]
    pub fn is_native_panel_hidden(&self) -> bool {
        self.native_panel_hidden.load(Ordering::Acquire)
    }
}

impl DesktopShellPlatformPort for UnixShellPlatform {
    fn on_startup(&self) {
        let _ = UnixDeskHost::instance();
    }

    fn wait_previous_instance(&self) {}

    fn register_app_bar(
        &self,
        rect: seelen_core::Rect,
        edge: seelen_core::system_state::AppBarEdge,
    ) -> Result<()> {
        let dock_edge = match edge {
            seelen_core::system_state::AppBarEdge::Left => DockEdge::Left,
            seelen_core::system_state::AppBarEdge::Right => DockEdge::Right,
            seelen_core::system_state::AppBarEdge::Top => DockEdge::Top,
            seelen_core::system_state::AppBarEdge::Bottom => DockEdge::Bottom,
        };
        let dock_bounds = Rect2D::new(
            rect.left,
            rect.top,
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        );
        let mon_bounds = UnixDeskHost::instance()
            .list_monitors(None)
            .ok()
            .and_then(|list| {
                list.iter()
                    .find(|m| m.bounds.intersects(&dock_bounds))
                    .or_else(|| list.first())
                    .map(|m| m.bounds)
            })
            .unwrap_or(dock_bounds);

        let strut = ewmh_strut_for_dock(dock_edge, dock_bounds, mon_bounds);
        let mut struts = self.struts.lock();
        if let Some(existing) = struts.iter_mut().find(|(e, _)| *e == dock_edge) {
            existing.1 = strut;
        } else {
            struts.push((dock_edge, strut));
        }
        Ok(())
    }

    fn set_work_area(&self, rect: seelen_core::Rect) -> Result<()> {
        *self.work_area.lock() = Some(rect);
        Ok(())
    }

    fn hide_native_taskbar(&self) {
        self.native_panel_hidden.store(true, Ordering::Release);
    }

    fn restore_native_taskbar(&self) {
        self.native_panel_hidden.store(false, Ordering::Release);
    }
}

pub struct UnixPlatformFactory;

impl UnixPlatformFactory {
    #[must_use]
    pub fn instance() -> &'static Self {
        static FACTORY: LazyLock<UnixPlatformFactory> = LazyLock::new(|| UnixPlatformFactory);
        &FACTORY
    }
}

impl PlatformFactory for UnixPlatformFactory {
    fn platform_name(&self) -> &'static str {
        "unix-xfce"
    }

    fn workstation_plane(&self) -> &'static dyn WorkstationPlane {
        UnixDeskHost::instance()
    }

    fn shell_platform(&self) -> &'static dyn DesktopShellPlatformPort {
        UnixShellPlatform::instance()
    }

    fn stream_channel(&self) -> &'static dyn StreamBinaryChannelPort {
        NafStreamHub::instance()
    }
}
