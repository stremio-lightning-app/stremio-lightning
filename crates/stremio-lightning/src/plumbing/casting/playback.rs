//! Media load routing (direct-play vs. `/hlsv2` transcode fallback), transport controls,
//! and backend event handling on [`CastService`].

use std::net::IpAddr;

use super::lan;
use super::transcode::{self, PlaybackRoute};
use super::types::{CastEvent, CastLoadRequest, CastMediaStatus, CastPlaybackState};
use super::CastService;

#[derive(Clone, Debug)]
pub(super) struct ActiveLoad {
    pub(super) original_req: CastLoadRequest,
    pub(super) device_host: IpAddr,
    pub(super) via_hlsv2: bool,
    pub(super) burned_subtitle: bool,
    pub(super) audio_track: Option<String>,
}

impl CastService {
    /// Evaluates direct-play vs. `/hlsv2` transcode, rewrites loopback URLs onto the host LAN IP,
    /// and loads media on the connected Cast Device.
    pub fn load_media(&self, req: CastLoadRequest) {
        let Some(dev) = self.connected_device() else {
            return;
        };
        let seq = {
            let mut inner = self.inner.lock().unwrap();
            inner.load_seq = inner.load_seq.wrapping_add(1);
            inner.active_load = None;
            inner.playback.state = CastPlaybackState::Buffering;
            inner.playback.time = req.start_time.max(0.0);
            inner.error = None;
            inner.load_seq
        };
        self.notify(self.state());

        let route = transcode::decide_route(
            &req.url,
            &req.metadata,
            req.server_base_url.as_deref(),
            &*self.prober,
        );

        match route {
            PlaybackRoute::DirectPlay => {
                let mut direct = req.clone();
                direct.url = lan::resolve_cast_url(&req.url, dev.host);
                {
                    let mut inner = self.inner.lock().unwrap();
                    if inner.load_seq != seq || inner.connected_device.is_none() {
                        return;
                    }
                    inner.active_load = Some(ActiveLoad {
                        original_req: req,
                        device_host: dev.host,
                        via_hlsv2: false,
                        burned_subtitle: false,
                        audio_track: None,
                    });
                }
                if let Err(err) = self.backend.load(direct) {
                    self.record_error(err);
                }
            }
            PlaybackRoute::Transcode => {
                self.dispatch_hlsv2_load(req, dev.host, seq);
            }
        }
    }

    pub(super) fn handle_event(&self, event: CastEvent) {
        if let CastEvent::LoadFailed { reason } = event {
            self.handle_load_failed(reason);
            return;
        }
        let state = {
            let mut guard = self.inner.lock().unwrap();
            match event {
                CastEvent::DeviceFound(dev) => {
                    guard.devices.insert(dev.id.clone(), dev);
                }
                CastEvent::DeviceLost(id) => {
                    if guard.connected_device.as_ref().map(|d| d.id.as_str()) != Some(id.as_str()) {
                        guard.devices.remove(&id);
                    }
                }
                CastEvent::Connected { device_id } => {
                    if let Some(dev) = guard.devices.get(&device_id).cloned() {
                        guard.connected_device = Some(dev);
                    }
                    guard.connecting_device_id = None;
                    guard.error = None;
                }
                CastEvent::Disconnected { device_id, reason } => {
                    if guard.connected_device.as_ref().map(|d| d.id.as_str())
                        == Some(device_id.as_str())
                        || guard.connecting_device_id.as_deref() == Some(device_id.as_str())
                    {
                        guard.connected_device = None;
                        guard.connecting_device_id = None;
                        guard.playback = CastMediaStatus::default();
                        guard.active_load = None;
                        guard.load_seq = guard.load_seq.wrapping_add(1);
                    }
                    if let Some(msg) = reason {
                        guard.error = Some(msg);
                    }
                }
                CastEvent::MediaStatus(status) => guard.playback = status,
                CastEvent::VolumeChanged { volume, muted } => {
                    guard.playback.volume = volume;
                    guard.playback.muted = muted;
                }
                CastEvent::Error(msg) => {
                    guard.connecting_device_id = None;
                    guard.error = Some(msg);
                }
                CastEvent::LoadFailed { .. } => unreachable!(),
            }
            guard.snapshot()
        };
        self.notify(state);
    }

    fn handle_load_failed(&self, reason: String) {
        let retry = {
            let mut inner = self.inner.lock().unwrap();
            let pending = inner.active_load.as_mut().and_then(|active| {
                (!active.via_hlsv2).then(|| {
                    active.via_hlsv2 = true;
                    (active.original_req.clone(), active.device_host)
                })
            });
            if let Some((original_req, device_host)) = pending {
                inner.playback.state = CastPlaybackState::Buffering;
                inner.error = None;
                Some((original_req, device_host, inner.load_seq))
            } else {
                inner.active_load = None;
                inner.playback.loaded = false;
                inner.playback.state = CastPlaybackState::Idle;
                inner.error = Some(reason);
                None
            }
        };

        if let Some((original_req, device_host, seq)) = retry {
            self.notify(self.state());
            self.dispatch_hlsv2_load(original_req, device_host, seq);
        } else {
            self.notify(self.state());
        }
    }

    fn dispatch_hlsv2_load(&self, original_req: CastLoadRequest, device_host: IpAddr, seq: u64) {
        let Some(base) = original_req
            .server_base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            self.fail_playback(transcode::offline_server_error());
            return;
        };
        if !self.prober.is_server_reachable(base) {
            self.fail_playback(transcode::offline_server_error());
            return;
        }
        let Some(hls_url) = transcode::build_hlsv2_url(base, &original_req.url, device_host) else {
            self.fail_playback(transcode::offline_server_error());
            return;
        };
        let mut transcoded = original_req.clone();
        transcoded.url = hls_url;
        transcoded.content_type = transcode::HLS_CONTENT_TYPE.to_owned();
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.load_seq != seq || inner.connected_device.is_none() {
                return;
            }
            inner.active_load = Some(ActiveLoad {
                original_req,
                device_host,
                via_hlsv2: true,
                burned_subtitle: false,
                audio_track: None,
            });
        }
        if let Err(err) = self.backend.load(transcoded) {
            self.fail_playback(err);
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
        if let Err(err) = self.backend.seek(seconds.max(0.0)) {
            self.record_error(err);
        }
    }

    pub fn stop_media(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.active_load = None;
            inner.load_seq = inner.load_seq.wrapping_add(1);
        }
        if let Err(err) = self.backend.stop_media() {
            self.record_error(err);
        }
    }

    pub fn set_volume(&self, level_0_to_100: f64) {
        if let Err(err) = self.backend.set_volume(level_0_to_100.clamp(0.0, 100.0)) {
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

    pub(super) fn fail_playback(&self, err: String) {
        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            inner.active_load = None;
            inner.playback.loaded = false;
            inner.playback.state = CastPlaybackState::Idle;
            inner.error = Some(err);
            inner.snapshot()
        };
        self.notify(snapshot);
    }

    pub(super) fn record_error(&self, err: String) {
        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            inner.error = Some(err);
            inner.snapshot()
        };
        self.notify(snapshot);
    }
}
