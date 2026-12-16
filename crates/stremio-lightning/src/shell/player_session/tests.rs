use stremio_core::types::player::VideoScale;

use super::state::SessionState;
use super::PlayerSession;
use crate::plumbing::player::{Status, Track};

fn status_at(time: f64, duration: f64, paused: bool) -> Status {
    Status {
        loaded: true,
        time: Some(time),
        duration: Some(duration),
        paused: Some(paused),
        ..Status::default()
    }
}

fn sub_track(id: &str, lang: &str, selected: bool, external: bool) -> Track {
    Track {
        id: id.to_owned(),
        title: lang.to_owned(),
        language: lang.to_owned(),
        selected,
        external,
    }
}

#[test]
fn tick_throttles_time_reports_tracks_pause_transitions_and_fires_auto_sub_once() {
    let mut state = SessionState::default();
    state.begin_stream("stream-1".into(), 0.0, "contain");

    let mut s1 = status_at(0.4, 120.0, true);
    s1.subtitles = vec![sub_track("1", "eng", false, false)];
    let d1 = state.on_tick(&s1, &[], "eng", "eng");
    assert!(!d1.report_time, "delta < 1.0s should not report");
    assert_eq!(d1.pause_changed, Some(true));
    assert!(!d1.clear_focus_pause);
    assert!(d1.tracks_changed.is_some());
    assert_eq!(d1.auto_select_subtitle, Some(Some("1".into())));

    let mut s2 = status_at(1.2, 120.0, false);
    s2.subtitles = s1.subtitles.clone();
    let d2 = state.on_tick(&s2, &[], "eng", "eng");
    assert!(d2.report_time);
    assert_eq!(d2.pause_changed, Some(false));
    assert!(d2.clear_focus_pause);
    assert!(d2.tracks_changed.is_none());
    assert!(d2.auto_select_subtitle.is_none());
}

#[test]
fn reset_for_close_clears_all_session_and_skip_state_uniformly() {
    let session = PlayerSession::new();
    session.begin_stream("stream-1".into(), 42.0, "cover");
    session.mark_attempted("stream-1".into());
    session.set_browsed_language("jpn".into());
    session.mark_external_subtitle_loaded();
    let _ = session.skip().lock().unwrap().prepare_fetch("ep1", 1200);

    session.reset_for_close();

    assert!(session.loaded_key().is_empty());
    assert_eq!(session.time_and_duration(), (0.0, 0.0));
    assert!(session.should_open_stream("stream-1"));
    assert!(!session.skip().lock().unwrap().has_state().0);
}

#[test]
fn external_subtitle_marks_auto_applied_and_suppresses_auto_override() {
    let mut state = SessionState::default();
    state.begin_stream("stream-2".into(), 0.0, "contain");
    state.mark_external_subtitle_loaded();

    let mut status = status_at(5.0, 600.0, false);
    status.subtitles = vec![sub_track("1", "eng", false, false)];
    let decision = state.on_tick(&status, &[], "eng", "eng");
    assert!(
        decision.auto_select_subtitle.is_none(),
        "local external subtitle must not be overridden by auto-subtitle"
    );
}

#[test]
fn cycle_scale_and_seek_update_playback_consistently() {
    let mut state = SessionState::default();
    assert_eq!(state.cycle_scale(), (VideoScale::Cover, "cover"));
    assert_eq!(state.cycle_scale(), (VideoScale::Fill, "fill"));
    assert_eq!(state.cycle_scale(), (VideoScale::Contain, "contain"));

    state.begin_stream("k".into(), 0.0, "fill");
    let _ = state.on_tick(&status_at(10.0, 300.0, false), &[], "", "");
    let dur = state.record_seek(90.0);
    assert_eq!(dur, 300.0);
    let d = state.on_tick(&status_at(90.4, 300.0, false), &[], "", "");
    assert!(!d.report_time);
}

#[test]
fn mark_attempted_blocks_retry_until_stream_changes_or_closes() {
    let mut state = SessionState::default();
    assert!(state.should_open_stream("bad-stream"));
    state.mark_attempted("bad-stream".into());
    assert!(!state.should_open_stream("bad-stream"));
    assert!(state.should_open_stream("other-stream"));
    state.reset_for_close();
    assert!(state.should_open_stream("bad-stream"));
}
