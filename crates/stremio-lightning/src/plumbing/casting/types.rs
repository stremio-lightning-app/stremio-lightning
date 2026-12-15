//! Plain domain types and [`CastBackend`] trait for native casting (ADR 0008).

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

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

/// Snapshot of discovery and Cast Session state projected onto `CastUi`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CastState {
    pub scanning: bool,
    pub connecting_device_id: Option<String>,
    pub connected_device: Option<CastDevice>,
    pub devices: Vec<CastDevice>,
    pub error: Option<String>,
}

/// Asynchronous events pushed by a [`CastBackend`] into [`super::CastService`].
#[derive(Clone, Debug, PartialEq, Eq)]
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
}
