//! SOLID platform abstraction ports & GoF Abstract Factory (`PlatformFactory`).
//!
//! Decouples the open desktop shell from OS-specific implementations (Win32 vs
//! Unix/XFCE) and enforces binary `NAF/1` transport for `StreamSeat` pixel frames.

use nai_desk_abi::desk::WorkstationPlane;
use nai_desk_abi::stream::{StreamFrameHeader, StreamSeatConfig};
use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Endpoint descriptor negotiated on the control plane so consumers connect
/// directly to the binary `NAF/1` `StreamSeat` data plane instead of JSON-RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamChannelEndpoint {
    pub stream_id: String,
    pub transport: String,
    pub addr: String,
    pub shm_segment: Option<String>,
}

/// Interface-segregated (ISP) shell lifecycle and work-area reservation port.
pub trait DesktopShellPlatformPort: Send + Sync {
    fn on_startup(&self);
    fn wait_previous_instance(&self);
    fn register_app_bar(
        &self,
        rect: seelen_core::Rect,
        edge: seelen_core::system_state::AppBarEdge,
    ) -> Result<()>;
    fn set_work_area(&self, rect: seelen_core::Rect) -> Result<()>;
    fn hide_native_taskbar(&self);
    fn restore_native_taskbar(&self);
}

/// Dedicated `NAF/1` binary data plane for `StreamSeat` frames (`NSTM` packets).
///
/// Pixel and dirty-rect payloads travel strictly as binary frames (never Base64
/// over JSON-RPC).
pub trait StreamBinaryChannelPort: Send + Sync {
    fn open_binary_channel(&self, config: &StreamSeatConfig) -> Result<StreamChannelEndpoint>;
    fn push_binary_frame(
        &self,
        stream_id: &str,
        header: &StreamFrameHeader,
        tiles_payload: &[u8],
    ) -> Result<()>;
    fn pop_binary_frame(&self, stream_id: &str) -> Result<Option<(StreamFrameHeader, Vec<u8>)>>;
    fn close_binary_channel(&self, stream_id: &str) -> Result<()>;
}

/// GoF Abstract Factory exposing the coherent family of platform ports.
pub trait PlatformFactory: Send + Sync {
    fn platform_name(&self) -> &'static str;
    fn workstation_plane(&self) -> &'static dyn WorkstationPlane;
    fn shell_platform(&self) -> &'static dyn DesktopShellPlatformPort;
    fn stream_channel(&self) -> &'static dyn StreamBinaryChannelPort;
}
