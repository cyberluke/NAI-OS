use crate::desk::SurfaceId;
use crate::node::NodeId;
use crate::{AbiError, AbiResult, ProtocolError};
use serde::{Deserialize, Serialize};

/// Binary `StreamSeat` frame magic (`'NSTM'` in big-endian ASCII / `0x4E53_544D`).
pub const STREAM_FRAME_MAGIC: u32 = 0x4E53_544D;
/// Current binary `StreamSeat` wire header version.
pub const STREAM_FRAME_VERSION: u16 = 1;
/// Serialized byte length of [`StreamFrameHeader`].
pub const STREAM_FRAME_HEADER_SIZE: usize = 32;
/// Serialized byte length of [`DirtyRectHeader`].
pub const DIRTY_RECT_HEADER_SIZE: usize = 16;
/// Serialized byte length of [`CopyRectOp`].
pub const COPY_RECT_OP_SIZE: usize = 12;

/// Dirty-rect tile flag indicating a self-contained keyframe tile.
pub const DIRTY_RECT_FLAG_KEYFRAME: u8 = 0x01;
/// Dirty-rect tile flag indicating an XOR delta against the prior frame.
pub const DIRTY_RECT_FLAG_XOR_DELTA: u8 = 0x02;

/// Native framebuffer pixel layout advertised by a `StreamSeat` producer.
/// Retro nodes transmit their native layout so shaders on the Operator GPU do conversion.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    Bgra32 = 0,
    Bgr24 = 1,
    Rgb565 = 2,
    Pal8Vga = 3,
    I420 = 4,
}

impl PixelFormat {
    /// Wire discriminant matching C89 `naf_pixel_format_t` and TypeScript `PixelFormatCode`.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a wire discriminant into a [`PixelFormat`].
    pub fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            0 => Ok(Self::Bgra32),
            1 => Ok(Self::Bgr24),
            2 => Ok(Self::Rgb565),
            3 => Ok(Self::Pal8Vga),
            4 => Ok(Self::I420),
            _ => Err(ProtocolError::InvalidArgument {
                field: "pixel_format".to_owned(),
                reason: format!("unknown pixel_format discriminant {value}"),
            }),
        }
    }

    /// Returns bytes per pixel for packed formats, or `None` for planar formats (`I420`).
    #[must_use]
    pub const fn bytes_per_pixel(self) -> Option<usize> {
        match self {
            Self::Bgra32 => Some(4),
            Self::Bgr24 => Some(3),
            Self::Rgb565 => Some(2),
            Self::Pal8Vga => Some(1),
            Self::I420 => None,
        }
    }
}

impl TryFrom<u8> for PixelFormat {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value)
    }
}

/// Wire or zero-copy local transport encoding negotiated for a `surface.stream`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamEncoding {
    ShmLease = 0,
    CopyRect = 1,
    XorLz4 = 2,
    Zrle = 3,
    Mjpeg = 4,
    Xvid = 5,
    WebRtc = 6,
}

impl StreamEncoding {
    /// Wire discriminant matching C89 `naf_stream_encoding_t` and TypeScript `StreamEncodingCode`.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a wire discriminant into a [`StreamEncoding`].
    pub fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            0 => Ok(Self::ShmLease),
            1 => Ok(Self::CopyRect),
            2 => Ok(Self::XorLz4),
            3 => Ok(Self::Zrle),
            4 => Ok(Self::Mjpeg),
            5 => Ok(Self::Xvid),
            6 => Ok(Self::WebRtc),
            _ => Err(ProtocolError::InvalidArgument {
                field: "encoding".to_owned(),
                reason: format!("unknown stream encoding discriminant {value}"),
            }),
        }
    }
}

impl TryFrom<u8> for StreamEncoding {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value)
    }
}

/// Fixed 32-byte little-endian binary frame header for `StreamSeat` `NAF/1` frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StreamFrameHeader {
    pub magic: u32,
    pub version: u16,
    pub pixel_format: u8,
    pub encoding: u8,
    pub surface_hash: u64,
    pub seq: u64,
    pub width: u16,
    pub height: u16,
    pub stride: u16,
    pub tile_count: u16,
}

impl StreamFrameHeader {
    /// Construct a header populated with [`STREAM_FRAME_MAGIC`] and [`STREAM_FRAME_VERSION`].
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        pixel_format: PixelFormat,
        encoding: StreamEncoding,
        surface_hash: u64,
        seq: u64,
        width: u16,
        height: u16,
        stride: u16,
        tile_count: u16,
    ) -> Self {
        Self {
            magic: STREAM_FRAME_MAGIC,
            version: STREAM_FRAME_VERSION,
            pixel_format: pixel_format.as_u8(),
            encoding: encoding.as_u8(),
            surface_hash,
            seq,
            width,
            height,
            stride,
            tile_count,
        }
    }

    /// Encode this header into a canonical 32-byte little-endian buffer.
    #[must_use]
    pub fn to_le_bytes(&self) -> [u8; STREAM_FRAME_HEADER_SIZE] {
        let mut out = [0u8; STREAM_FRAME_HEADER_SIZE];
        out[0..4].copy_from_slice(&self.magic.to_le_bytes());
        out[4..6].copy_from_slice(&self.version.to_le_bytes());
        out[6] = self.pixel_format;
        out[7] = self.encoding;
        out[8..16].copy_from_slice(&self.surface_hash.to_le_bytes());
        out[16..24].copy_from_slice(&self.seq.to_le_bytes());
        out[24..26].copy_from_slice(&self.width.to_le_bytes());
        out[26..28].copy_from_slice(&self.height.to_le_bytes());
        out[28..30].copy_from_slice(&self.stride.to_le_bytes());
        out[30..32].copy_from_slice(&self.tile_count.to_le_bytes());
        out
    }

    /// Decode and validate a 32-byte little-endian [`StreamFrameHeader`].
    pub fn from_le_bytes(buf: &[u8]) -> Result<Self, ProtocolError> {
        if buf.len() < STREAM_FRAME_HEADER_SIZE {
            return Err(ProtocolError::InvalidArgument {
                field: "buffer".to_owned(),
                reason: format!(
                    "stream frame header requires {STREAM_FRAME_HEADER_SIZE} bytes, got {}",
                    buf.len()
                ),
            });
        }

        let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != STREAM_FRAME_MAGIC {
            return Err(ProtocolError::InvalidArgument {
                field: "magic".to_owned(),
                reason: format!(
                    "invalid stream frame magic 0x{magic:08X}; expected 0x{STREAM_FRAME_MAGIC:08X}"
                ),
            });
        }

        let version = u16::from_le_bytes([buf[4], buf[5]]);
        if version != STREAM_FRAME_VERSION {
            return Err(ProtocolError::UnsupportedVersion {
                expected: u32::from(STREAM_FRAME_VERSION),
                found: u32::from(version),
            });
        }

        let pixel_format = buf[6];
        let encoding = buf[7];
        let _ = PixelFormat::from_u8(pixel_format)?;
        let _ = StreamEncoding::from_u8(encoding)?;

        Ok(Self {
            magic,
            version,
            pixel_format,
            encoding,
            surface_hash: u64::from_le_bytes([
                buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
            ]),
            seq: u64::from_le_bytes([
                buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
            ]),
            width: u16::from_le_bytes([buf[24], buf[25]]),
            height: u16::from_le_bytes([buf[26], buf[27]]),
            stride: u16::from_le_bytes([buf[28], buf[29]]),
            tile_count: u16::from_le_bytes([buf[30], buf[31]]),
        })
    }

    #[must_use]
    pub fn pixel_format_enum(&self) -> Result<PixelFormat, ProtocolError> {
        PixelFormat::from_u8(self.pixel_format)
    }

    #[must_use]
    pub fn encoding_enum(&self) -> Result<StreamEncoding, ProtocolError> {
        StreamEncoding::from_u8(self.encoding)
    }
}

/// Fixed 16-byte little-endian header describing one dirty tile/rectangle inside a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DirtyRectHeader {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub encoding: u8,
    pub flags: u8,
    pub reserved: u16,
    pub payload_len: u32,
}

impl DirtyRectHeader {
    /// Encode this tile header into a canonical 16-byte little-endian buffer.
    #[must_use]
    pub fn to_le_bytes(&self) -> [u8; DIRTY_RECT_HEADER_SIZE] {
        let mut out = [0u8; DIRTY_RECT_HEADER_SIZE];
        out[0..2].copy_from_slice(&self.x.to_le_bytes());
        out[2..4].copy_from_slice(&self.y.to_le_bytes());
        out[4..6].copy_from_slice(&self.width.to_le_bytes());
        out[6..8].copy_from_slice(&self.height.to_le_bytes());
        out[8] = self.encoding;
        out[9] = self.flags;
        out[10..12].copy_from_slice(&self.reserved.to_le_bytes());
        out[12..16].copy_from_slice(&self.payload_len.to_le_bytes());
        out
    }

    /// Decode and validate a 16-byte little-endian [`DirtyRectHeader`].
    pub fn from_le_bytes(buf: &[u8]) -> Result<Self, ProtocolError> {
        if buf.len() < DIRTY_RECT_HEADER_SIZE {
            return Err(ProtocolError::InvalidArgument {
                field: "buffer".to_owned(),
                reason: format!(
                    "dirty rect header requires {DIRTY_RECT_HEADER_SIZE} bytes, got {}",
                    buf.len()
                ),
            });
        }

        let encoding = buf[8];
        let _ = StreamEncoding::from_u8(encoding)?;

        Ok(Self {
            x: u16::from_le_bytes([buf[0], buf[1]]),
            y: u16::from_le_bytes([buf[2], buf[3]]),
            width: u16::from_le_bytes([buf[4], buf[5]]),
            height: u16::from_le_bytes([buf[6], buf[7]]),
            encoding,
            flags: buf[9],
            reserved: u16::from_le_bytes([buf[10], buf[11]]),
            payload_len: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
        })
    }

    pub fn encoding_enum(&self) -> Result<StreamEncoding, ProtocolError> {
        StreamEncoding::from_u8(self.encoding)
    }
}

/// Fixed 12-byte little-endian `CopyRect` blit operation for scroll/window-move acceleration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CopyRectOp {
    pub src_x: u16,
    pub src_y: u16,
    pub dst_x: u16,
    pub dst_y: u16,
    pub width: u16,
    pub height: u16,
}

impl CopyRectOp {
    /// Encode this copy-rect operation into a 12-byte little-endian buffer.
    #[must_use]
    pub fn to_le_bytes(&self) -> [u8; COPY_RECT_OP_SIZE] {
        let mut out = [0u8; COPY_RECT_OP_SIZE];
        out[0..2].copy_from_slice(&self.src_x.to_le_bytes());
        out[2..4].copy_from_slice(&self.src_y.to_le_bytes());
        out[4..6].copy_from_slice(&self.dst_x.to_le_bytes());
        out[6..8].copy_from_slice(&self.dst_y.to_le_bytes());
        out[8..10].copy_from_slice(&self.width.to_le_bytes());
        out[10..12].copy_from_slice(&self.height.to_le_bytes());
        out
    }

    /// Decode a 12-byte little-endian [`CopyRectOp`].
    pub fn from_le_bytes(buf: &[u8]) -> Result<Self, ProtocolError> {
        if buf.len() < COPY_RECT_OP_SIZE {
            return Err(ProtocolError::InvalidArgument {
                field: "buffer".to_owned(),
                reason: format!(
                    "copy rect op requires {COPY_RECT_OP_SIZE} bytes, got {}",
                    buf.len()
                ),
            });
        }

        Ok(Self {
            src_x: u16::from_le_bytes([buf[0], buf[1]]),
            src_y: u16::from_le_bytes([buf[2], buf[3]]),
            dst_x: u16::from_le_bytes([buf[4], buf[5]]),
            dst_y: u16::from_le_bytes([buf[6], buf[7]]),
            width: u16::from_le_bytes([buf[8], buf[9]]),
            height: u16::from_le_bytes([buf[10], buf[11]]),
        })
    }
}

/// Compute bytewise XOR delta (`prev ^ curr`) into `out`.
///
/// Returns `false` (leaving `out` empty) when `prev` and `curr` are identical
/// (zero delta) or have mismatched lengths.
pub fn xor_tile_diff(prev: &[u8], curr: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    if prev.len() != curr.len() || prev == curr {
        return false;
    }
    out.reserve(curr.len());
    for (&p, &c) in prev.iter().zip(curr.iter()) {
        out.push(p ^ c);
    }
    true
}

/// Reconstruct a tile from `prev` and an XOR `delta` (`prev ^ delta`) into `out`.
pub fn apply_xor_tile(prev: &[u8], delta: &[u8], out: &mut Vec<u8>) -> Result<(), ProtocolError> {
    if prev.len() != delta.len() {
        return Err(ProtocolError::InvalidArgument {
            field: "delta".to_owned(),
            reason: format!(
                "xor tile length mismatch: prev={} delta={}",
                prev.len(),
                delta.len()
            ),
        });
    }
    out.clear();
    out.reserve(prev.len());
    for (&p, &d) in prev.iter().zip(delta.iter()) {
        out.push(p ^ d);
    }
    Ok(())
}

/// Zero-copy shared-memory lease descriptor for same-host (`SHM_LEASE`) streaming.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShmLeaseRef {
    pub segment_id: String,
    pub offset: u64,
    pub length: u64,
    pub fence: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixel_format: PixelFormat,
}

/// Configuration requested when opening a `StreamSeat` surface stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSeatConfig {
    pub surface_id: SurfaceId,
    pub node_id: NodeId,
    pub target_fps: u8,
    #[serde(default)]
    pub preferred_encodings: Vec<StreamEncoding>,
    pub lossless_ui_text: bool,
}

/// Active stream handle returned by `StreamSeatPort::open_stream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamHandle {
    pub stream_id: String,
    pub surface_id: SurfaceId,
    pub node_id: NodeId,
    pub encoding: StreamEncoding,
    pub pixel_format: PixelFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shm_lease: Option<ShmLeaseRef>,
}

/// Arbitration mode governing who currently owns pointer/keyboard injection on a seat.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatLeaseMode {
    OperatorOverride = 0,
    AiAutonomous = 1,
    Paused = 2,
}

impl SeatLeaseMode {
    /// Wire discriminant matching C89 `naf_seat_lease_mode_t` and TypeScript `SeatLeaseModeCode`.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a wire discriminant into a [`SeatLeaseMode`].
    pub fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            0 => Ok(Self::OperatorOverride),
            1 => Ok(Self::AiAutonomous),
            2 => Ok(Self::Paused),
            _ => Err(ProtocolError::InvalidArgument {
                field: "lease_mode".to_owned(),
                reason: format!("unknown seat lease mode discriminant {value}"),
            }),
        }
    }
}

impl TryFrom<u8> for SeatLeaseMode {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value)
    }
}

/// Input arbitration lease protecting human Operator input against AI automation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatInputLease {
    pub node_id: NodeId,
    pub surface_id: SurfaceId,
    pub mode: SeatLeaseMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    pub human_preempt_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_operator_input_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

impl SeatInputLease {
    #[must_use]
    pub fn new(node_id: NodeId, surface_id: SurfaceId, human_preempt_ms: u64) -> Self {
        Self {
            node_id,
            surface_id,
            mode: SeatLeaseMode::OperatorOverride,
            holder: None,
            human_preempt_ms,
            last_operator_input_ms: None,
            expires_at_ms: None,
        }
    }

    /// Computes remaining operator preemption window in milliseconds at `now_ms`.
    /// If clock skew causes `now_ms < last_operator_input_ms`, fails closed by
    /// returning `self.human_preempt_ms`.
    #[must_use]
    pub fn remaining_preempt_ms(&self, now_ms: u64) -> u64 {
        match self.last_operator_input_ms {
            Some(last_op) => {
                if now_ms < last_op {
                    self.human_preempt_ms
                } else {
                    self.human_preempt_ms
                        .saturating_sub(now_ms.saturating_sub(last_op))
                }
            }
            None => self.human_preempt_ms,
        }
    }

    /// Fails closed whenever `OperatorOverride` is active, the lease is `Paused`,
    /// the AI lease expired, or the `human_preempt_ms` cooldown window has not elapsed.
    pub fn request_ai_action(&self, now_ms: u64) -> AbiResult<()> {
        match self.mode {
            SeatLeaseMode::OperatorOverride | SeatLeaseMode::Paused => {
                return Err(AbiError::LeasePreempted {
                    remaining_ms: self.remaining_preempt_ms(now_ms),
                });
            }
            SeatLeaseMode::AiAutonomous => {}
        }

        if let Some(last_op) = self.last_operator_input_ms {
            if now_ms < last_op || now_ms.saturating_sub(last_op) < self.human_preempt_ms {
                return Err(AbiError::LeasePreempted {
                    remaining_ms: self.remaining_preempt_ms(now_ms),
                });
            }
        }

        if let Some(expires_at) = self.expires_at_ms
            && now_ms >= expires_at
        {
            return Err(AbiError::LeasePreempted { remaining_ms: 0 });
        }

        Ok(())
    }

    /// Attempts to grant autonomous AI input for `ttl_ms` if no human preemption
    /// window is currently active.
    pub fn acquire_ai_lease(
        &mut self,
        holder: impl Into<String>,
        now_ms: u64,
        ttl_ms: u64,
    ) -> AbiResult<()> {
        if let Some(last_op) = self.last_operator_input_ms
            && (now_ms < last_op || now_ms.saturating_sub(last_op) < self.human_preempt_ms)
        {
            return Err(AbiError::LeasePreempted {
                remaining_ms: self.remaining_preempt_ms(now_ms),
            });
        }

        self.mode = SeatLeaseMode::AiAutonomous;
        self.holder = Some(holder.into());
        self.expires_at_ms = Some(now_ms.saturating_add(ttl_ms));
        Ok(())
    }

    /// Immediately revokes any AI lease upon human mouse/keyboard activity.
    pub fn preempt_by_operator(&mut self, now_ms: u64) {
        self.mode = SeatLeaseMode::OperatorOverride;
        self.holder = None;
        self.last_operator_input_ms = Some(now_ms);
        self.expires_at_ms = None;
    }
}

/// Port for opening differential/GPU streams and arbitrating seat input leases (`surface.*`).
pub trait StreamSeatPort: Send + Sync {
    fn open_stream(&self, config: StreamSeatConfig) -> AbiResult<StreamHandle>;
    fn close_stream(&self, stream_id: &str) -> AbiResult<()>;
    fn acquire_input_lease(
        &self,
        node_id: &NodeId,
        surface_id: &SurfaceId,
        holder: &str,
        ttl_ms: u64,
    ) -> AbiResult<SeatInputLease>;
    fn preempt_by_operator(
        &self,
        node_id: &NodeId,
        surface_id: &SurfaceId,
    ) -> AbiResult<SeatInputLease>;
}
