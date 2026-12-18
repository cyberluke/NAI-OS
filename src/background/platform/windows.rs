//! Win32 Concrete Factory & Shell Platform Bridge (`#[cfg(target_os = "windows")]`).

use std::sync::LazyLock;

use nai_desk_abi::desk::WorkstationPlane;

use crate::error::{Result, ResultLogExt};

use super::naf_stream::NafStreamHub;
use super::ports::{DesktopShellPlatformPort, PlatformFactory, StreamBinaryChannelPort};

pub struct Win32ShellPlatform;

impl Win32ShellPlatform {
    #[must_use]
    pub fn instance() -> &'static Self {
        static SHELL: LazyLock<Win32ShellPlatform> = LazyLock::new(|| Win32ShellPlatform);
        &SHELL
    }
}

impl DesktopShellPlatformPort for Win32ShellPlatform {
    fn on_startup(&self) {
        crate::modules::power_optimization::responsiveness::pin_shell_hot();
    }

    fn wait_previous_instance(&self) {
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::Storage::FileSystem::SYNCHRONIZE;
        use windows::Win32::System::Threading::{
            OpenMutexW, ReleaseMutex, SYNCHRONIZATION_ACCESS_RIGHTS, WaitForSingleObject,
        };

        let session_id = crate::windows_api::WindowsApi::current_session_id();
        let mutex_name = format!("Local\\NAI-OS-Instance-{session_id}");
        let wide: Vec<u16> = mutex_name.encode_utf16().chain(Some(0)).collect();

        if let Ok(handle) = unsafe {
            OpenMutexW(
                SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE.0),
                false,
                windows::core::PCWSTR(wide.as_ptr()),
            )
        } {
            let wait = unsafe { WaitForSingleObject(handle, 500) };
            if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
                unsafe {
                    let _ = ReleaseMutex(handle);
                }
            }
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }

    fn register_app_bar(
        &self,
        rect: seelen_core::Rect,
        edge: seelen_core::system_state::AppBarEdge,
    ) -> Result<()> {
        let center = seelen_core::Point {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        };
        let monitor = crate::windows_api::WindowsApi::monitor_from_point(&center);
        let mon_rect = crate::windows_api::WindowsApi::monitor_rect(monitor)?;
        let mut work = seelen_core::Rect {
            left: mon_rect.left,
            top: mon_rect.top,
            right: mon_rect.right,
            bottom: mon_rect.bottom,
        };
        match edge {
            seelen_core::system_state::AppBarEdge::Top => work.top = work.top.max(rect.bottom),
            seelen_core::system_state::AppBarEdge::Bottom => work.bottom = work.bottom.min(rect.top),
            seelen_core::system_state::AppBarEdge::Left => work.left = work.left.max(rect.right),
            seelen_core::system_state::AppBarEdge::Right => work.right = work.right.min(rect.left),
        }
        crate::windows_api::WindowsApi::set_work_area(work)
    }

    fn set_work_area(&self, rect: seelen_core::Rect) -> Result<()> {
        crate::windows_api::WindowsApi::set_work_area(rect)
    }

    fn hide_native_taskbar(&self) {
        crate::widgets::weg::SeelenWeg::hide_native_taskbar();
    }

    fn restore_native_taskbar(&self) {
        crate::widgets::weg::SeelenWeg::restore_native_taskbar().log_error();
    }
}

pub struct Win32PlatformFactory;

impl Win32PlatformFactory {
    #[must_use]
    pub fn instance() -> &'static Self {
        static FACTORY: LazyLock<Win32PlatformFactory> = LazyLock::new(|| Win32PlatformFactory);
        &FACTORY
    }
}

impl PlatformFactory for Win32PlatformFactory {
    fn platform_name(&self) -> &'static str {
        "windows"
    }

    fn workstation_plane(&self) -> &'static dyn WorkstationPlane {
        crate::bridge::SeelenWin32Bridge::instance()
    }

    fn shell_platform(&self) -> &'static dyn DesktopShellPlatformPort {
        Win32ShellPlatform::instance()
    }

    fn stream_channel(&self) -> &'static dyn StreamBinaryChannelPort {
        NafStreamHub::instance()
    }
}
