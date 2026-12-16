//! Subtitle and audio track switching on [`CastService`] during an active Cast Session.

use super::subtitles::{self, CastSubtitleChoice, CastSubtitleTrack};
use super::transcode;
use super::types::CastPlaybackState;
use super::CastService;

impl CastService {
    /// Applies or disables subtitles on the connected Cast Device.
    ///
    /// Text subtitles on a direct-play stream load as a sidecar WebVTT track via `/subtitles.vtt`
    /// with `TextTrackStyle`. Image-based subtitles (PGS/VobSub) or subtitles chosen during an
    /// active `/hlsv2` transcode fall back to `/hlsv2/{id}/burn`, preserving playback position.
    pub fn select_subtitle(&self, choice: Option<CastSubtitleChoice>) {
        let Some(choice) = choice else {
            self.disable_subtitles();
            return;
        };

        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            let Some(active) = inner.active_load.as_ref().cloned() else {
                return;
            };
            let pos = if inner.playback.time > 0.0 {
                inner.playback.time
            } else {
                active.original_req.start_time
            };
            inner.load_seq = inner.load_seq.wrapping_add(1);
            inner.playback.state = CastPlaybackState::Buffering;
            inner.error = None;
            (active, pos.max(0.0), inner.load_seq)
        };
        self.notify(self.state());

        let (mut active, pos, seq) = snapshot;
        let needs_burn = choice.is_image_based()
            || active.via_hlsv2
            || choice.url.as_deref().is_none_or(str::is_empty);

        if needs_burn {
            self.reload_via_hlsv2_tracks(
                active.original_req,
                active.device_host,
                pos,
                Some(&choice),
                active.audio_track.as_deref(),
                seq,
            );
            return;
        }

        let Some(base) = active
            .original_req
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
        let sub_src = choice.url.as_deref().unwrap_or_default();
        let Some(vtt_url) = subtitles::build_webvtt_url(base, sub_src, active.device_host) else {
            self.fail_playback(transcode::offline_server_error());
            return;
        };
        let track = CastSubtitleTrack {
            track_id: 1,
            url: vtt_url,
            name: choice.name.clone(),
            language: choice.language.clone(),
            style: choice.style.clone(),
        };
        active.original_req.start_time = pos;
        active.original_req.subtitle = Some(track);
        active.burned_subtitle = false;

        let mut direct = active.original_req.clone();
        direct.url = super::lan::resolve_cast_url(&direct.url, active.device_host);
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.load_seq != seq || inner.connected_device.is_none() {
                return;
            }
            inner.active_load = Some(active);
        }
        if let Err(err) = self.backend.load(direct) {
            self.fail_playback(err);
        }
    }

    fn disable_subtitles(&self) {
        let burn_reload = {
            let mut inner = self.inner.lock().unwrap();
            let pos = inner.playback.time.max(0.0);
            let burn_info = {
                let Some(active) = inner.active_load.as_mut() else {
                    return;
                };
                active.original_req.subtitle = None;
                if active.burned_subtitle {
                    active.burned_subtitle = false;
                    Some((
                        active.original_req.clone(),
                        active.device_host,
                        active.audio_track.clone(),
                    ))
                } else {
                    None
                }
            };
            if let Some((req, host, audio)) = burn_info {
                inner.load_seq = inner.load_seq.wrapping_add(1);
                inner.playback.state = CastPlaybackState::Buffering;
                Some((req, host, pos, audio, inner.load_seq))
            } else {
                None
            }
        };

        if let Some((req, host, pos, audio, seq)) = burn_reload {
            self.notify(self.state());
            self.reload_via_hlsv2_tracks(req, host, pos, None, audio.as_deref(), seq);
        } else if let Err(err) = self.backend.set_active_tracks(Vec::new(), None) {
            self.record_error(err);
        }
    }

    /// Switches the active audio track via `/hlsv2` and resumes at the current timestamp.
    pub fn select_audio_track(&self, audio_track_id: String) {
        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            let Some(active) = inner.active_load.as_ref().cloned() else {
                return;
            };
            let pos = if inner.playback.time > 0.0 {
                inner.playback.time
            } else {
                active.original_req.start_time
            };
            inner.load_seq = inner.load_seq.wrapping_add(1);
            inner.playback.state = CastPlaybackState::Buffering;
            inner.error = None;
            (active, pos.max(0.0), inner.load_seq)
        };
        self.notify(self.state());

        let (active, pos, seq) = snapshot;
        self.reload_via_hlsv2_tracks(
            active.original_req,
            active.device_host,
            pos,
            None,
            Some(audio_track_id.as_str()),
            seq,
        );
    }

    fn reload_via_hlsv2_tracks(
        &self,
        mut original_req: super::types::CastLoadRequest,
        device_host: std::net::IpAddr,
        pos: f64,
        burn_subtitle: Option<&CastSubtitleChoice>,
        audio_track: Option<&str>,
        seq: u64,
    ) {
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
        let Some(hls_url) = subtitles::build_hlsv2_track_url(
            base,
            &original_req.url,
            burn_subtitle,
            audio_track,
            device_host,
        ) else {
            self.fail_playback(transcode::offline_server_error());
            return;
        };
        original_req.start_time = pos;
        let mut transcoded = original_req.clone();
        transcoded.url = hls_url;
        transcoded.content_type = transcode::HLS_CONTENT_TYPE.to_owned();
        transcoded.subtitle = None;
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.load_seq != seq || inner.connected_device.is_none() {
                return;
            }
            inner.active_load = Some(super::playback::ActiveLoad {
                original_req,
                device_host,
                via_hlsv2: true,
                burned_subtitle: burn_subtitle.is_some(),
                audio_track: audio_track.map(str::to_owned),
            });
        }
        if let Err(err) = self.backend.load(transcoded) {
            self.fail_playback(err);
        }
    }
}
