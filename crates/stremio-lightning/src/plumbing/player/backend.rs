//! Typed playback backend seam (`PlayerBackend`) and production `MpvSession` adapter.
//!
//! Keeps raw libmpv property names (`"pause"`, `"seek"`, `"sub-scale"`, etc.) confined to
//! `plumbing/player` so `shell/` never passes stringly-typed mpv commands.

use stremio_core::types::player::VideoScale;

use super::{DesiredSettings, MpvSession, PlayerConfig, Status};
use crate::plumbing::logs::Logs;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlayEffect {
    pub(crate) needs_redraw: bool,
    pub(crate) start_timer: bool,
}

pub(crate) trait PlayerBackend {
    fn draw(&self, width: i32, height: i32);
    fn load_stream(&mut self, url: &str, resume_at: f64) -> Result<(), String>;
    fn stop(&self);
    fn is_paused(&self) -> Option<bool>;
    fn set_paused(&self, paused: bool) -> Result<(), String>;
    fn seek(&self, time: f64) -> Result<(), String>;
    fn set_volume(&self, v: f64) -> Result<(), String>;
    fn set_muted(&self, m: bool) -> Result<(), String>;
    fn set_speed(&self, v: f64) -> Result<(), String>;
    fn select_audio(&self, id: &str) -> Result<(), String>;
    fn select_subtitles(&self, id: Option<&str>) -> Result<(), String>;
    fn add_subtitles(&self, url: &str, title: &str, language: &str) -> Result<(), String>;
    fn set_subtitles_scale(&self, v: f64) -> Result<(), String>;
    fn set_subtitles_delay(&self, v: f64) -> Result<(), String>;
    fn apply_scale(&self, scale: VideoScale);
    fn apply_config(&self, settings: &PlayerConfig);
    fn apply_desired(&self, config: Option<&PlayerConfig>, desired: DesiredSettings);
    fn apply_subtitles_position(
        &self,
        bottom_offset: f64,
        controls_clearance: f64,
    ) -> Result<(), String>;
    fn apply_video_enhance(&self, glsl_shaders: &str) -> Result<(), String>;
    fn poll_status(&mut self, previous: &Status, logs: &Logs) -> Option<Status>;
}

impl PlayerBackend for MpvSession {
    fn draw(&self, width: i32, height: i32) {
        MpvSession::draw(self, width, height);
    }

    fn load_stream(&mut self, url: &str, resume_at: f64) -> Result<(), String> {
        MpvSession::load_stream(self, url, resume_at)
    }

    fn stop(&self) {
        MpvSession::stop(self);
    }

    fn is_paused(&self) -> Option<bool> {
        MpvSession::is_paused(self)
    }

    fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.set_prop("pause", paused)
    }

    fn seek(&self, time: f64) -> Result<(), String> {
        let seconds = format!("{time:.3}");
        self.command("seek", &[seconds.as_str(), "absolute+exact"])
    }

    fn set_volume(&self, v: f64) -> Result<(), String> {
        self.set_prop("volume", v)
    }

    fn set_muted(&self, m: bool) -> Result<(), String> {
        self.set_prop("mute", m)
    }

    fn set_speed(&self, v: f64) -> Result<(), String> {
        self.set_prop("speed", v)
    }

    fn select_audio(&self, id: &str) -> Result<(), String> {
        self.set_prop("aid", id)
    }

    fn select_subtitles(&self, id: Option<&str>) -> Result<(), String> {
        self.set_prop("sid", id.unwrap_or("no"))
    }

    fn add_subtitles(&self, url: &str, title: &str, language: &str) -> Result<(), String> {
        MpvSession::add_subtitles(self, url, title, language)
    }

    fn set_subtitles_scale(&self, v: f64) -> Result<(), String> {
        self.set_prop("sub-scale", v)
    }

    fn set_subtitles_delay(&self, v: f64) -> Result<(), String> {
        self.set_prop("sub-delay", v)
    }

    fn apply_scale(&self, scale: VideoScale) {
        MpvSession::apply_scale(self, scale);
    }

    fn apply_config(&self, settings: &PlayerConfig) {
        MpvSession::apply_config(self, settings);
    }

    fn apply_desired(&self, config: Option<&PlayerConfig>, desired: DesiredSettings) {
        MpvSession::apply_desired(self, config, desired);
    }

    fn apply_subtitles_position(
        &self,
        bottom_offset: f64,
        controls_clearance: f64,
    ) -> Result<(), String> {
        MpvSession::apply_subtitles_position(self, bottom_offset, controls_clearance)
    }

    fn apply_video_enhance(&self, glsl_shaders: &str) -> Result<(), String> {
        MpvSession::apply_video_enhance(self, glsl_shaders)
    }

    fn poll_status(&mut self, previous: &Status, logs: &Logs) -> Option<Status> {
        MpvSession::poll_status(self, previous, logs)
    }
}
