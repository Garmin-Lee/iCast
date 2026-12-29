// SPDX-License-Identifier: GPL-3.0-only
//! Line-delimited JSON-RPC protocol shared between the headless `icast-core`
//! engine, CLI clients, and the Tauri desktop shell.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_RECEIVER_NAME: &str = "iCast";
pub const DEFAULT_UPDATE_REPO: &str = "Garmin-Lee/iCast";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionMode {
    Usb,
    Airplay,
}

impl Default for ConnectionMode {
    fn default() -> Self {
        Self::Usb
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AirPlayProfile {
    #[serde(rename = "maximum")]
    Maximum,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "720p")]
    P720,
}

impl Default for AirPlayProfile {
    fn default() -> Self {
        Self::Maximum
    }
}

impl AirPlayProfile {
    pub fn capabilities(self) -> (u32, u32, u32) {
        match self {
            Self::Maximum => (5120, 2880, 60),
            Self::P1080 => (1920, 1080, 60),
            Self::P720 => (1280, 720, 30),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub volume: f64,
    pub mute: bool,
    pub decoder: u32,
    pub mode: ConnectionMode,
    pub receiver_name: String,
    pub profile: AirPlayProfile,
    pub compatibility_mode: bool,
    pub auto_update: bool,
    pub update_repo: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            volume: 65.0,
            mute: false,
            decoder: 1,
            mode: ConnectionMode::Usb,
            receiver_name: DEFAULT_RECEIVER_NAME.to_string(),
            profile: AirPlayProfile::Maximum,
            compatibility_mode: false,
            auto_update: true,
            update_repo: DEFAULT_UPDATE_REPO.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloResult {
    pub version: String,
    pub api: u32,
    pub pid: u32,
    pub default_output: Option<String>,
    pub settings: AppSettings,
    pub update: UpdateStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSummary {
    pub udid: String,
    pub name: String,
    pub model: String,
    pub model_name: String,
    pub ios: String,
    pub paired: bool,
    #[serde(default)]
    pub wireless: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicesEvent {
    pub list: Vec<DeviceSummary>,
    pub selected: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KernelStateEvent {
    pub phase: String,
    pub message: String,
    pub driver: String,
    pub busy: bool,
    pub streaming: bool,
    pub mode: ConnectionMode,
    #[serde(default)]
    pub active_wireless: bool,
    pub receiver: bool,
    pub ready: bool,
    #[serde(default)]
    pub receiver_error: Option<String>,
    pub needs_support: bool,
    pub receiver_name: String,
    pub profile: AirPlayProfile,
    #[serde(default)]
    pub compatibility_mode: bool,
    #[serde(default)]
    pub media_active: bool,
    #[serde(default)]
    pub media_label: Option<String>,
    pub recovering: bool,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_select: bool,
    pub selected: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCastEvent {
    pub action: String,
    pub command_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub volume: f64,
    #[serde(default)]
    pub mute_specified: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamStatsEvent {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub decode_ms: f64,
    pub decoder: String,
    pub frames: u64,
    pub native: bool,
    pub audio: String,
    pub output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastEvent {
    pub level: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStage {
    Idle,
    Unconfigured,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Ready,
    Deferred,
    Error,
}

impl Default for UpdateStage {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub stage: UpdateStage,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub apply_on_restart: bool,
    pub repo: String,
    pub message: Option<String>,
}

impl UpdateStatus {
    pub fn idle(current_version: impl Into<String>, repo: impl Into<String>) -> Self {
        let repo = repo.into();
        let stage = if repo.trim().is_empty() {
            UpdateStage::Unconfigured
        } else {
            UpdateStage::Idle
        };
        Self {
            stage,
            current_version: current_version.into(),
            latest_version: None,
            release_url: None,
            release_notes: None,
            downloaded_bytes: 0,
            total_bytes: 0,
            apply_on_restart: false,
            repo,
            message: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: i32,
    pub visible: bool,
}

/// Incoming JSON-RPC request over stdio.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    #[serde(default)]
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// Outgoing JSON-RPC response or asynchronous event over stdio.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcMessage {
    Response {
        id: u64,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event {
        event: String,
        data: Value,
    },
}

impl RpcMessage {
    pub fn ok(id: u64, result: Value) -> Self {
        Self::Response {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self::Response {
            id,
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }

    pub fn event(name: impl Into<String>, data: Value) -> Self {
        Self::Event {
            event: name.into(),
            data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_preserves_defaults() {
        let json = serde_json::to_string(&AppSettings::default()).unwrap();
        let parsed: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.receiver_name, "iCast");
        assert_eq!(parsed.mode, ConnectionMode::Usb);
        assert_eq!(parsed.profile, AirPlayProfile::Maximum);
        assert!(parsed.auto_update);
    }

    #[test]
    fn rpc_messages_serialize_compactly() {
        let ok = serde_json::to_string(&RpcMessage::ok(7, serde_json::json!(true))).unwrap();
        assert_eq!(ok, r#"{"id":7,"ok":true,"result":true}"#);

        let evt = serde_json::to_string(&RpcMessage::event(
            "toast",
            serde_json::json!({"level":"info","text":"ready"}),
        ))
        .unwrap();
        assert!(evt.contains(r#""event":"toast""#));
    }

    #[test]
    fn profile_capabilities_match_native_core() {
        assert_eq!(AirPlayProfile::Maximum.capabilities(), (5120, 2880, 60));
        assert_eq!(AirPlayProfile::P1080.capabilities(), (1920, 1080, 60));
        assert_eq!(AirPlayProfile::P720.capabilities(), (1280, 720, 30));
    }
}
