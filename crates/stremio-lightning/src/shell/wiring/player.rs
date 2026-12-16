//! Player Screen playback lifecycle, stream opening, seek/volume/scale, and drawer callbacks.

use slint::ComponentHandle;

use super::Wiring;
use crate::plumbing::logs;
use crate::screens::player;
use crate::PlayerUi;

impl Wiring {
    pub(crate) fn playback_changed(&self, status: crate::plumbing::player::Status) {
        if self.cast.is_connected() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let ui = window.global::<PlayerUi>();
        ui.set_loaded(status.loaded);
        ui.set_buffering(status.buffering);
        ui.set_time(status.time.unwrap_or_default() as f32);
        ui.set_duration(status.duration.unwrap_or_default() as f32);
        ui.set_buffered(status.buffered.unwrap_or_default() as f32);
        ui.set_paused(status.paused.unwrap_or(true));
        ui.set_seekable(
            status.duration.is_some_and(|duration| duration > 0.0)
                && status.time.is_some()
                && status.paused.is_some(),
        );
        ui.set_volume(status.volume.unwrap_or_default() as f32);
        ui.set_muted(status.muted.unwrap_or(false));
        ui.set_speed(status.speed.unwrap_or(1.0) as f32);
        ui.set_subtitles_enabled(status.subtitles.iter().any(|track| track.selected));
        ui.set_subtitles_size((status.subtitles_scale * 100.0) as f32);
        ui.set_subtitles_offset((status.subtitles_delay * 1000.0) as f32);
        ui.set_subtitles_position(self.video.subtitles_vertical_offset() as f32);

        let candidates = self.app.player().view().subtitles.clone();
        let preferred_sub = self.subtitles_language();
        let iface_lang = self.interface_language();
        let decision =
            self.player_session
                .on_tick(&status, &candidates, &preferred_sub, &iface_lang);

        if let Some(shown) = decision.tracks_changed {
            self.emit_tracks(&shown);
        }
        if let Some(wanted) = decision.auto_select_subtitle {
            let _ = self.video.select_subtitles(wanted.as_deref());
        }

        if status.error.is_empty() {
            if !self.app.player().playback_error().is_empty() {
                self.app.player().set_playback_error(String::new());
                ui.set_error("".into());
            }
        } else if self.app.player().playback_error() != status.error {
            self.app.player().set_playback_error(status.error.clone());
            ui.set_error(status.error.clone().into());
            self.player_exit_pip();
            self.app.logs().record(
                logs::Source::App,
                "Player",
                logs::Level::Error,
                &status.error,
            );
        }

        if decision.report_time {
            player::time_changed(
                self.app.runtime(),
                decision.time,
                decision.duration,
                "mpv".to_owned(),
            );
        }

        self.sync_skip_on_tick(&window, status.loaded, decision.time, decision.duration);
        self.update_discord_playback(&status);
        self.update_media_controls_playback(&status);

        if decision.clear_focus_pause {
            self.window_ctrl.clear_focus_pause();
        }
        if let Some(paused) = decision.pause_changed {
            player::paused_changed(self.app.runtime(), paused);
        }
        if decision.ended {
            self.ended();
        }
    }

    pub(super) fn ended(&self) {
        player::ended(self.app.runtime());
        let binge = self
            .app
            .runtime()
            .model()
            .map(|model| {
                model.ctx.profile.settings.binge_watching && model.player.next_video.is_some()
            })
            .unwrap_or(false);
        if binge && player::next(self.app.runtime()).is_ok() {
            return;
        }
        self.player_back();
    }

    /// Unified teardown path shared by user-initiated `player_back` and `!data.open` stream sync.
    fn teardown_player_session(&self, stop_video: bool) {
        self.window_ctrl.clear_focus_pause();
        self.player_exit_pip();
        if stop_video {
            self.video.stop();
            if self.cast.is_connected() {
                self.cast.stop_media();
            }
        }
        self.video.show(false);
        self.player_session.reset_for_close();
        self.app.player().set_playback_error(String::new());
        let upgraded = self.window.upgrade();
        if let Some(window) = upgraded.as_ref() {
            super::player_skip::reset_skip_window(window, true);
        }
        self.clear_discord();
        self.clear_media_controls();
        self.clear_thumbnails();
        self.set_player_cast_discovery(false);
        if stop_video {
            if let Some(window) = upgraded {
                window.global::<PlayerUi>().set_error("".into());
                window.set_playing(false);
            }
            self.app.player().set_season(player::FOLLOW_PLAYING_SEASON);
            player::unload(self.app.runtime());
        }
    }

    pub(super) fn player_back(&self) {
        if self.cast.is_connected() {
            self.player_exit_pip();
            if let Some(window) = self.window.upgrade() {
                window.set_playing(false);
            }
            return;
        }
        self.teardown_player_session(true);
    }

    pub(super) fn player_play_pause(&self) {
        if self.cast.is_connected() {
            self.cast.toggle_play_pause();
            return;
        }
        let paused = self.video.status().paused.unwrap_or(true);
        let _ = self.video.set_paused(!paused);
    }

    pub(super) fn player_play_next(&self) {
        let _ = player::next(self.app.runtime());
    }

    pub(super) fn player_play_previous(&self) {
        let _ = player::previous(self.app.runtime());
    }

    pub(super) fn player_seek(&self, time: f32) {
        let time = f64::from(time);
        if self.cast.is_connected() {
            self.cast.seek(time);
            return;
        }
        let _ = self.video.seek(time);
        let duration = self.player_session.record_seek(time);
        player::seek(self.app.runtime(), time, duration, "mpv".to_owned());
        self.notify_media_controls_seek(time);
    }

    pub(super) fn player_seek_by(&self, offset: f32) {
        if self.cast.is_connected() {
            let pb = self.cast.state().playback;
            let target = (pb.time + f64::from(offset)).clamp(0.0, pb.duration.max(0.0));
            self.cast.seek(target);
            return;
        }
        let status = self.video.status();
        let Some(time) = status.time else { return };
        let duration = status.duration.unwrap_or_default();
        let target = (time + f64::from(offset)).clamp(0.0, duration.max(0.0));
        self.player_seek(target as f32);
    }

    pub(super) fn player_set_volume(&self, volume: f32) {
        if self.cast.is_connected() {
            self.cast.set_volume(f64::from(volume).clamp(0.0, 100.0));
            return;
        }
        let _ = self.video.set_volume(f64::from(volume).clamp(0.0, 200.0));
    }

    pub(super) fn player_toggle_muted(&self) {
        if self.cast.is_connected() {
            self.cast.toggle_muted();
            return;
        }
        let muted = self.video.status().muted.unwrap_or(false);
        let _ = self.video.set_muted(!muted);
    }

    pub(super) fn player_set_speed(&self, speed: f32) {
        let _ = self.video.set_speed(f64::from(speed).clamp(0.1, 4.0));
    }

    pub(super) fn player_cycle_scale(&self) {
        let (next, label) = self.player_session.cycle_scale();
        let _ = self.video.set_scale(next);
        player::scale_changed(self.app.runtime(), next);
        if let Some(window) = self.window.upgrade() {
            window.global::<PlayerUi>().set_scale(label.into());
        }
    }

    pub(super) fn start_local_playback(&self, data: &player::Data, url: &str, resume_at: f64) {
        match self.video.play(url, resume_at) {
            Ok(()) => {
                let scale =
                    self.player_session
                        .begin_stream(data.key.clone(), resume_at, data.scale);
                self.app.player().set_playback_error(String::new());
                let _ = self.video.set_scale(scale);
                if let Ok(model) = self.app.runtime().model() {
                    let hints = model
                        .player
                        .selected
                        .as_ref()
                        .map(|selected| selected.stream.behavior_hints.clone())
                        .unwrap_or_default();
                    drop(model);
                    player::video_params_changed(
                        self.app.runtime(),
                        hints.video_size,
                        hints.filename.clone(),
                    );
                }
                self.set_thumbnail_stream(Some(url.to_owned()));
                self.video.show(true);
                let _ = self.window.upgrade_in_event_loop(|window| {
                    let ui = window.global::<PlayerUi>();
                    ui.set_error("".into());
                    ui.set_loaded(false);
                });
            }
            Err(message) => {
                self.player_session.mark_attempted(data.key.clone());
                self.player_exit_pip();
                self.clear_media_controls();
                self.clear_thumbnails();
                let _ = self.window.upgrade_in_event_loop(move |window| {
                    window
                        .global::<PlayerUi>()
                        .set_error(format!("Can't play this stream: {message}").into())
                });
            }
        }
    }

    /// Event-driven replacement for the old 200ms `player_sync` polling timer.
    pub(crate) fn sync_player_stream(&self) {
        let data = self.app.player().view();
        if !data.open {
            self.teardown_player_session(false);
            return;
        }
        self.sync_media_controls_stream(&data);
        self.set_player_cast_discovery(true);
        if !self.player_session.should_open_stream(&data.key) {
            return;
        }
        self.window_ctrl.clear_focus_pause();
        let upgraded = self.window.upgrade();
        self.clear_skip_if_needed(upgraded.as_ref());
        let Some(url) = data.url.clone() else {
            if !data.error.is_empty() {
                self.player_exit_pip();
            }
            return;
        };
        if self.cast.is_connected() {
            self.player_exit_pip();
            self.video.show(false);
            self.player_session
                .begin_stream(data.key.clone(), data.resume_at, data.scale);
            self.load_stream_on_cast(&data, &url, data.resume_at);
            return;
        }
        self.start_local_playback(&data, &url, data.resume_at);
    }
}
