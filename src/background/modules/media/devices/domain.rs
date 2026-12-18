use std::path::PathBuf;

use serde::Serialize;
use windows::Win32::Media::Audio::{
    Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback},
    IAudioSessionControl2, IAudioSessionEvents, IAudioSessionManager2, IAudioSessionNotification,
    ISimpleAudioVolume,
};
use windows_core::Interface;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDeviceSession {
    #[serde(skip)]
    pub controls: IAudioSessionControl2,
    #[serde(skip)]
    pub events_callback: IAudioSessionEvents,
    // ---
    pub id: String,
    pub instance_id: String,
    pub app_id: String,
    pub process_id: u32,
    pub name: String,
    pub icon_path: Option<PathBuf>,
    pub is_system: bool,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaDeviceType {
    Input,
    Output,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDevice {
    #[serde(skip)]
    pub volume_endpoint: IAudioEndpointVolume,
    #[serde(skip)]
    pub volume_callback: IAudioEndpointVolumeCallback,
    #[serde(skip)]
    pub session_manager: Option<IAudioSessionManager2>,
    #[serde(skip)]
    pub session_created_callback: Option<IAudioSessionNotification>,
    // ---
    pub id: String,
    pub name: String,
    pub r#type: MediaDeviceType,
    pub is_default_multimedia: bool,
    pub is_default_communications: bool,
    pub sessions: Vec<MediaDeviceSession>,
    pub volume: f32,
    pub muted: bool,
    // Windows Core Audio identity + NAI logical classification.
    pub form_factor: Option<u32>,
    pub manufacturer: Option<String>,
    pub interface_friendly_name: Option<String>,
    pub enumerator: Option<String>,
    pub device_desc: Option<String>,
    pub logical_kind: String,
    pub family: Option<String>,
    pub family_label: String,
    pub classification_confidence: u8,
    pub classification_evidence: Vec<String>,
}

impl MediaDevice {
    /// Volume controls of every session of the app owning the session `session_id`
    /// (its `instance_id`, or its `id` for callers that still send it).
    pub fn app_volumes(&self, session_id: &str) -> Vec<ISimpleAudioVolume> {
        let Some(target) = self
            .sessions
            .iter()
            .find(|s| s.instance_id == session_id)
            .or_else(|| self.sessions.iter().find(|s| s.id == session_id))
        else {
            return Vec::new();
        };
        self.sessions
            .iter()
            .filter(|s| s.app_id == target.app_id)
            .filter_map(|s| s.controls.cast().ok())
            .collect()
    }

    pub fn session_mut(&mut self, instance_id: &str) -> Option<&mut MediaDeviceSession> {
        self.sessions
            .iter_mut()
            .find(|s| s.instance_id == instance_id)
    }

    pub fn remove_session(&mut self, instance_id: &str) {
        for session in std::mem::take(&mut self.sessions) {
            if session.instance_id == instance_id {
                session.release();
                continue;
            }
            self.sessions.push(session);
        }
    }

    pub fn release(&self) {
        unsafe {
            use crate::error::ResultLogExt;
            self.volume_endpoint
                .UnregisterControlChangeNotify(&self.volume_callback)
                .log_error();
            if let (Some(sm), Some(cb)) = (&self.session_manager, &self.session_created_callback) {
                sm.UnregisterSessionNotification(cb).log_error();
            }
        };
    }
}

impl MediaDeviceSession {
    pub fn to_core(&self) -> seelen_core::system_state::MediaDeviceSession {
        seelen_core::system_state::MediaDeviceSession {
            id: self.id.clone(),
            instance_id: self.instance_id.clone(),
            app_id: self.app_id.clone(),
            process_id: self.process_id,
            name: self.name.clone(),
            icon_path: self.icon_path.clone(),
            is_system: self.is_system,
            volume: self.volume,
            muted: self.muted,
        }
    }

    pub fn release(self) {
        unsafe {
            use crate::error::ResultLogExt;
            self.controls
                .UnregisterAudioSessionNotification(&self.events_callback)
                .log_error();
        }
    }
}
