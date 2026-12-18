use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MediaPlayerOwner {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MediaPlayerTimeline {
    /// The starting timestamp in nanoseconds (aparently it's always 0)
    pub start: i64,
    /// The total duration of the media item in nanoseconds
    pub end: i64,
    /// Current playback position in nanoseconds
    pub position: i64,
    /// The earliest timestamp at which the current media item can currently seek to. (in nanoseconds)
    pub min_seek: i64,
    /// The furthest timestamp at which the content can currently seek to. (in nanoseconds)
    pub max_seek: i64,
    pub last_updated_time: i64,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MediaPlayer {
    pub umid: String,
    pub title: String,
    pub author: String,
    pub thumbnail: Option<PathBuf>,
    pub owner: MediaPlayerOwner,
    pub timeline: MediaPlayerTimeline,
    pub playing: bool,
    pub default: bool,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MediaDeviceSession {
    pub id: String,
    pub instance_id: String,
    #[serde(default)]
    pub app_id: String,
    pub process_id: u32,
    pub name: String,
    pub icon_path: Option<PathBuf>,
    pub is_system: bool,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum MediaDeviceType {
    Input,
    Output,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MediaDevice {
    pub id: String,
    pub name: String,
    pub r#type: MediaDeviceType,
    pub is_default_multimedia: bool,
    pub is_default_communications: bool,
    pub sessions: Vec<MediaDeviceSession>,
    pub volume: f32,
    pub muted: bool,
    /// Windows Core Audio endpoint form factor (`EndpointFormFactor` value).
    pub form_factor: Option<u32>,
    /// Device manufacturer reported by the property store, when available.
    pub manufacturer: Option<String>,
    /// Interface friendly name (e.g. "Speakers (Realtek(R) Audio)").
    pub interface_friendly_name: Option<String>,
    /// Device enumerator name (HDAUDIO, USBAUDIO, BTHENUM, ...).
    pub enumerator: Option<String>,
    /// Device description from the property store.
    pub device_desc: Option<String>,
    /// NAI logical device kind: tv-display / headset / speakers / microphone /
    /// onboard-audio / pro-audio / virtual-router / vr / digital / unknown.
    pub logical_kind: String,
    /// Stable family key used to group physical/logical device families
    /// (realtek, rme, voicemeeter, oculus, plantronics, ...).
    pub family: Option<String>,
    /// Human-readable family label.
    pub family_label: String,
    /// Classification confidence (0-100).
    pub classification_confidence: u8,
    /// Evidence strings backing the classification (never display-name only).
    pub classification_evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AudioWaveform {
    /// Mono PCM samples from the ring buffer (2048 values), each in [-1.0, 1.0].
    pub samples: Vec<f32>,
    /// FFT magnitude bins (128 values) in dBFS. Typical range: [-120.0, 0.0].
    pub frequencies: Vec<f32>,
}

// ============================================================================
// Media Audio: Premium Hardware Showcase + Native Audio Control Plane
// ============================================================================
//
// Typed domain model crossing the Rust → TS boundary for the NAI Media/Audio
// tab. Everything is serde- and ts-rs-friendly (camelCase renames). These
// types describe hardware identity, endpoint capabilities and control-plane
// receipts — never fabricated measurements.

/// Verified physical hardware identity (not a UI family label).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AudioHardwareProfile {
    /// Stable physical identity (PnP/Bluetooth/container id).
    pub hardware_id: String,
    /// Vendor family key: jbl | rme | realtek | poly | nvidia | other.
    pub vendor: String,
    /// Verified exact model, when the fingerprint is confirmed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_model: Option<String>,
    /// 0–100 identity confidence.
    pub identity_confidence: u8,
    /// Provenance evidence strings (`{source}: {detail}`).
    pub evidence: Vec<String>,
    /// Child endpoints associated with this physical device.
    pub endpoints: Vec<AudioHardwareEndpoint>,
    /// Connection state (active | paired | offline | last-seen).
    pub connection: String,
    /// Wall-clock ms of last observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<u64>,
    /// Bundled hero asset id (e.g. `jbl-xtreme-4`). None = no approved art.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_asset_id: Option<String>,
    /// Absolute filesystem path to the bundled hero art (served via Tauri's
    /// `convertFileSrc`). Present only when a verified asset is available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_asset_path: Option<String>,
    /// Flags combining per-endpoint role state.
    pub flags: AudioHardwareFlags,
    /// Capabilities resolved against this specific device (never invented).
    pub capabilities: Vec<AudioCapability>,
}

/// One child endpoint of a physical audio hardware device.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AudioHardwareEndpoint {
    pub id: String,
    pub flow: String,
    pub state: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    pub is_default_multimedia: bool,
    pub is_default_communications: bool,
}

/// Role flags summed across the hardware's endpoints.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AudioHardwareFlags {
    pub pinned: bool,
    pub default_render: bool,
    pub default_capture: bool,
}

/// One platform capability probed against the actual endpoint / device.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AudioCapability {
    pub id: String,
    pub label: String,
    /// on | off | unavailable | unknown | read-only.
    pub state: String,
    pub supported: bool,
    pub writable: bool,
    /// windows | realtek | rme | third-party.
    pub provider: String,
    pub evidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Read-only probe of one endpoint's system-effect / FX policy.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct EndpointProcessingSnapshot {
    pub endpoint_id: String,
    /// OS-level "audio enhancements" policy as read from the property store.
    pub enhancements_enabled: bool,
    /// Provenance of `enhancements_enabled` (read from OS or derived).
    pub enhancements_evidence: String,
    /// Per-effect states when the stream interface exposes them.
    pub effects: Vec<AudioEffectEntry>,
    pub revision: String,
}

/// One per-effect capability/state read from `IAudioEffectsManager`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct AudioEffectEntry {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub can_set_state: bool,
    pub evidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Snapshot of the endpoint's spatial sound selection, configuration, presets, and parameters.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct SpatialFormatsSnapshot {
    pub endpoint_id: String,
    pub current: String,
    pub available: Vec<SpatialFormat>,
    /// True only when the read path is verified against the OS on this build.
    pub verified: bool,
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration: Option<SpatialConfiguration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presets: Option<Vec<SpatialPreset>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<SpatialParameters>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_receipt: Option<OperationReceipt>,
}

/// One spatial sound format exposed by the OS for an endpoint.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct SpatialFormat {
    pub id: String,
    pub name: String,
    /// Whether the format requires a separate entitlement/license.
    pub requires_entitlement: bool,
    /// Whether the format can be switched directly via Windows Spatial API.
    pub activatable: bool,
    /// Control plane managing this format: `"spatial-api"` | `"oem-apo"`.
    pub managed_by: String,
    /// Explanation when not directly activatable via Windows Spatial API.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Realtek OEM DTS APO4x + `FxProperties` inspection result for one endpoint.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct DtsApoInfo {
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_guid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operating_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_type: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub available_modes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stereo_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub i3da_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tbhdx_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geq_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fx_support_app_launcher: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fx_clsid_hints: Vec<String>,
}

/// Hardware & OS spatial audio capability configuration.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct SpatialConfiguration {
    pub endpoint_aqs_id: String,
    pub spatial_supported: bool,
    pub max_dynamic_objects: u32,
    pub offload_capable: bool,
    pub supported_object_formats: Vec<String>,
    pub static_object_mask: String,
    pub stream_effects: Vec<AudioEffectEntry>,
    pub entitlements: Vec<SpatialVendorEntitlement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dts_apo: Option<DtsApoInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dts_apo_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dts_apo_speaker_type: Option<String>,
}

/// Installed spatial sound vendor application / entitlement status.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct SpatialVendorEntitlement {
    pub vendor: String,
    pub app_name: String,
    pub installed: bool,
    pub spatial_api_entitled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_user_model_id: Option<String>,
    pub launchable: bool,
}

/// Persisted per-endpoint spatial sound parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct SpatialParameters {
    pub active_preset: String,
    pub virtualization_mode: String,
    pub dynamic_range_mode: String,
    pub dialogue_clarity_db: f32,
    pub bass_boost_db: f32,
    pub surround_gain_db: f32,
    pub loudness_equalization: bool,
    pub channel_layout: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dts_apo_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dts_apo_speaker_type: Option<String>,
}

/// Context-aware spatial sound preset for an active or available engine.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct SpatialPreset {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub format_id: String,
    pub description: String,
    pub parameters: SpatialParameters,
}

/// Vendor application (Realtek Audio Console, RME TotalMix, …) detection result.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VendorAppInfo {
    pub vendor: String,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_user_model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub evidence: String,
}

/// RME TotalMix OSC adapter status.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RmeOscStatus {
    pub hardware_id: String,
    /// disconnected | connected | unknown.
    pub link: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totalmix_running: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incoming_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outgoing_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_status_ms: Option<u64>,
    /// True only when we have received an actual OSC status reply.
    pub live: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One operation request against the RME TotalMix OSC surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RmeCommand {
    pub kind: String,
    /// Source/destination index as named by the OSC mapping.
    pub bank: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f32>,
}

/// Structured receipt for every audio control operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct OperationReceipt {
    pub operation_id: String,
    pub endpoint_id: String,
    pub requested: String,
    pub observed: String,
    pub success: bool,
    pub provider: String,
    /// Wall-clock ms.
    pub time_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What was rolled back / restored, when applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollback: Option<String>,
}

/// Topmost visible media player window bounds + target monitor work area for overlay positioning.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct MediaPlayerOverlayState {
    pub visible: bool,
    pub source: Option<String>,
    pub bounds: Option<crate::Rect>,
    pub work_area: Option<crate::Rect>,
}
