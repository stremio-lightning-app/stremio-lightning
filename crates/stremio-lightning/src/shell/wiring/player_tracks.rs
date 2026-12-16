//! Player audio and subtitle track UI adapter over `PlayerSession` and active Cast Sessions.

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use super::Wiring;
use crate::plumbing::casting::{CastSubtitleChoice, CastSubtitleStyle};
use crate::screens::player;
use crate::shell;
use crate::shell::player_session::state::track_info_of;
use crate::shell::player_session::ShownTracks;
use crate::PlayerUi;

impl Wiring {
    pub(super) fn player_select_audio(&self, id: String) {
        if self.cast.is_connected() {
            let cast = self.cast.clone();
            std::thread::spawn(move || cast.select_audio_track(id));
            return;
        }
        let _ = self.video.select_audio(&id);
    }

    pub(super) fn emit_tracks(&self, shown: &ShownTracks) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let ui = window.global::<PlayerUi>();
        ui.set_audio_tracks(shell::view::tracks(&shown.audio));
        ui.set_subtitle_languages(ModelRc::new(VecModel::from(
            shown
                .languages
                .iter()
                .map(|(code, label)| crate::LanguageOption {
                    code: code.as_str().into(),
                    label: label.as_str().into(),
                    selected: player::same_language(code, &shown.active_language),
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_subtitle_language(shown.active_language.as_str().into());
        ui.set_subtitle_variants(ModelRc::new(VecModel::from(variants(shown))));
    }

    fn browse_language(&self, language: String) {
        let shown = self.player_session.set_browsed_language(language);
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window
            .global::<PlayerUi>()
            .set_subtitle_variants(ModelRc::new(VecModel::from(variants(&shown))));
    }

    pub(super) fn subtitles_language(&self) -> String {
        let Ok(model) = self.app.runtime().model() else {
            return String::new();
        };
        model
            .ctx
            .profile
            .settings
            .subtitles_language
            .clone()
            .unwrap_or_default()
    }

    pub(super) fn interface_language(&self) -> String {
        let Ok(model) = self.app.runtime().model() else {
            return String::new();
        };
        model.ctx.profile.settings.interface_language.clone()
    }

    fn cast_subtitle_style(&self) -> CastSubtitleStyle {
        let view = self.app.settings().view();
        let cfg = &view.player_config;
        CastSubtitleStyle::from_settings(
            cfg.subtitles_size,
            &cfg.subtitles_text_color,
            &cfg.subtitles_background_color,
            &cfg.subtitles_outline_color,
        )
    }

    pub(super) fn player_choose_language(&self, language: String) {
        if language.is_empty() {
            self.player_session.set_subtitles_off();
            if self.cast.is_connected() {
                if let Some(window) = self.window.upgrade() {
                    window.global::<PlayerUi>().set_subtitles_enabled(false);
                }
                let cast = self.cast.clone();
                std::thread::spawn(move || cast.select_subtitle(None));
            } else {
                let _ = self.video.select_subtitles(None);
            }
        }
        self.browse_language(language);
    }

    pub(super) fn player_choose_subtitles(&self, id: String) {
        let candidate = self
            .app
            .player()
            .view()
            .subtitles
            .iter()
            .find(|subtitle| subtitle.id == id)
            .cloned();
        if self.cast.is_connected() {
            let style = self.cast_subtitle_style();
            let choice = if let Some(candidate) = candidate {
                self.player_session.pick_subtitle(&candidate.language, true);
                Some(CastSubtitleChoice {
                    url: Some(candidate.url.clone()),
                    embedded_index: None,
                    codec: None,
                    name: player::variant_label(&candidate),
                    language: candidate.language,
                    style,
                })
            } else {
                let track = self.player_session.find_shown_subtitle(&id);
                if let Some(track) = track.as_ref() {
                    self.player_session
                        .pick_subtitle(&track.language, track.external);
                }
                Some(CastSubtitleChoice {
                    url: None,
                    embedded_index: id.parse::<usize>().ok(),
                    codec: None,
                    name: track
                        .as_ref()
                        .map_or_else(|| id.clone(), |t| t.title.clone()),
                    language: track.map_or_else(String::new, |t| t.language),
                    style,
                })
            };
            if let Some(window) = self.window.upgrade() {
                window.global::<PlayerUi>().set_subtitles_enabled(true);
            }
            let cast = self.cast.clone();
            std::thread::spawn(move || cast.select_subtitle(choice));
            return;
        }

        if let Some(candidate) = &candidate {
            self.player_session.pick_subtitle(&candidate.language, true);
            let _ = self.video.add_subtitles(
                &candidate.url,
                &player::variant_label(candidate),
                &candidate.language,
            );
            return;
        }
        if let Some(track) = self.player_session.find_shown_subtitle(&id) {
            self.player_session
                .pick_subtitle(&track.language, track.external);
        }
        let _ = self.video.select_subtitles(Some(&id));
    }

    pub(super) fn player_toggle_subtitles(&self) {
        if self.cast.is_connected() {
            let showing = self
                .window
                .upgrade()
                .is_some_and(|w| w.global::<PlayerUi>().get_subtitles_enabled());
            if showing {
                self.player_session.set_subtitles_off();
                if let Some(window) = self.window.upgrade() {
                    window.global::<PlayerUi>().set_subtitles_enabled(false);
                }
                let cast = self.cast.clone();
                std::thread::spawn(move || cast.select_subtitle(None));
            } else if let Some(first) = self.app.player().view().subtitles.first().cloned() {
                self.player_choose_subtitles(first.id);
            }
            return;
        }
        let showing = self
            .video
            .status()
            .subtitles
            .iter()
            .any(|track| track.selected);
        if showing {
            self.player_session.set_subtitles_off();
            let _ = self.video.select_subtitles(None);
        } else {
            let preferred = self.subtitles_language();
            let wanted = self.player_session.choose_subtitle_on_toggle(&preferred);
            let _ = self.video.select_subtitles(wanted.as_deref());
        }
    }

    pub(super) fn player_step_subtitles_size(&self, step: i32) {
        let current = self.video.status().subtitles_scale;
        let next = (current + f64::from(step) * 0.1).clamp(0.2, 3.0);
        let _ = self.video.set_subtitles_scale(next);
    }

    pub(super) fn player_step_subtitles_position(&self, step: i32) {
        let target = self.video.subtitles_vertical_offset() + f64::from(step);
        if let Ok(next) = self.video.set_subtitles_vertical_offset(target) {
            if let Some(w) = self.window.upgrade() {
                w.global::<PlayerUi>().set_subtitles_position(next as f32);
            }
        }
    }

    pub(super) fn player_set_subtitles_clearance(&self, clearance: f32) {
        self.video.set_subtitles_clearance(f64::from(clearance));
    }

    pub(super) fn player_step_subtitles_offset(&self, step: i32) {
        let current = self.video.status().subtitles_delay;
        let next = (current + f64::from(step) * 0.1).clamp(-60.0, 60.0);
        let _ = self.video.set_subtitles_delay(next);
    }
}

fn variants(shown: &ShownTracks) -> Vec<crate::PlayerTrack> {
    let track_infos: Vec<player::TrackInfo> = shown.subtitles.iter().map(track_info_of).collect();
    player::subtitle_rows(&track_infos, &shown.candidates, &shown.browsed_language)
        .into_iter()
        .map(|row| crate::PlayerTrack {
            id: row.id.into(),
            title: row.title.into(),
            language: row.language.into(),
            selected: row.selected,
            external: row.external,
            origin: row.origin.into(),
        })
        .collect()
}

pub(super) fn selected_track_index(tracks: &ModelRc<crate::PlayerTrack>) -> i32 {
    tracks
        .iter()
        .position(|track| track.selected)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}
