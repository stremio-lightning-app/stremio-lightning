//! Connects Player lifecycle, playback ticks, and inbound OS commands to `MediaControlsService`.

use stremio_core::models::common::Loadable;

use super::Wiring;
use crate::plumbing::media_controls::{
    format_metadata, resolve_artwork_url, MediaCapabilities, MediaCommand, MediaSessionInput,
    PlaybackStatus,
};
use crate::plumbing::player::Status;
use crate::screens::player::Data as PlayerData;

const PREVIOUS_RESTART_THRESHOLD_SECS: f64 = 5.0;

impl Wiring {
    pub(super) fn sync_media_controls_stream(&self, data: &PlayerData) {
        match self.build_media_session_input(data, None, false) {
            Some(input) => self.media_controls.update(input),
            None => self.media_controls.clear(),
        }
    }

    pub(super) fn update_media_controls_playback(&self, status: &Status) {
        let data = self.app.player().view();
        match self.build_media_session_input(&data, Some(status), false) {
            Some(input) => self.media_controls.update(input),
            None => self.media_controls.clear(),
        }
    }

    pub(super) fn notify_media_controls_seek(&self, time: f64) {
        let data = self.app.player().view();
        let mut status = self.video.status();
        status.time = Some(time);
        if let Some(input) = self.build_media_session_input(&data, Some(&status), true) {
            self.media_controls.update(input);
        }
    }

    pub(super) fn clear_media_controls(&self) {
        self.media_controls.clear();
    }

    pub(crate) fn handle_media_command(&self, cmd: MediaCommand) {
        match cmd {
            MediaCommand::Play => {
                self.focus_playback.clear_focus_pause();
                let _ = self.video.set_paused(false);
            }
            MediaCommand::Pause => {
                let _ = self.video.set_paused(true);
            }
            MediaCommand::PlayPause => {
                if self.video.status().paused.unwrap_or(true) {
                    self.focus_playback.clear_focus_pause();
                }
                self.player_play_pause();
            }
            MediaCommand::Stop => self.player_back(),
            MediaCommand::Seek(pos) => self.player_seek(pos as f32),
            MediaCommand::SeekBy(offset) => self.player_seek_by(offset as f32),
            MediaCommand::Next => self.player_play_next(),
            MediaCommand::Previous => {
                let current_time = self
                    .video
                    .status()
                    .time
                    .unwrap_or_else(|| self.playback.lock().unwrap().time);
                if current_time > PREVIOUS_RESTART_THRESHOLD_SECS {
                    self.player_seek(0.0);
                } else {
                    self.player_play_previous();
                }
            }
            MediaCommand::SetVolume(v) => {
                self.player_set_volume((v.clamp(0.0, 1.0) * 100.0) as f32);
            }
            MediaCommand::Raise => {
                if let Some(window) = self.window.upgrade() {
                    crate::shell::tray::focus_window(&window);
                }
            }
            MediaCommand::Quit => {
                crate::shell::tray::clear_for_restart();
                let _ = slint::quit_event_loop();
            }
        }
    }

    fn build_media_session_input(
        &self,
        data: &PlayerData,
        status: Option<&Status>,
        explicit_seek: bool,
    ) -> Option<MediaSessionInput> {
        if !data.open || !data.error.is_empty() || status.is_some_and(|s| !s.error.is_empty()) {
            return None;
        }
        let metadata = self
            .app
            .runtime()
            .model()
            .ok()
            .and_then(|model| {
                let selected_meta_id = model
                    .player
                    .selected
                    .as_ref()
                    .and_then(|s| s.meta_request.as_ref())
                    .map(|r| r.path.id.as_str());
                let meta = model
                    .player
                    .meta_item
                    .as_ref()
                    .and_then(|item| item.content.as_ref())
                    .and_then(|content| match content {
                        Loadable::Ready(meta) => Some(meta),
                        _ => None,
                    })
                    .or_else(|| {
                        crate::screens::details::meta_item(&model.meta_details).filter(|item| {
                            selected_meta_id.is_none()
                                || Some(item.preview.id.as_str()) == selected_meta_id
                        })
                    })?;
                let video = meta.videos.iter().find(|v| v.id == data.video_id);
                let series_info = video
                    .and_then(|v| v.series_info.as_ref())
                    .or(model.player.series_info.as_ref())
                    .map(|i| (i.season, i.episode));
                let artwork = resolve_artwork_url(
                    meta.preview.poster.as_ref().map(|u| u.as_str()),
                    meta.preview.background.as_ref().map(|u| u.as_str()),
                    meta.preview.logo.as_ref().map(|u| u.as_str()),
                );
                Some(format_metadata(
                    &meta.preview.name,
                    video.map(|v| v.title.as_str()),
                    series_info,
                    artwork,
                ))
            })
            .unwrap_or_else(|| format_metadata(&data.title, None, None, None));

        let playback_status = match status {
            Some(s) if s.loaded && !s.buffering && s.paused == Some(false) => {
                PlaybackStatus::Playing
            }
            _ => PlaybackStatus::Paused,
        };
        let can_seek = status.is_some_and(|s| {
            s.duration.is_some_and(|d| d > 0.0) && s.time.is_some() && s.paused.is_some()
        });
        let volume = status.and_then(|s| {
            if s.muted == Some(true) {
                Some(0.0)
            } else {
                s.volume.map(|v| (v / 100.0).clamp(0.0, 1.0))
            }
        });

        Some(MediaSessionInput {
            metadata,
            status: playback_status,
            position_secs: status.and_then(|s| s.time).unwrap_or(data.resume_at),
            duration_secs: status.and_then(|s| s.duration).filter(|d| *d > 0.0),
            rate: status.and_then(|s| s.speed).unwrap_or(1.0),
            capabilities: MediaCapabilities {
                can_go_next: data.has_next,
                can_go_previous: data.has_previous || can_seek,
                can_seek,
            },
            volume,
            explicit_seek,
        })
    }
}
