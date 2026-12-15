//! Pure Media Session state machine handling lifecycle, diffing, and >2.0s timeline throttling.

use std::time::Instant;

use super::{
    MediaCapabilities, MediaControlsBackend, MediaMetadata, MediaSessionInput, PlaybackStatus,
    TimelineState, DEFAULT_SEEK_STEP_SECS,
};

/// Maximum drift (in seconds) from the interpolated playback clock before pushing a timeline sync.
pub const TIMELINE_DRIFT_SECS: f64 = 2.0;

const DURATION_EPSILON_SECS: f64 = 0.5;
const RATE_EPSILON: f64 = 1e-3;
const VOLUME_EPSILON: f64 = 1e-3;
const SEEK_STEP_EPSILON: f64 = 1e-3;

#[derive(Debug, Default)]
pub(crate) struct SessionState {
    active: bool,
    metadata: Option<MediaMetadata>,
    status: Option<PlaybackStatus>,
    timeline: Option<TimelineState>,
    timeline_at: Option<Instant>,
    capabilities: Option<MediaCapabilities>,
    volume: Option<f64>,
}

impl SessionState {
    pub(crate) fn apply(
        &mut self,
        input: &MediaSessionInput,
        now: Instant,
        backend: &mut dyn MediaControlsBackend,
    ) {
        let was_active = self.active;
        let new_capabilities = MediaCapabilities {
            seek_step_secs: sanitize_seek_step(input.capabilities.seek_step_secs),
            ..input.capabilities
        };
        let mut new_timeline = TimelineState {
            position_secs: sanitize_position(input.position_secs),
            duration_secs: sanitize_duration(input.duration_secs),
            rate: sanitize_rate(input.rate),
            is_seek: false,
        };
        let new_volume = input
            .volume
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0));

        let metadata_changed = !was_active || self.metadata.as_ref() != Some(&input.metadata);
        if metadata_changed {
            backend.set_metadata(&input.metadata);
            self.metadata = Some(input.metadata.clone());
        }

        let can_seek_changed = !was_active
            || self
                .capabilities
                .is_none_or(|prev| prev.can_seek != new_capabilities.can_seek);
        let capabilities_changed = !was_active
            || self
                .capabilities
                .is_none_or(|prev| capabilities_differ(prev, new_capabilities));
        if capabilities_changed {
            backend.set_capabilities(new_capabilities);
            self.capabilities = Some(new_capabilities);
        }

        let position_drifted =
            was_active && !metadata_changed && self.position_drifted(&new_timeline, now);
        let is_seek = input.explicit_seek || position_drifted;
        let should_push_playback = !was_active
            || metadata_changed
            || can_seek_changed
            || self.status != Some(input.status)
            || is_seek
            || self.duration_or_rate_changed(&new_timeline);

        if should_push_playback {
            new_timeline.is_seek = is_seek;
            backend.set_playback(input.status, new_timeline);
            self.status = Some(input.status);
            self.timeline = Some(new_timeline);
            self.timeline_at = Some(now);
        }

        if let Some(vol) = new_volume {
            let volume_changed = !was_active
                || self
                    .volume
                    .is_none_or(|prev| (prev - vol).abs() > VOLUME_EPSILON);
            if volume_changed {
                backend.set_volume(vol);
                self.volume = Some(vol);
            }
        }

        self.active = true;
    }

    pub(crate) fn clear(&mut self, backend: &mut dyn MediaControlsBackend) {
        if self.active {
            backend.clear();
        }
        *self = Self::default();
    }

    fn duration_or_rate_changed(&self, next: &TimelineState) -> bool {
        let Some(prev) = self.timeline else {
            return true;
        };
        duration_changed(prev.duration_secs, next.duration_secs)
            || (prev.rate - next.rate).abs() > RATE_EPSILON
    }

    fn position_drifted(&self, next: &TimelineState, now: Instant) -> bool {
        let (Some(prev), Some(prev_at)) = (self.timeline, self.timeline_at) else {
            return false;
        };
        let expected_pos = if self.status == Some(PlaybackStatus::Playing) {
            let elapsed = now.saturating_duration_since(prev_at).as_secs_f64();
            prev.position_secs + elapsed * prev.rate
        } else {
            prev.position_secs
        };
        (next.position_secs - expected_pos).abs() > TIMELINE_DRIFT_SECS
    }
}

fn capabilities_differ(prev: MediaCapabilities, next: MediaCapabilities) -> bool {
    prev.can_go_next != next.can_go_next
        || prev.can_go_previous != next.can_go_previous
        || prev.can_seek != next.can_seek
        || (prev.seek_step_secs - next.seek_step_secs).abs() > SEEK_STEP_EPSILON
}

fn sanitize_seek_step(step: f64) -> f64 {
    if step.is_finite() && step > 0.0 {
        step
    } else {
        DEFAULT_SEEK_STEP_SECS
    }
}

fn sanitize_position(pos: f64) -> f64 {
    if pos.is_finite() && pos >= 0.0 {
        pos
    } else {
        0.0
    }
}

fn sanitize_duration(dur: Option<f64>) -> Option<f64> {
    dur.filter(|d| d.is_finite() && *d > 0.0)
}

fn sanitize_rate(rate: f64) -> f64 {
    if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        1.0
    }
}

fn duration_changed(prev: Option<f64>, next: Option<f64>) -> bool {
    match (prev, next) {
        (None, None) => false,
        (Some(a), Some(b)) => (a - b).abs() > DURATION_EPSILON_SECS,
        _ => true,
    }
}
