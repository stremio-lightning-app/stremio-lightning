//! Deep `PlayerSession` orchestrator in `shell/player_session/`.
//!
//! Owns consolidated playback, track/subtitle, and AniSkip session state behind one handle so
//! `Wiring` holds a single `PlayerSession` instead of 10 loose player mutexes, and so stream
//! teardown (`player_back` and `!data.open` sync) shares one unified reset path.

pub(crate) mod state;

use std::sync::{Arc, Mutex};

use stremio_core::types::player::VideoScale;

use crate::plumbing::player::{Status, Track};
use crate::plumbing::skip;
use crate::screens::player::skip::SkipSession;
use crate::screens::player::Subtitle;

pub(crate) use state::{SessionState, ShownTracks, TickDecision};

#[derive(Clone)]
pub(crate) struct PlayerSession {
    state: Arc<Mutex<SessionState>>,
    skip: Arc<Mutex<SkipSession>>,
    skip_client: Arc<skip::SkipClient>,
}

impl Default for PlayerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerSession {
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(SessionState::default())),
            skip: Arc::new(Mutex::new(SkipSession::default())),
            skip_client: Arc::new(skip::SkipClient::new()),
        }
    }

    pub(crate) fn skip(&self) -> &Arc<Mutex<SkipSession>> {
        &self.skip
    }

    pub(crate) fn skip_client(&self) -> &Arc<skip::SkipClient> {
        &self.skip_client
    }

    pub(crate) fn time(&self) -> f64 {
        self.state.lock().unwrap().playback.time
    }

    pub(crate) fn duration(&self) -> f64 {
        self.state.lock().unwrap().playback.duration
    }

    pub(crate) fn time_and_duration(&self) -> (f64, f64) {
        let s = self.state.lock().unwrap();
        (s.playback.time, s.playback.duration)
    }

    pub(crate) fn loaded_key(&self) -> String {
        self.state.lock().unwrap().loaded_key.clone()
    }

    pub(crate) fn skip_submit_shown(&self) -> bool {
        self.state.lock().unwrap().skip_submit_shown
    }

    pub(crate) fn set_skip_submit_shown(&self, shown: bool) {
        self.state.lock().unwrap().skip_submit_shown = shown;
    }

    pub(crate) fn should_open_stream(&self, key: &str) -> bool {
        self.state.lock().unwrap().should_open_stream(key)
    }

    pub(crate) fn begin_stream(&self, key: String, resume_at: f64, scale_str: &str) -> VideoScale {
        self.state
            .lock()
            .unwrap()
            .begin_stream(key, resume_at, scale_str)
    }

    pub(crate) fn mark_attempted(&self, key: String) {
        self.state.lock().unwrap().mark_attempted(key);
    }

    /// Unified state reset for both `player_back` and `!data.open` stream-sync teardown.
    pub(crate) fn reset_for_close(&self) {
        self.state.lock().unwrap().reset_for_close();
        self.skip.lock().unwrap().clear();
    }

    pub(crate) fn on_tick(
        &self,
        status: &Status,
        candidates: &[Subtitle],
        preferred_sub_lang: &str,
        interface_lang: &str,
    ) -> TickDecision {
        self.state
            .lock()
            .unwrap()
            .on_tick(status, candidates, preferred_sub_lang, interface_lang)
    }

    pub(crate) fn record_seek(&self, time: f64) -> f64 {
        self.state.lock().unwrap().record_seek(time)
    }

    pub(crate) fn cycle_scale(&self) -> (VideoScale, &'static str) {
        self.state.lock().unwrap().cycle_scale()
    }

    pub(crate) fn set_browsed_language(&self, language: String) -> ShownTracks {
        self.state.lock().unwrap().set_browsed_language(language)
    }

    pub(crate) fn set_subtitles_off(&self) {
        self.state.lock().unwrap().set_subtitles_off();
    }

    pub(crate) fn pick_subtitle(&self, language: &str, external: bool) {
        self.state.lock().unwrap().pick_subtitle(language, external);
    }

    pub(crate) fn find_shown_subtitle(&self, id: &str) -> Option<Track> {
        self.state
            .lock()
            .unwrap()
            .shown_tracks
            .subtitles
            .iter()
            .find(|t| t.id == id)
            .cloned()
    }

    pub(crate) fn choose_subtitle_on_toggle(&self, preferred_sub_lang: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .choose_subtitle_on_toggle(preferred_sub_lang)
    }

    pub(crate) fn mark_external_subtitle_loaded(&self) {
        self.state.lock().unwrap().mark_external_subtitle_loaded();
    }
}

#[cfg(test)]
mod tests;
