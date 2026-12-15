//! Pure cross-platform state mapping for macOS Now Playing (`MPNowPlayingInfoCenter`)
//! and remote command enablement (`MPRemoteCommandCenter`).

use super::{MediaCapabilities, MediaMetadata, PlaybackStatus, TimelineState};

/// Preferred skip interval (seconds) advertised to macOS Control Center skip controls.
pub(crate) const DEFAULT_SKIP_INTERVAL_SECS: f64 = 10.0;

/// Platform-neutral mirror of `MPNowPlayingPlaybackState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MacPlaybackState {
    Playing,
    Paused,
    Stopped,
}

impl From<PlaybackStatus> for MacPlaybackState {
    fn from(status: PlaybackStatus) -> Self {
        match status {
            PlaybackStatus::Playing => Self::Playing,
            PlaybackStatus::Paused => Self::Paused,
            PlaybackStatus::Stopped => Self::Stopped,
        }
    }
}

/// Resolved values written into `MPNowPlayingInfoCenter.nowPlayingInfo` and `playbackState`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NowPlayingSnapshot {
    pub title: String,
    pub artist: Option<String>,
    pub duration_secs: Option<f64>,
    pub elapsed_secs: f64,
    pub playback_rate: f64,
    pub playback_state: MacPlaybackState,
}

/// Enablement flags for every `MPRemoteCommandCenter` command wired by the macOS backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RemoteCommandFlags {
    pub play: bool,
    pub pause: bool,
    pub toggle_play_pause: bool,
    pub stop: bool,
    pub next_track: bool,
    pub previous_track: bool,
    pub change_playback_position: bool,
    pub skip_forward: bool,
    pub skip_backward: bool,
}

impl RemoteCommandFlags {
    /// Returns the enabled command set for an active playback session.
    pub(crate) fn for_active(capabilities: MediaCapabilities) -> Self {
        Self {
            play: true,
            pause: true,
            toggle_play_pause: true,
            stop: true,
            next_track: capabilities.can_go_next,
            previous_track: capabilities.can_go_previous,
            change_playback_position: capabilities.can_seek,
            skip_forward: capabilities.can_seek,
            skip_backward: capabilities.can_seek,
        }
    }

    /// Returns all commands disabled (used when idle or after `clear()`).
    pub(crate) fn disabled() -> Self {
        Self::default()
    }
}

/// Computes the `MPNowPlayingInfoPropertyPlaybackRate` value.
///
/// macOS advances the Control Center elapsed-time scrubber using this rate, so it must be
/// `0.0` whenever playback is paused or stopped.
pub(crate) fn effective_playback_rate(status: PlaybackStatus, rate: f64) -> f64 {
    match status {
        PlaybackStatus::Playing => {
            if rate.is_finite() && rate > 0.0 {
                rate
            } else {
                1.0
            }
        }
        PlaybackStatus::Paused | PlaybackStatus::Stopped => 0.0,
    }
}

/// Maps Media Session metadata, status, and timeline into a `NowPlayingSnapshot`.
pub(crate) fn build_now_playing_snapshot(
    metadata: &MediaMetadata,
    status: PlaybackStatus,
    timeline: TimelineState,
) -> NowPlayingSnapshot {
    let elapsed_secs = if timeline.position_secs.is_finite() && timeline.position_secs >= 0.0 {
        timeline.position_secs
    } else {
        0.0
    };
    let duration_secs = timeline
        .duration_secs
        .filter(|d| d.is_finite() && *d > 0.0);
    let artist = metadata
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned);

    NowPlayingSnapshot {
        title: metadata.title.clone(),
        artist,
        duration_secs,
        elapsed_secs,
        playback_rate: effective_playback_rate(status, timeline.rate),
        playback_state: MacPlaybackState::from(status),
    }
}

/// Validates an inbound `MPChangePlaybackPositionCommandEvent.positionTime` value.
pub(crate) fn sanitize_seek_position(position_secs: f64) -> Option<f64> {
    position_secs.is_finite().then(|| position_secs.max(0.0))
}

/// Converts an inbound `MPSkipIntervalCommandEvent.interval` into a signed `SeekBy` delta.
pub(crate) fn sanitize_skip_interval(interval_secs: f64, forward: bool) -> Option<f64> {
    if !interval_secs.is_finite() || interval_secs <= 0.0 {
        return None;
    }
    Some(if forward {
        interval_secs
    } else {
        -interval_secs
    })
}
