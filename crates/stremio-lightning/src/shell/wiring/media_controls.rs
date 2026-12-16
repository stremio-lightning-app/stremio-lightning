//! Connects Player lifecycle, playback ticks, and inbound OS commands to `MediaControlsService`.

use super::Wiring;
use crate::plumbing::media_controls::{MediaCommand, MediaSessionInput};
use crate::plumbing::player::Status;
use crate::screens::player::{
    is_seekable, media_session_input, resolve_previous_action, Data as PlayerData, PreviousAction,
};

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
            MediaCommand::Raise => {
                if let Some(window) = self.window.upgrade() {
                    self.window_ctrl.focus_window(&window);
                }
                return;
            }
            MediaCommand::Quit => {
                self.cast.disconnect();
                self.window_ctrl.clear_tray_for_exit();
                let _ = slint::quit_event_loop();
                return;
            }
            MediaCommand::SetVolume(v) => {
                let clamped = v.clamp(0.0, 1.0);
                if self.cast.is_connected() {
                    if clamped > 0.0 && self.cast.state().playback.muted {
                        self.cast.set_muted(false);
                    }
                } else if clamped > 0.0 && self.video.status().muted == Some(true) {
                    let _ = self.video.set_muted(false);
                }
                self.player_set_volume((clamped * 100.0) as f32);
                return;
            }
            _ => {}
        }

        let data = self.app.player().view();
        if !data.open {
            return;
        }

        match cmd {
            MediaCommand::Play => {
                self.window_ctrl.clear_focus_pause();
                if self.cast.is_connected() {
                    self.cast.play();
                } else {
                    let _ = self.video.set_paused(false);
                }
            }
            MediaCommand::Pause => {
                if self.cast.is_connected() {
                    self.cast.pause();
                } else {
                    let _ = self.video.set_paused(true);
                }
            }
            MediaCommand::PlayPause => {
                if self.video.status().paused.unwrap_or(true) {
                    self.window_ctrl.clear_focus_pause();
                }
                self.player_play_pause();
            }
            MediaCommand::Stop => self.player_back(),
            MediaCommand::Seek(pos) => self.player_seek(pos as f32),
            MediaCommand::SeekBy(offset) => self.player_seek_by(offset as f32),
            MediaCommand::Next => self.player_play_next(),
            MediaCommand::Previous => {
                let status = self.video.status();
                let current_time = status.time.unwrap_or_else(|| self.player_session.time());
                match resolve_previous_action(current_time, data.has_previous, is_seekable(&status))
                {
                    PreviousAction::Restart => self.player_seek(0.0),
                    PreviousAction::LoadPrevious => self.player_play_previous(),
                    PreviousAction::None => {}
                }
            }
            MediaCommand::SetVolume(_) | MediaCommand::Raise | MediaCommand::Quit => {}
        }
    }

    fn build_media_session_input(
        &self,
        data: &PlayerData,
        status: Option<&Status>,
        explicit_seek: bool,
    ) -> Option<MediaSessionInput> {
        let model = self.app.runtime().model().ok()?;
        media_session_input(&model, data, status, explicit_seek)
    }
}
