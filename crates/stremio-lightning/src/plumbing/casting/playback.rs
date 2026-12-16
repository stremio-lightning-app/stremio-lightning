//! Media load and transport control methods on [`CastService`].

use super::lan;
use super::types::{CastLoadRequest, CastPlaybackState};
use super::CastService;

impl CastService {
    /// Loads media on the connected Cast Device, rewriting loopback `stream-server` URLs to a
    /// LAN IP reachable by that device.
    pub fn load_media(&self, mut req: CastLoadRequest) {
        let Some(dev) = self.connected_device() else {
            return;
        };
        req.url = lan::resolve_cast_url(&req.url, dev.host);
        {
            let mut inner = self.inner.lock().unwrap();
            inner.playback.state = CastPlaybackState::Buffering;
            inner.playback.time = req.start_time.max(0.0);
            inner.error = None;
        }
        self.notify(self.state());
        if let Err(err) = self.backend.load(req) {
            self.record_error(err);
        }
    }

    pub fn play(&self) {
        if let Err(err) = self.backend.play() {
            self.record_error(err);
        }
    }

    pub fn pause(&self) {
        if let Err(err) = self.backend.pause() {
            self.record_error(err);
        }
    }

    pub fn toggle_play_pause(&self) {
        let paused = self.inner.lock().unwrap().playback.state != CastPlaybackState::Playing;
        if paused {
            self.play();
        } else {
            self.pause();
        }
    }

    pub fn seek(&self, seconds: f64) {
        let target = seconds.max(0.0);
        if let Err(err) = self.backend.seek(target) {
            self.record_error(err);
        }
    }

    pub fn stop_media(&self) {
        if let Err(err) = self.backend.stop_media() {
            self.record_error(err);
        }
    }

    pub fn set_volume(&self, level_0_to_100: f64) {
        let clamped = level_0_to_100.clamp(0.0, 100.0);
        if let Err(err) = self.backend.set_volume(clamped) {
            self.record_error(err);
        }
    }

    pub fn set_muted(&self, muted: bool) {
        if let Err(err) = self.backend.set_muted(muted) {
            self.record_error(err);
        }
    }

    pub fn toggle_muted(&self) {
        let muted = self.inner.lock().unwrap().playback.muted;
        self.set_muted(!muted);
    }

    fn record_error(&self, err: String) {
        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            inner.error = Some(err);
            inner.snapshot()
        };
        self.notify(snapshot);
    }
}
