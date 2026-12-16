//! In-memory fake [`CastBackend`] for unit and headless Slint integration tests.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::{
    CastBackend, CastDevice, CastEvent, CastLoadRequest, CastMediaStatus, CastPlaybackState,
    EventSink,
};

struct FakeState {
    sink: Option<EventSink>,
    discovery_starts: usize,
    discovery_stops: usize,
    connected_calls: Vec<(String, String)>,
    disconnect_calls: usize,
    loaded_requests: Vec<CastLoadRequest>,
    play_calls: usize,
    pause_calls: usize,
    seek_calls: Vec<f64>,
    stop_media_calls: usize,
    volume_calls: Vec<f64>,
    mute_calls: Vec<bool>,
    fail_discovery: Option<String>,
    fail_connect: Option<String>,
    fail_loads: VecDeque<String>,
    auto_connect: bool,
    playback: CastMediaStatus,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            sink: None,
            discovery_starts: 0,
            discovery_stops: 0,
            connected_calls: Vec::new(),
            disconnect_calls: 0,
            loaded_requests: Vec::new(),
            play_calls: 0,
            pause_calls: 0,
            seek_calls: Vec::new(),
            stop_media_calls: 0,
            volume_calls: Vec::new(),
            mute_calls: Vec::new(),
            fail_discovery: None,
            fail_connect: None,
            fail_loads: VecDeque::new(),
            auto_connect: true,
            playback: CastMediaStatus::default(),
        }
    }
}

/// Deterministic in-memory `CastBackend` recording calls and injecting synthetic events.
pub struct FakeCastBackend {
    state: Mutex<FakeState>,
}

impl FakeCastBackend {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeState::default()),
        })
    }

    pub fn set_auto_connect(&self, auto: bool) {
        self.state.lock().unwrap().auto_connect = auto;
    }

    pub fn set_fail_discovery(&self, err: Option<String>) {
        self.state.lock().unwrap().fail_discovery = err;
    }

    pub fn set_fail_connect(&self, err: Option<String>) {
        self.state.lock().unwrap().fail_connect = err;
    }

    /// Queues `count` synthetic `CastEvent::LoadFailed` responses on upcoming `load` calls.
    pub fn set_fail_loads(&self, count: usize, reason: impl Into<String>) {
        let msg = reason.into();
        let mut st = self.state.lock().unwrap();
        st.fail_loads.clear();
        for _ in 0..count {
            st.fail_loads.push_back(msg.clone());
        }
    }

    pub fn emit(&self, event: CastEvent) {
        if let Some(sink) = self.state.lock().unwrap().sink.clone() {
            sink(event);
        }
    }

    pub fn discovery_starts(&self) -> usize {
        self.state.lock().unwrap().discovery_starts
    }

    pub fn discovery_stops(&self) -> usize {
        self.state.lock().unwrap().discovery_stops
    }

    pub fn connected_calls(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().connected_calls.clone()
    }

    pub fn disconnect_calls(&self) -> usize {
        self.state.lock().unwrap().disconnect_calls
    }

    pub fn loaded_requests(&self) -> Vec<CastLoadRequest> {
        self.state.lock().unwrap().loaded_requests.clone()
    }

    pub fn play_calls(&self) -> usize {
        self.state.lock().unwrap().play_calls
    }

    pub fn pause_calls(&self) -> usize {
        self.state.lock().unwrap().pause_calls
    }

    pub fn seek_calls(&self) -> Vec<f64> {
        self.state.lock().unwrap().seek_calls.clone()
    }

    pub fn stop_media_calls(&self) -> usize {
        self.state.lock().unwrap().stop_media_calls
    }

    pub fn volume_calls(&self) -> Vec<f64> {
        self.state.lock().unwrap().volume_calls.clone()
    }

    pub fn mute_calls(&self) -> Vec<bool> {
        self.state.lock().unwrap().mute_calls.clone()
    }
}

impl CastBackend for FakeCastBackend {
    fn set_event_sink(&self, sink: EventSink) {
        self.state.lock().unwrap().sink = Some(sink);
    }

    fn start_discovery(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.discovery_starts += 1;
        if let Some(err) = st.fail_discovery.clone() {
            return Err(err);
        }
        Ok(())
    }

    fn stop_discovery(&self) {
        self.state.lock().unwrap().discovery_stops += 1;
    }

    fn connect(&self, device: &CastDevice, app_id: &str) -> Result<(), String> {
        let (sink, auto) = {
            let mut st = self.state.lock().unwrap();
            st.connected_calls
                .push((device.id.clone(), app_id.to_owned()));
            if let Some(err) = st.fail_connect.clone() {
                return Err(err);
            }
            (st.sink.clone(), st.auto_connect)
        };
        if auto {
            if let Some(cb) = sink {
                cb(CastEvent::Connected {
                    device_id: device.id.clone(),
                });
            }
        }
        Ok(())
    }

    fn disconnect(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.disconnect_calls += 1;
        st.playback = CastMediaStatus::default();
        Ok(())
    }

    fn load(&self, req: CastLoadRequest) -> Result<(), String> {
        let (sink, event) = {
            let mut st = self.state.lock().unwrap();
            let start = req.start_time.max(0.0);
            st.loaded_requests.push(req);
            if let Some(reason) = st.fail_loads.pop_front() {
                st.playback.loaded = false;
                st.playback.state = CastPlaybackState::Idle;
                (st.sink.clone(), CastEvent::LoadFailed { reason })
            } else {
                st.playback.loaded = true;
                st.playback.state = CastPlaybackState::Playing;
                st.playback.time = start;
                st.playback.duration = 120.0;
                (st.sink.clone(), CastEvent::MediaStatus(st.playback.clone()))
            }
        };
        if let Some(cb) = sink {
            cb(event);
        }
        Ok(())
    }

    fn play(&self) -> Result<(), String> {
        let (sink, status) = {
            let mut st = self.state.lock().unwrap();
            st.play_calls += 1;
            st.playback.state = CastPlaybackState::Playing;
            (st.sink.clone(), st.playback.clone())
        };
        if let Some(cb) = sink {
            cb(CastEvent::MediaStatus(status));
        }
        Ok(())
    }

    fn pause(&self) -> Result<(), String> {
        let (sink, status) = {
            let mut st = self.state.lock().unwrap();
            st.pause_calls += 1;
            st.playback.state = CastPlaybackState::Paused;
            (st.sink.clone(), st.playback.clone())
        };
        if let Some(cb) = sink {
            cb(CastEvent::MediaStatus(status));
        }
        Ok(())
    }

    fn seek(&self, seconds: f64) -> Result<(), String> {
        let (sink, status) = {
            let mut st = self.state.lock().unwrap();
            st.seek_calls.push(seconds);
            st.playback.time = seconds.max(0.0);
            (st.sink.clone(), st.playback.clone())
        };
        if let Some(cb) = sink {
            cb(CastEvent::MediaStatus(status));
        }
        Ok(())
    }

    fn stop_media(&self) -> Result<(), String> {
        let (sink, status) = {
            let mut st = self.state.lock().unwrap();
            st.stop_media_calls += 1;
            st.playback.loaded = false;
            st.playback.state = CastPlaybackState::Idle;
            (st.sink.clone(), st.playback.clone())
        };
        if let Some(cb) = sink {
            cb(CastEvent::MediaStatus(status));
        }
        Ok(())
    }

    fn set_volume(&self, level_0_to_100: f64) -> Result<(), String> {
        let (sink, volume, muted) = {
            let mut st = self.state.lock().unwrap();
            let clamped = level_0_to_100.clamp(0.0, 100.0);
            st.volume_calls.push(clamped);
            st.playback.volume = clamped;
            (st.sink.clone(), clamped, st.playback.muted)
        };
        if let Some(cb) = sink {
            cb(CastEvent::VolumeChanged { volume, muted });
        }
        Ok(())
    }

    fn set_muted(&self, muted: bool) -> Result<(), String> {
        let (sink, volume) = {
            let mut st = self.state.lock().unwrap();
            st.mute_calls.push(muted);
            st.playback.muted = muted;
            (st.sink.clone(), st.playback.volume)
        };
        if let Some(cb) = sink {
            cb(CastEvent::VolumeChanged { volume, muted });
        }
        Ok(())
    }
}
