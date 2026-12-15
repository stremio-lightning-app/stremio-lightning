//! Slint-free playback lifecycle state machine (`PlayerEngine`).
//!
//! Owns lazy OpenGL/backend initialization, teardown deferral, pre-init settings buffering,
//! subtitle offset/clearance state, and software-GL shader gating behind one typed interface.

use stremio_core::types::player::VideoScale;

use super::backend::{PlayEffect, PlayerBackend};
use super::{player_unavailable, DesiredSettings, MpvSession, PlayerConfig, Status};
use crate::plumbing::logs::Logs;

pub(crate) const UNAVAILABLE: &str = "video playback is not available in this window";

pub(crate) struct PlayerEngine<B: PlayerBackend = MpvSession> {
    session: Option<B>,
    gl_available: bool,
    software_gl: Option<bool>,
    config: Option<PlayerConfig>,
    desired: DesiredSettings,
    pending_play: Option<(String, f64)>,
    pending_error: Option<String>,
    teardown_requested: bool,
    showing: bool,
    status: Status,
}

impl<B: PlayerBackend> Default for PlayerEngine<B> {
    fn default() -> Self {
        Self {
            session: None,
            gl_available: false,
            software_gl: None,
            config: None,
            desired: DesiredSettings::default(),
            pending_play: None,
            pending_error: None,
            teardown_requested: false,
            showing: false,
            status: Status::default(),
        }
    }
}

impl<B: PlayerBackend> PlayerEngine<B> {
    pub(crate) fn on_gl_setup(&mut self, gl_available: bool, is_software_gl: bool) {
        self.gl_available = gl_available;
        self.software_gl = Some(is_software_gl);
    }

    pub(crate) fn on_gl_teardown(&mut self) {
        self.gl_available = false;
        self.software_gl = None;
        drop(self.session.take());
    }

    pub(crate) fn on_before_rendering(
        &mut self,
        open_backend: impl FnOnce(Option<&str>, bool) -> Result<B, String>,
        draw_size: Option<(i32, i32)>,
        logs: &Logs,
    ) {
        if self.teardown_requested && self.pending_play.is_none() && !self.showing {
            self.teardown_requested = false;
            drop(self.session.take());
            return;
        }
        self.teardown_requested = false;
        if let Some((url, resume_at)) = self.pending_play.take() {
            if let Some(error) = self.start_or_load(open_backend, logs, &url, resume_at) {
                self.pending_error = Some(format!("Can't play this stream: {error}"));
            }
        }
        if self.showing {
            if let (Some(session), Some((width, height))) = (self.session.as_ref(), draw_size) {
                session.draw(width, height);
            }
        }
    }

    fn start_or_load(
        &mut self,
        open_backend: impl FnOnce(Option<&str>, bool) -> Result<B, String>,
        logs: &Logs,
        url: &str,
        resume_at: f64,
    ) -> Option<String> {
        if let Some(existing) = self.session.as_mut() {
            return existing.load_stream(url, resume_at).err();
        }
        let cfg_path = self
            .config
            .as_ref()
            .and_then(|c| c.mpv_config_path.as_deref());
        let software_gl = self.software_gl == Some(true);
        match open_backend(cfg_path, software_gl) {
            Ok(mut created) => {
                created.apply_desired(self.config.as_ref(), self.effective_desired());
                let err = created.load_stream(url, resume_at).err();
                self.session = Some(created);
                err
            }
            Err(error) => {
                player_unavailable(logs, &error);
                Some(error)
            }
        }
    }

    pub(crate) fn poll_tick(&mut self, logs: &Logs) -> Option<(Status, bool)> {
        if let Some(error) = self.pending_error.take() {
            self.status.loaded = false;
            self.status.error = error;
            return Some((self.status.clone(), false));
        }
        let previous = self.status.clone();
        let next = self.session.as_mut()?.poll_status(&previous, logs)?;
        self.status = next.clone();
        Some((next, self.showing))
    }

    pub(crate) fn play(&mut self, url: &str, resume_at: f64) -> Result<PlayEffect, String> {
        if !self.gl_available && self.session.is_none() {
            return Err(UNAVAILABLE.to_owned());
        }
        self.status = Status {
            volume: self.status.volume.or(self.desired.volume),
            muted: self.status.muted.or(self.desired.muted),
            speed: self.status.speed.or(self.desired.speed),
            ..Status::default()
        };
        self.teardown_requested = false;
        self.pending_play = None;
        if let Some(session) = self.session.as_mut() {
            session.load_stream(url, resume_at)?;
            return Ok(PlayEffect {
                needs_redraw: false,
                start_timer: true,
            });
        }
        self.pending_play = Some((url.to_owned(), resume_at));
        Ok(PlayEffect {
            needs_redraw: true,
            start_timer: true,
        })
    }

    pub(crate) fn stop(&mut self) -> bool {
        self.pending_play = None;
        self.showing = false;
        let needs_teardown = self.session.as_ref().is_some_and(|s| {
            s.stop();
            true
        });
        self.teardown_requested = needs_teardown;
        self.desired.reset_subtitles_position(self.config.as_ref());
        self.status = Status::default();
        needs_teardown
    }

    pub(crate) fn set_showing(&mut self, showing: bool) {
        self.showing = showing;
    }

    pub(crate) fn status(&self) -> Status {
        self.status.clone()
    }

    pub(crate) fn software_gl(&self) -> Option<bool> {
        self.software_gl
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|s| s.is_paused())
            .unwrap_or_else(|| self.status.paused.unwrap_or(true))
    }

    fn with_session<R>(&self, act: impl FnOnce(&B) -> Result<R, String>) -> Result<R, String> {
        act(self.session.as_ref().ok_or(UNAVAILABLE)?)
    }

    fn set_preinit(
        &mut self,
        save: impl FnOnce(&mut DesiredSettings),
        apply: impl FnOnce(&B) -> Result<(), String>,
    ) -> Result<(), String> {
        save(&mut self.desired);
        if self.session.is_none() && self.pending_play.is_some() {
            return Ok(());
        }
        apply(self.session.as_ref().ok_or(UNAVAILABLE)?)
    }

    pub(crate) fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.with_session(|s| s.set_paused(paused))
    }
    pub(crate) fn seek(&self, time: f64) -> Result<(), String> {
        self.with_session(|s| s.seek(time))
    }
    pub(crate) fn set_volume(&mut self, v: f64) -> Result<(), String> {
        self.set_preinit(|d| d.volume = Some(v), |s| s.set_volume(v))
    }
    pub(crate) fn set_muted(&mut self, m: bool) -> Result<(), String> {
        self.set_preinit(|d| d.muted = Some(m), |s| s.set_muted(m))
    }
    pub(crate) fn set_speed(&mut self, v: f64) -> Result<(), String> {
        self.set_preinit(|d| d.speed = Some(v), |s| s.set_speed(v))
    }
    pub(crate) fn select_audio(&self, id: &str) -> Result<(), String> {
        self.with_session(|s| s.select_audio(id))
    }
    pub(crate) fn select_subtitles(&self, id: Option<&str>) -> Result<(), String> {
        self.with_session(|s| s.select_subtitles(id))
    }
    pub(crate) fn add_subtitles(&self, url: &str, title: &str, lang: &str) -> Result<(), String> {
        self.with_session(|s| s.add_subtitles(url, title, lang))
    }
    pub(crate) fn set_subtitles_scale(&self, v: f64) -> Result<(), String> {
        self.with_session(|s| s.set_subtitles_scale(v))
    }
    pub(crate) fn set_subtitles_delay(&self, v: f64) -> Result<(), String> {
        self.with_session(|s| s.set_subtitles_delay(v))
    }

    pub(crate) fn set_scale(&mut self, scale: VideoScale) -> Result<(), String> {
        self.set_preinit(
            |d| d.scale = scale,
            |s| {
                s.apply_scale(scale);
                Ok(())
            },
        )
    }

    pub(crate) fn set_video_enhance(&mut self, shaders: String) {
        self.desired.glsl_shaders = Some(shaders);
        let effective = if self.software_gl == Some(true) {
            ""
        } else {
            self.desired.glsl_shaders.as_deref().unwrap_or("")
        };
        if let Some(session) = self.session.as_ref() {
            let _ = session.apply_video_enhance(effective);
        }
    }

    pub(crate) fn subtitles_vertical_offset(&self) -> f64 {
        self.desired.resolved_subtitles_offset(self.config.as_ref())
    }

    pub(crate) fn set_subtitles_vertical_offset(
        &mut self,
        offset: f64,
    ) -> (f64, bool, Result<(), String>) {
        let clamped = self.desired.set_subtitles_vertical_offset(offset);
        let applied = self.apply_subtitles_position();
        let redraw = matches!(applied, Some(Ok(())));
        (clamped, redraw, applied.unwrap_or(Ok(())))
    }

    pub(crate) fn set_subtitles_clearance(&mut self, clearance: f64) -> bool {
        if !self.desired.set_controls_clearance(clearance) {
            return false;
        }
        matches!(self.apply_subtitles_position(), Some(Ok(())))
    }

    pub(crate) fn apply_settings(&mut self, settings: &PlayerConfig) {
        self.desired
            .sync_subtitles_offset_from_config(self.config.as_ref(), settings);
        self.config = Some(settings.clone());
        if let Some(session) = self.session.as_ref() {
            session.apply_config(settings);
        }
        let _ = self.apply_subtitles_position();
    }

    fn apply_subtitles_position(&self) -> Option<Result<(), String>> {
        let offset = self.subtitles_vertical_offset();
        let clearance = self.desired.controls_clearance;
        self.session
            .as_ref()
            .map(|s| s.apply_subtitles_position(offset, clearance))
    }

    fn effective_desired(&self) -> DesiredSettings {
        let mut desired = self.desired.clone();
        if self.software_gl == Some(true) {
            desired.glsl_shaders = None;
        }
        desired
    }
}
