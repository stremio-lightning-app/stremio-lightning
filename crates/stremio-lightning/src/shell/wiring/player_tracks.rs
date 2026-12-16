//! Player audio and subtitle track UI adapter over `PlayerSession`.

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use super::Wiring;
use crate::screens::player;
use crate::shell;
use crate::shell::player_session::state::track_info_of;
use crate::shell::player_session::ShownTracks;
use crate::PlayerUi;

impl Wiring {
    pub(super) fn player_select_audio(&self, id: String) {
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

    pub(super) fn player_choose_language(&self, language: String) {
        if language.is_empty() {
            self.player_session.set_subtitles_off();
            let _ = self.video.select_subtitles(None);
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
