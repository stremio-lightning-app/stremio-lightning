//! AniSkip timing panel, submission, and voting callbacks.

use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, ModelRc, VecModel};

use super::player_skip::sync_skip_overlay;
use super::Wiring;
use crate::plumbing::{logs, skip};
use crate::screens::mods;
use crate::screens::player::skip::{
    error_text, provider_name, validate_submission, SkipPanelData, SkipRowData, SkipSession,
};
use crate::{MainWindow, PlayerUi};

impl Wiring {
    fn current_playhead_for(&self, target_video: Option<&str>) -> f64 {
        if self
            .player_session
            .skip()
            .lock()
            .unwrap()
            .is_for(target_video)
        {
            self.player_session.time()
        } else {
            self.video.status().time.unwrap_or_default()
        }
    }

    pub(super) fn open_skip(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let target_video = self.skip_target().map(|(v, ..)| v);
        let playhead = self.current_playhead_for(target_video.as_deref());
        let panel = self
            .player_session
            .skip()
            .lock()
            .unwrap()
            .open_panel(target_video.as_deref(), playhead);
        apply_skip_panel(&window, &panel);
        self.ask_skip_rates();
    }

    fn ask_skip_rates(&self) {
        let duration = self.player_session.duration();
        if duration <= 0.0 {
            return;
        }
        let Some((video, meta_id, season, episode)) = self.skip_target() else {
            return;
        };
        let length = duration.round() as u64;
        let skip_wanted = self.app.local_settings().read().skip_intros;
        let generation = self.player_session.skip().lock().unwrap().generation;
        let (session, weak, logs_h) = (
            self.player_session.clone(),
            self.window.clone(),
            self.app.logs().clone(),
        );
        self.handle.spawn(async move {
            let key = skip::EpisodeKey {
                meta_id: &meta_id,
                season,
                episode,
                duration,
            };
            let found = session.skip_client().rates(&key).await;
            if !session.skip().lock().unwrap().accept_rates(
                generation,
                &video,
                length,
                false,
                found.clone(),
            ) {
                return;
            }
            let (playhead, duration_now) = session.time_and_duration();
            logs_h.record(
                logs::Source::App,
                "Skip",
                logs::Level::Debug,
                format!("The timing panel asked again: {} row(s)", found.len()),
            );
            let _ = weak.upgrade_in_event_loop(move |window| {
                sync_skip_overlay(&window, &session, generation, duration_now, skip_wanted);
                apply_fetched_skip(&window, session.skip(), &found, playhead);
            });
        });
    }

    pub(super) fn pick_skip_kind(&self, kind: String) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let target_video = self.skip_target().map(|(v, ..)| v);
        let playhead = self.current_playhead_for(target_video.as_deref());
        let panel = self.player_session.skip().lock().unwrap().pick_kind(
            &kind,
            target_video.as_deref(),
            playhead,
        );
        apply_skip_panel(&window, &panel);
    }

    pub(super) fn submit_skip(&self, kind: String, start: String, end: String) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let duration = self.player_session.duration();
        let ui = window.global::<PlayerUi>();
        let validated = match validate_submission(&kind, &start, &end, duration) {
            Ok(v) => v,
            Err(notice) => {
                ui.set_skip_notice(notice.into());
                return;
            }
        };
        let length_key = duration.round() as u64;
        let Some((video, meta_id, season, episode)) = self.skip_target() else {
            ui.set_skip_notice("AniSkip has no show for this video.".into());
            return;
        };
        let (provider, submitter, skip_wanted) = {
            let extras = self.app.local_settings().read();
            (
                provider_name(&extras),
                mods::builtin::submitter(&extras),
                extras.skip_intros,
            )
        };
        let Some(submitter) = submitter else {
            ui.set_skip_notice("Set a submitter ID in AniSkip's settings first.".into());
            return;
        };
        ui.set_skip_notice("Sending…".into());
        let (logs_h, session, weak) = (
            self.app.logs().clone(),
            self.player_session.clone(),
            self.window.clone(),
        );
        let (generation, cache_dur) = {
            let s = session.skip().lock().unwrap();
            (s.generation, s.length.map(|l| l as f64))
        };
        self.handle.spawn(async move {
            let sub = skip::Submission {
                episode: skip::EpisodeKey {
                    meta_id: &meta_id,
                    season,
                    episode,
                    duration: validated.length,
                },
                kind: validated.kind,
                start: validated.start,
                end: validated.end,
                provider: &provider,
                submitter: &submitter,
            };
            match session.skip_client().submit(&sub, cache_dur).await {
                Ok(rate) => {
                    logs_h.record(
                        logs::Source::App,
                        "Skip",
                        logs::Level::Info,
                        format!(
                            "AniSkip keeps {:.1}-{:.1} as {}",
                            validated.start, validated.end, rate.id
                        ),
                    );
                    let Some((new_gen, rows)) = session
                        .skip()
                        .lock()
                        .unwrap()
                        .insert_submitted(generation, &video, length_key, rate)
                    else {
                        return;
                    };
                    let dur_now = session.duration();
                    let _ = weak.upgrade_in_event_loop(move |window| {
                        sync_skip_overlay(&window, &session, new_gen, dur_now, skip_wanted);
                        let ui = window.global::<PlayerUi>();
                        ui.set_skip_rows(to_slint_rows(&rows));
                        ui.set_skip_notice("Sent. Thank you.".into());
                    });
                }
                Err(err) => report_skip_error(
                    &logs_h,
                    &weak,
                    session.skip(),
                    generation,
                    "AniSkip refused a timing",
                    err,
                ),
            }
        });
    }

    pub(super) fn vote_skip(&self, id: String, up: bool) {
        if id.is_empty() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        window
            .global::<PlayerUi>()
            .set_skip_notice("Sending…".into());
        let (logs_h, weak, session) = (
            self.app.logs().clone(),
            self.window.clone(),
            self.player_session.clone(),
        );
        let generation = session.skip().lock().unwrap().generation;
        self.handle.spawn(async move {
            match session.skip_client().vote(&id, up).await {
                Ok(()) => {
                    let verb = if up { "Upvoted" } else { "Downvoted" };
                    logs_h.record(
                        logs::Source::App,
                        "Skip",
                        logs::Level::Info,
                        format!("{verb} {id}"),
                    );
                    let _ = weak.upgrade_in_event_loop(move |window| {
                        if session.skip().lock().unwrap().generation == generation {
                            window
                                .global::<PlayerUi>()
                                .set_skip_notice("Thanks for the vote.".into());
                        }
                    });
                }
                Err(err) => report_skip_error(
                    &logs_h,
                    &weak,
                    session.skip(),
                    generation,
                    "A vote was refused",
                    err,
                ),
            }
        });
    }
}

fn report_skip_error(
    logs_h: &logs::Logs,
    weak: &slint::Weak<MainWindow>,
    skip: &Arc<Mutex<SkipSession>>,
    generation: u64,
    prefix: &str,
    err: skip::SkipError,
) {
    let why = error_text(err);
    logs_h.record(
        logs::Source::App,
        "Skip",
        logs::Level::Error,
        format!("{prefix}: {why}"),
    );
    let skip = Arc::clone(skip);
    let _ = weak.upgrade_in_event_loop(move |window| {
        if skip.lock().unwrap().generation == generation {
            window.global::<PlayerUi>().set_skip_notice(why.into());
        }
    });
}

fn to_slint_rows(rows: &[SkipRowData]) -> ModelRc<crate::SkipRow> {
    ModelRc::new(VecModel::from(
        rows.iter()
            .map(|r| crate::SkipRow {
                label: r.label.into(),
                text: r.text.clone().into(),
                id: r.id.clone().into(),
            })
            .collect::<Vec<_>>(),
    ))
}

fn apply_skip_panel(window: &MainWindow, panel: &SkipPanelData) {
    let ui = window.global::<PlayerUi>();
    ui.set_skip_kind(panel.kind.clone().into());
    ui.set_skip_rows(to_slint_rows(&panel.rows));
    if let Some((start, end)) = &panel.seed {
        ui.set_skip_start(start.clone().into());
        ui.set_skip_end(end.clone().into());
    }
    if panel.clear_notice {
        ui.set_skip_notice("".into());
    }
}

pub(super) fn apply_fetched_skip(
    window: &MainWindow,
    skip: &Mutex<SkipSession>,
    rates: &[skip::Rate],
    playhead: f64,
) {
    let ui = window.global::<PlayerUi>();
    let (start, end) = (
        ui.get_skip_start().to_string(),
        ui.get_skip_end().to_string(),
    );
    let panel = skip
        .lock()
        .unwrap()
        .apply_fetched_panel(rates, playhead, &start, &end);
    apply_skip_panel(window, &panel);
}
