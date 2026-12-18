//! Cross-platform `NAF/1` binary `StreamSeat` transport (`NafStreamHub`).
//!
//! Streams `[u32 LE packet_len | 32-byte StreamFrameHeader ('NSTM') | raw dirty-rect/pixel bytes]`
//! packets over a loopback TCP listener (`TcpListener::bind("127.0.0.1:0")`) backed
//! by a bounded per-stream ring buffer. Zero JSON-RPC or Base64 encoding for pixels.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use nai_desk_abi::stream::{
    STREAM_FRAME_HEADER_SIZE, STREAM_FRAME_MAGIC, STREAM_FRAME_VERSION, StreamEncoding,
    StreamFrameHeader, StreamSeatConfig,
};
use parking_lot::Mutex;

use crate::error::Result;

use super::ports::{StreamBinaryChannelPort, StreamChannelEndpoint};

const MAX_ACTIVE_CHANNELS: usize = 64;
const MAX_RING_FRAMES: usize = 16;
const MAX_FRAME_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_millis(500);

struct BinaryChannelState {
    endpoint: StreamChannelEndpoint,
    ring: VecDeque<(StreamFrameHeader, Vec<u8>)>,
    clients: Vec<TcpStream>,
    closed: Arc<AtomicBool>,
}

impl BinaryChannelState {
    fn encode_packet(header: &StreamFrameHeader, tiles_payload: &[u8]) -> Vec<u8> {
        let body_len = STREAM_FRAME_HEADER_SIZE + tiles_payload.len();
        let mut packet = Vec::with_capacity(4 + body_len);
        packet.extend_from_slice(&(body_len as u32).to_le_bytes());
        packet.extend_from_slice(&header.to_le_bytes());
        packet.extend_from_slice(tiles_payload);
        packet
    }

    fn shutdown(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.clients.clear();
        self.ring.clear();
        // Wake the blocking TcpListener::accept() cleanly without polling.
        let _ = TcpStream::connect(&self.endpoint.addr);
    }
}

/// Process-wide cross-platform `NAF/1` binary `StreamSeat` hub.
pub struct NafStreamHub {
    channels: Mutex<HashMap<String, Arc<Mutex<BinaryChannelState>>>>,
}

impl Default for NafStreamHub {
    fn default() -> Self {
        Self::new()
    }
}

impl NafStreamHub {
    #[must_use]
    pub fn instance() -> &'static Self {
        static HUB: LazyLock<NafStreamHub> = LazyLock::new(NafStreamHub::new);
        &HUB
    }

    #[must_use]
    pub fn new() -> Self {
        Self {
            channels: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn active_channel_count(&self) -> usize {
        self.channels.lock().len()
    }

    fn spawn_accept_loop(
        listener: TcpListener,
        channel: Arc<Mutex<BinaryChannelState>>,
        closed: Arc<AtomicBool>,
    ) {
        let _ = std::thread::Builder::new()
            .name("naf-stream-accept".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if closed.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = incoming else {
                        if closed.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    };
                    if closed.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT));

                    let backlog: Vec<Vec<u8>> = {
                        let mut guard = channel.lock();
                        if guard.closed.load(Ordering::Acquire) {
                            break;
                        }
                        let packets = guard
                            .ring
                            .iter()
                            .map(|(hdr, payload)| BinaryChannelState::encode_packet(hdr, payload))
                            .collect();
                        if let Ok(cloned) = stream.try_clone() {
                            guard.clients.push(cloned);
                        }
                        packets
                    };

                    for pkt in backlog {
                        if stream.write_all(&pkt).is_err() {
                            break;
                        }
                    }
                    let _ = stream.flush();
                }
            });
    }
}

impl StreamBinaryChannelPort for NafStreamHub {
    fn open_binary_channel(&self, config: &StreamSeatConfig) -> Result<StreamChannelEndpoint> {
        if config.surface_id.as_str().trim().is_empty() {
            return Err("surface_id cannot be empty".into());
        }

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?.to_string();
        let stream_id = format!("nstm-{}", uuid::Uuid::new_v4());
        let shm_segment = config
            .preferred_encodings
            .contains(&StreamEncoding::ShmLease)
            .then(|| format!("nai-shm-{}", config.surface_id.as_str()));

        let endpoint = StreamChannelEndpoint {
            stream_id: stream_id.clone(),
            transport: "naf1-tcp".to_owned(),
            addr,
            shm_segment,
        };

        let closed = Arc::new(AtomicBool::new(false));
        let channel = Arc::new(Mutex::new(BinaryChannelState {
            endpoint: endpoint.clone(),
            ring: VecDeque::with_capacity(MAX_RING_FRAMES),
            clients: Vec::new(),
            closed: Arc::clone(&closed),
        }));

        {
            let mut channels = self.channels.lock();
            if channels.len() >= MAX_ACTIVE_CHANNELS
                && let Some(evict_id) = channels.keys().next().cloned()
                && let Some(old) = channels.remove(&evict_id)
            {
                old.lock().shutdown();
            }
            channels.insert(stream_id, Arc::clone(&channel));
        }

        Self::spawn_accept_loop(listener, channel, closed);
        Ok(endpoint)
    }

    fn push_binary_frame(
        &self,
        stream_id: &str,
        header: &StreamFrameHeader,
        tiles_payload: &[u8],
    ) -> Result<()> {
        if header.magic != STREAM_FRAME_MAGIC {
            return Err(format!(
                "invalid StreamFrameHeader magic 0x{:08X}; expected 0x{:08X}",
                header.magic, STREAM_FRAME_MAGIC
            )
            .into());
        }
        if header.version != STREAM_FRAME_VERSION {
            return Err(format!(
                "unsupported StreamFrameHeader version {}; expected {}",
                header.version, STREAM_FRAME_VERSION
            )
            .into());
        }
        if tiles_payload.len() > MAX_FRAME_PAYLOAD_BYTES {
            return Err("binary frame payload exceeds 32 MiB limit".into());
        }
        let _ = StreamFrameHeader::from_le_bytes(&header.to_le_bytes())
            .map_err(|e| e.to_string())?;

        let channel = self
            .channels
            .lock()
            .get(stream_id.trim())
            .cloned()
            .ok_or_else(|| format!("binary stream channel not found: {stream_id}"))?;

        let packet = BinaryChannelState::encode_packet(header, tiles_payload);
        let clients: Vec<TcpStream> = {
            let mut guard = channel.lock();
            if guard.closed.load(Ordering::Acquire) {
                return Err(format!("binary stream channel closed: {stream_id}").into());
            }
            if guard.ring.len() >= MAX_RING_FRAMES {
                guard.ring.pop_front();
            }
            guard.ring.push_back((*header, tiles_payload.to_vec()));

            let mut cloned = Vec::with_capacity(guard.clients.len());
            guard.clients.retain(|c| {
                if let Ok(copy) = c.try_clone() {
                    cloned.push(copy);
                    true
                } else {
                    false
                }
            });
            cloned
        };

        for mut client in clients {
            let _ = client.write_all(&packet).and_then(|_| client.flush());
        }
        Ok(())
    }

    fn pop_binary_frame(&self, stream_id: &str) -> Result<Option<(StreamFrameHeader, Vec<u8>)>> {
        let channel = self
            .channels
            .lock()
            .get(stream_id.trim())
            .cloned()
            .ok_or_else(|| format!("binary stream channel not found: {stream_id}"))?;
        let mut guard = channel.lock();
        Ok(guard.ring.pop_front())
    }

    fn close_binary_channel(&self, stream_id: &str) -> Result<()> {
        let trimmed = stream_id.trim();
        if trimmed.is_empty() {
            return Err("stream_id cannot be empty".into());
        }
        if let Some(channel) = self.channels.lock().remove(trimmed) {
            channel.lock().shutdown();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nai_desk_abi::desk::SurfaceId;
    use nai_desk_abi::node::NodeId;
    use nai_desk_abi::stream::PixelFormat;
    use std::io::Read;

    #[test]
    fn opens_tcp_endpoint_streams_binary_nstm_packets_and_pops_ring_buffer() {
        let hub = NafStreamHub::new();
        let endpoint = hub
            .open_binary_channel(&StreamSeatConfig {
                surface_id: SurfaceId::new("hwnd-42"),
                node_id: NodeId::local(),
                target_fps: 60,
                preferred_encodings: vec![StreamEncoding::XorLz4, StreamEncoding::ShmLease],
                lossless_ui_text: true,
            })
            .expect("open_binary_channel");

        assert_eq!(endpoint.transport, "naf1-tcp");
        assert!(endpoint.addr.starts_with("127.0.0.1:"));
        assert_eq!(endpoint.shm_segment.as_deref(), Some("nai-shm-hwnd-42"));

        let mut client = TcpStream::connect(&endpoint.addr).expect("connect to naf1-tcp endpoint");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set_read_timeout");
        // Allow acceptor thread to register client before pushing frame.
        std::thread::sleep(Duration::from_millis(30));

        let header = StreamFrameHeader::new(
            PixelFormat::Bgra32,
            StreamEncoding::XorLz4,
            0xABCD_1234_5678_90EF,
            7,
            1280,
            720,
            5120,
            1,
        );
        let payload = vec![0xDE, 0xAD, 0xBE, 0xEF, 0x42];
        hub.push_binary_frame(&endpoint.stream_id, &header, &payload)
            .expect("push_binary_frame");

        let mut len_buf = [0u8; 4];
        client.read_exact(&mut len_buf).expect("read packet len");
        let pkt_len = u32::from_le_bytes(len_buf) as usize;
        assert_eq!(pkt_len, STREAM_FRAME_HEADER_SIZE + payload.len());

        let mut pkt_buf = vec![0u8; pkt_len];
        client.read_exact(&mut pkt_buf).expect("read packet body");
        let decoded_hdr =
            StreamFrameHeader::from_le_bytes(&pkt_buf[..STREAM_FRAME_HEADER_SIZE]).expect("decode");
        assert_eq!(decoded_hdr, header);
        assert_eq!(&pkt_buf[STREAM_FRAME_HEADER_SIZE..], payload.as_slice());

        let popped = hub
            .pop_binary_frame(&endpoint.stream_id)
            .expect("pop_binary_frame")
            .expect("frame present in ring");
        assert_eq!(popped.0, header);
        assert_eq!(popped.1, payload);

        hub.close_binary_channel(&endpoint.stream_id)
            .expect("close_binary_channel");
        assert_eq!(hub.active_channel_count(), 0);
    }
}
