//! Platform Abstract Factory & Binary `NAF/1` Stream Data Plane.

pub mod naf_stream;
pub mod ports;
#[cfg(not(target_os = "windows"))]
pub mod unix;
#[cfg(target_os = "windows")]
pub mod windows;

pub use naf_stream::NafStreamHub;
pub use ports::{
    DesktopShellPlatformPort, PlatformFactory, StreamBinaryChannelPort, StreamChannelEndpoint,
};

#[must_use]
pub fn platform_factory() -> &'static dyn PlatformFactory {
    #[cfg(target_os = "windows")]
    {
        windows::Win32PlatformFactory::instance()
    }
    #[cfg(not(target_os = "windows"))]
    {
        unix::UnixPlatformFactory::instance()
    }
}
