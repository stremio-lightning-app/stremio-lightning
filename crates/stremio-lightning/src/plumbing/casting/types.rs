//! Plain domain types and [`CastBackend`] trait for native casting (ADR 0008).

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use super::subtitles::{CastSubtitleStyle, CastSubtitleTrack};
use super::transcode::StreamMetadata;

/// Google's Default Media Receiver application ID.
pub const DEFAULT_RECEIVER_APP_ID: &str = "CC1AD845";

/// How long discovered Cast Devices stay warm after discovery pauses.
pub const WARM_CACHE_TTL: Duration = Duration::from_secs(30);

/// Protocol spoken by a discovered Cast Device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastProtocol {
    Chromecast,
    Dlna,
}

impl CastProtocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Chromecast => "Chromecast",
            Self::Dlna => "DLNA",
        }
    }
}

/// A discovered Chromecast or DLNA renderer on the local network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastDevice {
    pub id: String,
    pub name: String,
    pub model: String,
    pub host: IpAddr,
    pub port: u16,
    pub protocol: CastProtocol,
}

/// Media item handed to a [`CastBackend`] for remote playback.
#[derive(Clone, Debug, PartialEq)]
pub struct CastLoadRequest {
    pub url: String,
    pub title: String,
    pub poster_url: Option<String>,
    pub content_type: String,
    pub start_time: f64,
    pub metadata: StreamMetadata,
    pub server_base_url: Option<String>,
    pub subtitle: Option<CastSubtitleTrack>,
}

/// Remote media player state reported by the Cast Device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CastPlaybackState {
    #[default]
    Idle,
    Buffering,
    Playing,
    Paused,
}

/// Live playback and volume telemetry reported by the Cast Device.
#[derive(Clone, Debug, PartialEq)]
pub struct CastMediaStatus {
    pub loaded: bool,
    pub state: CastPlaybackState,
    pub time: f64,
    pub duration: f64,
    pub volume: f64,
    pub muted: bool,
    pub ended: bool,
}

impl Default for CastMediaStatus {
    fn default() -> Self {
        Self {
            loaded: false,
            state: CastPlaybackState::Idle,
            time: 0.0,
            duration: 0.0,
            volume: 100.0,
            muted: false,
            ended: false,
        }
    }
}

/// Snapshot of discovery, Cast Session, and remote playback state projected onto UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CastState {
    pub scanning: bool,
    pub connecting_device_id: Option<String>,
    pub connected_device: Option<CastDevice>,
    pub devices: Vec<CastDevice>,
    pub playback: CastMediaStatus,
    pub error: Option<String>,
}

/// Asynchronous events pushed by a [`CastBackend`] into [`super::CastService`].
#[derive(Clone, Debug, PartialEq)]
pub enum CastEvent {
    DeviceFound(CastDevice),
    DeviceLost(String),
    Connected {
        device_id: String,
    },
    Disconnected {
        device_id: String,
        reason: Option<String>,
    },
    MediaStatus(CastMediaStatus),
    VolumeChanged {
        volume: f64,
        muted: bool,
    },
    LoadFailed {
        reason: String,
    },
    Error(String),
}

/// Callback invoked by a [`CastBackend`] whenever discovery or session state changes.
pub type EventSink = Arc<dyn Fn(CastEvent) + Send + Sync>;

/// Callback invoked by [`super::CastService`] whenever [`CastState`] changes.
pub type StateListener = Arc<dyn Fn(CastState) + Send + Sync>;

/// Single testing seam for casting backends (Chromecast in Phase 1, DLNA in Phase 2, Fake in tests).
pub trait CastBackend: Send + Sync + 'static {
    fn set_event_sink(&self, sink: EventSink);
    fn start_discovery(&self) -> Result<(), String>;
    fn stop_discovery(&self);
    fn connect(&self, device: &CastDevice, app_id: &str) -> Result<(), String>;
    fn disconnect(&self) -> Result<(), String>;
    fn load(&self, req: CastLoadRequest) -> Result<(), String>;
    fn play(&self) -> Result<(), String>;
    fn pause(&self) -> Result<(), String>;
    fn seek(&self, seconds: f64) -> Result<(), String>;
    fn stop_media(&self) -> Result<(), String>;
    fn set_volume(&self, level_0_to_100: f64) -> Result<(), String>;
    fn set_muted(&self, muted: bool) -> Result<(), String>;
    fn set_active_tracks(
        &self,
        active_track_ids: Vec<i64>,
        style: Option<CastSubtitleStyle>,
    ) -> Result<(), String>;
}
