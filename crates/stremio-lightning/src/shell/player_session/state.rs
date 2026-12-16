//! Pure, Slint-free state and transition decisions for `PlayerSession`.
//!
//! Consolidates the 8 previously separate player mutexes (`player_loaded`, `player_attempted`,
//! `playback`, `shown_tracks`, `subtitle_choice`, `subtitle_auto`, `browsed_language`,
//! `skip_submit`) under one lock so stream open, 200ms ticks, and teardown stay atomic and
//! unit-testable without Slint or mpv.

use stremio_core::types::player::VideoScale;

use crate::plumbing::player::{Status, Track};
use crate::screens::player::{
    self, auto_subtitle, browsed_language, should_open, Subtitle, SubtitleChoice,
    SubtitleTrackFacts, TrackInfo,
};

/// Where the picture is, as mpv last reported it.
#[derive(Clone, Debug)]
pub(crate) struct Playback {
    pub(crate) time: f64,
    pub(crate) duration: f64,
    pub(crate) sent_time: f64,
    pub(crate) paused: Option<bool>,
    pub(crate) scale: VideoScale,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            time: 0.0,
            duration: 0.0,
            sent_time: 0.0,
            paused: None,
            scale: VideoScale::Contain,
        }
    }
}

/// The track lists the window was last given, so unchanged lists are not re-emitted.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct ShownTracks {
    pub(crate) audio: Vec<Track>,
    pub(crate) subtitles: Vec<Track>,
    pub(crate) candidates: Vec<Subtitle>,
    pub(crate) languages: Vec<(String, String)>,
    pub(crate) active_language: String,
    pub(crate) browsed_language: String,
}

/// Consolidated per-session playback, track, subtitle, and skip-submit state.
#[derive(Default)]
pub(crate) struct SessionState {
    pub(crate) loaded_key: String,
    pub(crate) attempted_key: Option<String>,
    pub(crate) playback: Playback,
    pub(crate) shown_tracks: ShownTracks,
    pub(crate) subtitle_choice: SubtitleChoice,
    pub(crate) subtitle_auto_applied: bool,
    pub(crate) browsed_language: String,
    pub(crate) skip_submit_shown: bool,
}

/// Pure side-effect plan returned by `SessionState::on_tick`.
#[derive(Debug, PartialEq)]
pub(crate) struct TickDecision {
    pub(crate) time: f64,
    pub(crate) duration: f64,
    pub(crate) report_time: bool,
    pub(crate) pause_changed: Option<bool>,
    pub(crate) clear_focus_pause: bool,
    pub(crate) tracks_changed: Option<ShownTracks>,
    pub(crate) auto_select_subtitle: Option<Option<String>>,
    pub(crate) ended: bool,
}

pub(crate) fn track_info_of(track: &Track) -> TrackInfo {
    TrackInfo {
        id: track.id.clone(),
        title: track.title.clone(),
        language: track.language.clone(),
        selected: track.selected,
        external: track.external,
    }
}

impl SessionState {
    pub(crate) fn should_open_stream(&self, key: &str) -> bool {
        should_open(key, &self.loaded_key, self.attempted_key.as_deref())
    }

    pub(crate) fn begin_stream(
        &mut self,
        key: String,
        resume_at: f64,
        scale_str: &str,
    ) -> VideoScale {
        self.loaded_key = key;
        self.subtitle_auto_applied = false;
        self.browsed_language.clear();
        let scale = match scale_str {
            "cover" => VideoScale::Cover,
            "fill" => VideoScale::Fill,
            _ => VideoScale::Contain,
        };
        self.playback = Playback {
            time: resume_at,
            duration: 0.0,
            sent_time: resume_at,
            paused: None,
            scale,
        };
        scale
    }

    pub(crate) fn mark_attempted(&mut self, key: String) {
        self.attempted_key = Some(key);
    }

    /// Unified session reset used by BOTH user-initiated `player_back` and `!data.open`
    /// stream-sync teardown so the two paths can never drift.
    pub(crate) fn reset_for_close(&mut self) {
        self.loaded_key.clear();
        self.attempted_key = None;
        self.browsed_language.clear();
        self.subtitle_auto_applied = false;
        self.shown_tracks = ShownTracks::default();
        self.playback.time = 0.0;
        self.playback.duration = 0.0;
        self.playback.sent_time = 0.0;
        self.playback.paused = None;
    }

    pub(crate) fn on_tick(
        &mut self,
        status: &Status,
        candidates: &[Subtitle],
        preferred_sub_lang: &str,
        interface_lang: &str,
    ) -> TickDecision {
        let active_language = status
            .subtitles
            .iter()
            .find(|track| track.selected)
            .map(|track| track.language.clone())
            .unwrap_or_default();
        let track_infos: Vec<TrackInfo> = status.subtitles.iter().map(track_info_of).collect();
        let shown = ShownTracks {
            audio: status.audio.clone(),
            subtitles: status.subtitles.clone(),
            candidates: candidates.to_vec(),
            languages: player::subtitle_languages(
                &track_infos,
                candidates,
                &[preferred_sub_lang, interface_lang],
            ),
            active_language: active_language.clone(),
            browsed_language: browsed_language(&self.browsed_language, &active_language),
        };
        let tracks_changed = if self.shown_tracks == shown {
            None
        } else {
            self.shown_tracks = shown.clone();
            Some(shown)
        };

        let auto_select_subtitle =
            if status.loaded && !status.subtitles.is_empty() && !self.subtitle_auto_applied {
                self.subtitle_auto_applied = true;
                let facts: Vec<SubtitleTrackFacts> = status
                    .subtitles
                    .iter()
                    .map(|track| SubtitleTrackFacts {
                        id: track.id.clone(),
                        language: track.language.clone(),
                        external: track.external,
                    })
                    .collect();
                Some(auto_subtitle(
                    &facts,
                    &self.subtitle_choice,
                    preferred_sub_lang,
                ))
            } else {
                None
            };

        let was_paused = self.playback.paused;
        let time = status.time.unwrap_or_default();
        let duration = status.duration.unwrap_or_default();
        self.playback.time = time;
        self.playback.duration = duration;
        self.playback.paused = status.paused;

        let report_time =
            status.loaded && status.time.is_some() && (time - self.playback.sent_time).abs() >= 1.0;
        if report_time {
            self.playback.sent_time = time;
        }

        let pause_changed = (status.paused.is_some() && status.paused != was_paused)
            .then(|| status.paused.unwrap_or(false));
        let clear_focus_pause = pause_changed == Some(false);

        TickDecision {
            time,
            duration,
            report_time,
            pause_changed,
            clear_focus_pause,
            tracks_changed,
            auto_select_subtitle,
            ended: status.ended,
        }
    }

    pub(crate) fn record_seek(&mut self, time: f64) -> f64 {
        self.playback.sent_time = time;
        self.playback.duration
    }

    pub(crate) fn cycle_scale(&mut self) -> (VideoScale, &'static str) {
        let next = match self.playback.scale {
            VideoScale::Contain => VideoScale::Cover,
            VideoScale::Cover => VideoScale::Fill,
            VideoScale::Fill => VideoScale::Contain,
        };
        self.playback.scale = next;
        let label = match next {
            VideoScale::Contain => "contain",
            VideoScale::Cover => "cover",
            VideoScale::Fill => "fill",
        };
        (next, label)
    }

    pub(crate) fn set_browsed_language(&mut self, language: String) -> ShownTracks {
        self.browsed_language = language;
        let next = ShownTracks {
            browsed_language: browsed_language(
                &self.browsed_language,
                &self.shown_tracks.active_language,
            ),
            ..self.shown_tracks.clone()
        };
        self.shown_tracks = next.clone();
        next
    }

    pub(crate) fn set_subtitles_off(&mut self) {
        self.subtitle_choice = self.subtitle_choice.clone().off();
    }

    pub(crate) fn pick_subtitle(&mut self, language: &str, external: bool) {
        self.subtitle_choice = SubtitleChoice::picked(language, external);
    }

    pub(crate) fn mark_external_subtitle_loaded(&mut self) {
        self.subtitle_auto_applied = true;
        self.subtitle_choice = SubtitleChoice::picked("Local", true);
    }

    pub(crate) fn choose_subtitle_on_toggle(&self, preferred_sub_lang: &str) -> Option<String> {
        let facts: Vec<SubtitleTrackFacts> = self
            .shown_tracks
            .subtitles
            .iter()
            .map(|track| SubtitleTrackFacts {
                id: track.id.clone(),
                language: track.language.clone(),
                external: track.external,
            })
            .collect();
        auto_subtitle(
            &facts,
            &SubtitleChoice {
                chosen: true,
                enabled: true,
                ..self.subtitle_choice.clone()
            },
            preferred_sub_lang,
        )
    }
}
