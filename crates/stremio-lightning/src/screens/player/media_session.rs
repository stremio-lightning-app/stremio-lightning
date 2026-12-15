//! Pure Media Session projection from `AppModel`, Player `Data`, and mpv `Status`.

use crate::app::AppModel;
use crate::plumbing::media_controls::{
    format_metadata, resolve_artwork_url, MediaCapabilities, MediaSessionInput, PlaybackStatus,
    DEFAULT_SEEK_STEP_SECS,
};
use crate::plumbing::player::Status;

use super::{actions, Data};

/// Converts `Settings.seek_time_duration` (milliseconds) into a positive seek step in seconds.
pub(crate) fn seek_step_secs(seek_time_duration_ms: u32) -> f64 {
    if seek_time_duration_ms == 0 {
        DEFAULT_SEEK_STEP_SECS
    } else {
        f64::from(seek_time_duration_ms) / 1000.0
    }
}

/// Returns whether the current mpv status represents a seekable stream.
pub(crate) fn is_seekable(status: &Status) -> bool {
    status.duration.is_some_and(|d| d > 0.0) && status.time.is_some() && status.paused.is_some()
}

/// Projects the active Player state into a `MediaSessionInput`, or `None` when the Media Session
/// should be cleared (Player closed or in an error state).
pub(crate) fn session_input(
    model: &AppModel,
    data: &Data,
    status: Option<&Status>,
    explicit_seek: bool,
) -> Option<MediaSessionInput> {
    if !data.open || !data.error.is_empty() || status.is_some_and(|s| !s.error.is_empty()) {
        return None;
    }

    let metadata = actions::resolved_meta(model)
        .map(|meta| {
            let video = meta.videos.iter().find(|v| v.id == data.video_id);
            let series_info = video
                .and_then(|v| v.series_info.as_ref())
                .or(model.player.series_info.as_ref())
                .map(|i| (i.season, i.episode));
            let artwork = resolve_artwork_url(
                meta.preview.poster.as_ref().map(|u| u.as_str()),
                meta.preview.background.as_ref().map(|u| u.as_str()),
                meta.preview.logo.as_ref().map(|u| u.as_str()),
            );
            format_metadata(
                &meta.preview.name,
                video.map(|v| v.title.as_str()),
                series_info,
                artwork,
            )
        })
        .unwrap_or_else(|| format_metadata(&data.title, None, None, None));

    let playback_status = match status {
        Some(s) if s.loaded && !s.buffering && s.paused == Some(false) => PlaybackStatus::Playing,
        _ => PlaybackStatus::Paused,
    };
    let can_seek = status.is_some_and(is_seekable);
    let volume = status.and_then(|s| {
        if s.muted == Some(true) {
            Some(0.0)
        } else {
            s.volume.map(|v| (v / 100.0).clamp(0.0, 1.0))
        }
    });

    Some(MediaSessionInput {
        metadata,
        status: playback_status,
        position_secs: status.and_then(|s| s.time).unwrap_or(data.resume_at),
        duration_secs: status.and_then(|s| s.duration).filter(|d| *d > 0.0),
        rate: status.and_then(|s| s.speed).unwrap_or(1.0),
        capabilities: MediaCapabilities {
            can_go_next: data.has_next,
            can_go_previous: data.has_previous || can_seek,
            can_seek,
            seek_step_secs: seek_step_secs(model.ctx.profile.settings.seek_time_duration),
        },
        volume,
        explicit_seek,
    })
}
