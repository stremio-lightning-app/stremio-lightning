//! Pure, cross-platform mapping helpers for Windows SMTC timelines, metadata, rates, and buttons.
//!
//! Kept platform-independent so unit tests verify WinRT conversion invariants on Linux CI as well.

#![cfg_attr(not(any(windows, test)), allow(dead_code))]

use super::{MediaCommand, MediaMetadata, PlaybackStatus, TimelineState, DEFAULT_SEEK_STEP_SECS};

/// WinRT `Windows.Foundation.TimeSpan` uses 100-nanosecond ticks (10,000,000 ticks per second).
pub(crate) const TICKS_PER_SEC: f64 = 10_000_000.0;

// Raw `Windows.Media.SystemMediaTransportControlsButton` enum discriminants.
pub(crate) const SMTC_BUTTON_PLAY: i32 = 0;
pub(crate) const SMTC_BUTTON_PAUSE: i32 = 1;
pub(crate) const SMTC_BUTTON_STOP: i32 = 2;
pub(crate) const SMTC_BUTTON_FAST_FORWARD: i32 = 4;
pub(crate) const SMTC_BUTTON_REWIND: i32 = 5;
pub(crate) const SMTC_BUTTON_NEXT: i32 = 6;
pub(crate) const SMTC_BUTTON_PREVIOUS: i32 = 7;

/// Timeline ticks ready to populate `SystemMediaTransportControlsTimelineProperties`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SmtcTimeline {
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub position_ticks: i64,
    pub min_seek_ticks: i64,
    pub max_seek_ticks: i64,
}

/// Display fields mapped to `VideoDisplayProperties` (`Title` and `Subtitle`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SmtcDisplayFields {
    pub title: String,
    pub subtitle: String,
}

/// Converts seconds to WinRT `TimeSpan` 100-nanosecond ticks, clamping negatives and non-finite inputs.
pub(crate) fn secs_to_ticks(secs: f64) -> i64 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    let scaled = secs * TICKS_PER_SEC;
    if !scaled.is_finite() || scaled >= i64::MAX as f64 {
        return i64::MAX;
    }
    scaled.round() as i64
}

/// Converts WinRT `TimeSpan` 100-nanosecond ticks to non-negative seconds.
pub(crate) fn ticks_to_secs(ticks: i64) -> f64 {
    if ticks <= 0 {
        0.0
    } else {
        (ticks as f64) / TICKS_PER_SEC
    }
}

/// Maps a normalized [`TimelineState`] and seek capability into WinRT timeline ticks.
pub(crate) fn map_timeline(timeline: TimelineState, can_seek: bool) -> SmtcTimeline {
    let end_ticks = timeline.duration_secs.map(secs_to_ticks).unwrap_or(0);
    let raw_pos = secs_to_ticks(timeline.position_secs);
    let position_ticks = if end_ticks > 0 {
        raw_pos.min(end_ticks)
    } else {
        raw_pos
    };
    let max_seek_ticks = if can_seek && end_ticks > 0 {
        end_ticks
    } else {
        0
    };
    SmtcTimeline {
        start_ticks: 0,
        end_ticks,
        position_ticks,
        min_seek_ticks: 0,
        max_seek_ticks,
    }
}

/// Advances a cached playback snapshot by `elapsed_secs` when replaying an active `Playing` session.
pub(crate) fn advance_timeline(
    status: PlaybackStatus,
    timeline: TimelineState,
    elapsed_secs: f64,
) -> TimelineState {
    if status != PlaybackStatus::Playing || !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
        return timeline;
    }
    let rate = clamp_playback_rate(timeline.rate);
    let mut position = timeline.position_secs + elapsed_secs * rate;
    if let Some(duration) = timeline.duration_secs.filter(|d| d.is_finite() && *d > 0.0) {
        position = position.min(duration);
    }
    TimelineState {
        position_secs: position,
        ..timeline
    }
}

/// Maps [`MediaMetadata`] into `VideoDisplayProperties` (`Title` + `Subtitle`).
pub(crate) fn map_display_fields(metadata: &MediaMetadata) -> SmtcDisplayFields {
    SmtcDisplayFields {
        title: metadata.title.clone(),
        subtitle: metadata.artist.clone().unwrap_or_default(),
    }
}

/// Normalizes a relative seek interval, falling back to [`DEFAULT_SEEK_STEP_SECS`].
pub(crate) fn normalized_seek_step(step_secs: f64) -> f64 {
    if step_secs.is_finite() && step_secs > 0.0 {
        step_secs
    } else {
        DEFAULT_SEEK_STEP_SECS
    }
}

/// Maps a raw `SystemMediaTransportControlsButton` discriminant to an inbound [`MediaCommand`].
pub(crate) fn map_button_code(button_raw: i32, seek_step_secs: f64) -> Option<MediaCommand> {
    let step = normalized_seek_step(seek_step_secs);
    match button_raw {
        SMTC_BUTTON_PLAY => Some(MediaCommand::Play),
        SMTC_BUTTON_PAUSE => Some(MediaCommand::Pause),
        SMTC_BUTTON_STOP => Some(MediaCommand::Stop),
        SMTC_BUTTON_FAST_FORWARD => Some(MediaCommand::SeekBy(step)),
        SMTC_BUTTON_REWIND => Some(MediaCommand::SeekBy(-step)),
        SMTC_BUTTON_NEXT => Some(MediaCommand::Next),
        SMTC_BUTTON_PREVIOUS => Some(MediaCommand::Previous),
        _ => None,
    }
}

/// Clamps playback rate to a finite positive value accepted by WinRT `SetPlaybackRate`.
pub(crate) fn clamp_playback_rate(rate: f64) -> f64 {
    if rate.is_finite() && rate > 0.0 {
        rate.clamp(0.1, 16.0)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_conversions_round_trip_and_clamp_edge_cases() {
        assert_eq!(secs_to_ticks(0.0), 0);
        assert_eq!(secs_to_ticks(-5.0), 0);
        assert_eq!(secs_to_ticks(f64::NAN), 0);
        assert_eq!(secs_to_ticks(f64::INFINITY), 0);
        assert_eq!(secs_to_ticks(1.5), 15_000_000);
        assert_eq!(secs_to_ticks(3600.0), 36_000_000_000);
        assert_eq!(secs_to_ticks(1e20), i64::MAX);

        assert_eq!(ticks_to_secs(-100), 0.0);
        assert_eq!(ticks_to_secs(0), 0.0);
        assert!((ticks_to_secs(425_000_000) - 42.5).abs() < 1e-9);
    }

    #[test]
    fn map_timeline_respects_duration_clamping_and_seek_capability() {
        let seekable = map_timeline(
            TimelineState {
                position_secs: 120.0,
                duration_secs: Some(3600.0),
                rate: 1.0,
                is_seek: false,
            },
            true,
        );
        assert_eq!(
            seekable,
            SmtcTimeline {
                start_ticks: 0,
                end_ticks: 36_000_000_000,
                position_ticks: 1_200_000_000,
                min_seek_ticks: 0,
                max_seek_ticks: 36_000_000_000,
            }
        );

        let unseekable = map_timeline(
            TimelineState {
                position_secs: 4000.0,
                duration_secs: Some(3600.0),
                rate: 1.0,
                is_seek: false,
            },
            false,
        );
        assert_eq!(unseekable.position_ticks, 36_000_000_000);
        assert_eq!(unseekable.max_seek_ticks, 0);

        let live = map_timeline(
            TimelineState {
                position_secs: 30.0,
                duration_secs: None,
                rate: 1.0,
                is_seek: false,
            },
            true,
        );
        assert_eq!(live.end_ticks, 0);
        assert_eq!(live.position_ticks, 300_000_000);
        assert_eq!(live.max_seek_ticks, 0);
    }

    #[test]
    fn advance_timeline_interpolates_only_while_playing_and_clamps_to_duration() {
        let base = TimelineState {
            position_secs: 100.0,
            duration_secs: Some(110.0),
            rate: 1.5,
            is_seek: false,
        };
        let playing = advance_timeline(PlaybackStatus::Playing, base, 4.0);
        assert!((playing.position_secs - 106.0).abs() < 1e-9);

        let clamped = advance_timeline(PlaybackStatus::Playing, base, 20.0);
        assert!((clamped.position_secs - 110.0).abs() < 1e-9);

        let paused = advance_timeline(PlaybackStatus::Paused, base, 4.0);
        assert_eq!(paused.position_secs, 100.0);
    }

    #[test]
    fn display_fields_buttons_and_rate_map_cleanly() {
        let ep = map_display_fields(&MediaMetadata {
            title: "Good News About Hell (1x1)".into(),
            artist: Some("Severance".into()),
            artwork_url: None,
        });
        assert_eq!(ep.title, "Good News About Hell (1x1)");
        assert_eq!(ep.subtitle, "Severance");

        let film = map_display_fields(&MediaMetadata {
            title: "Dune: Part Two".into(),
            artist: None,
            artwork_url: None,
        });
        assert_eq!(film.title, "Dune: Part Two");
        assert_eq!(film.subtitle, "");

        assert_eq!(
            map_button_code(SMTC_BUTTON_PLAY, 15.0),
            Some(MediaCommand::Play)
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_PAUSE, 15.0),
            Some(MediaCommand::Pause)
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_STOP, 15.0),
            Some(MediaCommand::Stop)
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_FAST_FORWARD, 15.0),
            Some(MediaCommand::SeekBy(15.0))
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_REWIND, 15.0),
            Some(MediaCommand::SeekBy(-15.0))
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_FAST_FORWARD, 0.0),
            Some(MediaCommand::SeekBy(DEFAULT_SEEK_STEP_SECS))
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_NEXT, 15.0),
            Some(MediaCommand::Next)
        );
        assert_eq!(
            map_button_code(SMTC_BUTTON_PREVIOUS, 15.0),
            Some(MediaCommand::Previous)
        );
        assert_eq!(map_button_code(3, 15.0), None);

        assert_eq!(clamp_playback_rate(1.5), 1.5);
        assert_eq!(clamp_playback_rate(0.0), 1.0);
        assert_eq!(clamp_playback_rate(f64::NAN), 1.0);
        assert_eq!(clamp_playback_rate(100.0), 16.0);
    }
}
