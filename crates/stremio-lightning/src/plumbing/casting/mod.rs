//! Native casting plumbing (ADR 0008): protocol-agnostic `CastBackend` seam, on-demand
//! discovery with a short warm cache, and `CastService` session coordination.

pub mod chromecast;
mod chromecast_session;
mod chromecast_tls;
pub mod composite;
pub mod dlna;
mod dlna_session;
pub mod dlna_xml;
pub mod fake;
pub mod lan;
mod playback;
mod probe;
pub mod subtitles;
mod tracks;
pub mod transcode;
pub mod types;
pub mod wire;
pub mod wire_media;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use playback::ActiveLoad;
use transcode::{HttpStreamProber, StreamProber};

pub use subtitles::{CastSubtitleChoice, CastSubtitleStyle, CastSubtitleTrack};
pub use transcode::StreamMetadata;
pub use types::{
    CastBackend, CastDevice, CastEvent, CastLoadRequest, CastMediaStatus, CastPlaybackState,
    CastProtocol, CastState, EventSink, StateListener, DEFAULT_RECEIVER_APP_ID, WARM_CACHE_TTL,
};

pub(super) struct Inner {
    pub(super) scanning: bool,
    discovery_leases: usize,
    last_scan_stopped: Option<Instant>,
    pub(super) devices: BTreeMap<String, CastDevice>,
    pub(super) connecting_device_id: Option<String>,
    pub(super) connected_device: Option<CastDevice>,
    pub(super) playback: CastMediaStatus,
    pub(super) active_load: Option<ActiveLoad>,
    pub(super) load_seq: u64,
    pub(super) error: Option<String>,
    listener: Option<StateListener>,
}

impl Inner {
    fn new() -> Self {
        Self {
            scanning: false,
            discovery_leases: 0,
            last_scan_stopped: None,
            devices: BTreeMap::new(),
            connecting_device_id: None,
            connected_device: None,
            playback: CastMediaStatus::default(),
            active_load: None,
            load_seq: 0,
            error: None,
            listener: None,
        }
    }

    pub(super) fn snapshot(&self) -> CastState {
        let mut devices: Vec<CastDevice> = self.devices.values().cloned().collect();
        devices.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        CastState {
            scanning: self.scanning,
            connecting_device_id: self.connecting_device_id.clone(),
            connected_device: self.connected_device.clone(),
            devices,
            playback: self.playback.clone(),
            error: self.error.clone(),
        }
    }
}

/// Slint-free casting coordinator owning on-demand discovery leases and Cast Session state.
pub struct CastService {
    pub(super) backend: Arc<dyn CastBackend>,
    pub(super) prober: Arc<dyn StreamProber>,
    pub(super) inner: Arc<Mutex<Inner>>,
    warm_ttl: Duration,
}

impl CastService {
    pub fn new(backend: Arc<dyn CastBackend>) -> Arc<Self> {
        Self::with_warm_ttl(backend, WARM_CACHE_TTL)
    }

    pub fn with_warm_ttl(backend: Arc<dyn CastBackend>, warm_ttl: Duration) -> Arc<Self> {
        Self::with_prober(backend, Arc::new(HttpStreamProber), warm_ttl)
    }

    pub fn with_prober(
        backend: Arc<dyn CastBackend>,
        prober: Arc<dyn StreamProber>,
        warm_ttl: Duration,
    ) -> Arc<Self> {
        let inner = Arc::new(Mutex::new(Inner::new()));
        let service = Arc::new(Self {
            backend: backend.clone(),
            prober,
            inner,
            warm_ttl,
        });
        let weak = Arc::downgrade(&service);
        backend.set_event_sink(Arc::new(move |event| {
            if let Some(svc) = weak.upgrade() {
                svc.handle_event(event);
            }
        }));
        service
    }

    pub fn set_listener(&self, listener: impl Fn(CastState) + Send + Sync + 'static) {
        let state = {
            let mut inner = self.inner.lock().unwrap();
            inner.listener = Some(Arc::new(listener));
            inner.snapshot()
        };
        self.notify(state);
    }

    pub fn state(&self) -> CastState {
        self.inner.lock().unwrap().snapshot()
    }

    pub fn is_connected(&self) -> bool {
        self.inner.lock().unwrap().connected_device.is_some()
    }

    pub fn connected_device(&self) -> Option<CastDevice> {
        self.inner.lock().unwrap().connected_device.clone()
    }

    /// Acquires a discovery lease (used while the Cast picker or Player screen is open).
    pub fn acquire_discovery(&self) {
        let should_start = {
            let mut inner = self.inner.lock().unwrap();
            if inner.discovery_leases == 0 {
                if let Some(stopped) = inner.last_scan_stopped {
                    if stopped.elapsed() > self.warm_ttl {
                        let connected_id = inner.connected_device.as_ref().map(|d| d.id.clone());
                        inner
                            .devices
                            .retain(|id, _| Some(id) == connected_id.as_ref());
                    }
                }
            }
            inner.discovery_leases += 1;
            let start = !inner.scanning;
            if start {
                inner.scanning = true;
                inner.error = None;
            }
            start
        };
        if should_start {
            if let Err(err) = self.backend.start_discovery() {
                let mut inner = self.inner.lock().unwrap();
                inner.scanning = false;
                inner.error = Some(err);
            }
        }
        self.notify(self.state());
    }

    /// Releases a discovery lease; stops scanning when no leases remain.
    pub fn release_discovery(&self) {
        let should_stop = {
            let mut inner = self.inner.lock().unwrap();
            inner.discovery_leases = inner.discovery_leases.saturating_sub(1);
            if inner.discovery_leases == 0 && inner.scanning {
                inner.scanning = false;
                inner.last_scan_stopped = Some(Instant::now());
                true
            } else {
                false
            }
        };
        if should_stop {
            self.backend.stop_discovery();
        }
        self.notify(self.state());
    }

    /// Forces a fresh scan while at least one discovery lease is held.
    pub fn refresh_discovery(&self) {
        self.backend.stop_discovery();
        {
            let mut inner = self.inner.lock().unwrap();
            let connected_id = inner.connected_device.as_ref().map(|d| d.id.clone());
            inner
                .devices
                .retain(|id, _| Some(id) == connected_id.as_ref());
            inner.error = None;
            inner.scanning = true;
        }
        if let Err(err) = self.backend.start_discovery() {
            let mut inner = self.inner.lock().unwrap();
            inner.scanning = false;
            inner.error = Some(err);
        }
        self.notify(self.state());
    }

    pub fn connect(&self, device_id: &str) {
        let device = {
            let mut inner = self.inner.lock().unwrap();
            let Some(dev) = inner.devices.get(device_id).cloned() else {
                inner.error = Some("Selected Cast Device is no longer available.".to_owned());
                let snapshot = inner.snapshot();
                drop(inner);
                self.notify(snapshot);
                return;
            };
            inner.connecting_device_id = Some(dev.id.clone());
            inner.error = None;
            dev
        };
        self.notify(self.state());
        if let Err(err) = self.backend.connect(&device, DEFAULT_RECEIVER_APP_ID) {
            let mut inner = self.inner.lock().unwrap();
            inner.connecting_device_id = None;
            inner.error = Some(err);
            let snapshot = inner.snapshot();
            drop(inner);
            self.notify(snapshot);
        }
    }

    pub fn disconnect(&self) {
        let had_session = {
            let mut inner = self.inner.lock().unwrap();
            let active = inner.connected_device.is_some() || inner.connecting_device_id.is_some();
            inner.connecting_device_id = None;
            inner.connected_device = None;
            inner.playback = CastMediaStatus::default();
            inner.active_load = None;
            inner.load_seq = inner.load_seq.wrapping_add(1);
            inner.error = None;
            active
        };
        if had_session {
            if let Err(err) = self.backend.disconnect() {
                let mut inner = self.inner.lock().unwrap();
                inner.error = Some(err);
            }
        }
        self.notify(self.state());
    }

    pub(super) fn notify(&self, state: CastState) {
        let listener = self.inner.lock().unwrap().listener.clone();
        if let Some(cb) = listener {
            cb(state);
        }
    }
}

#[cfg(test)]
mod tests;
