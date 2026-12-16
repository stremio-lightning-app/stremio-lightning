//! Synchronizes remote Cast playback telemetry with `stremio-core` (Continue Watching,
//! Trakt, Next Episode binge-watching), Discord Rich Presence, and OS Media Session.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};

use super::Wiring;
use crate::plumbing::casting::{CastPlaybackState, CastState};
use crate::plumbing::player::Status;
use crate::screens::player;

const PAUSED_UNSET: u8 = 0;
const PAUSED_FALSE: u8 = 1;
const PAUSED_TRUE: u8 = 2;

#[derive(Default)]
pub(crate) struct CastSyncState {
    last_reported_time_ms: AtomicI64,
    last_paused: AtomicU8,
    ended_dispatched: AtomicBool,
}

impl CastSyncState {
    pub(crate) fn reset_for_stream(&self) {
        self.last_reported_time_ms.store(-1, Ordering::Release);
        self.last_paused.store(PAUSED_UNSET, Ordering::Release);
        self.ended_dispatched.store(false, Ordering::Release);
    }
}

impl Wiring {
    pub(crate) fn sync_cast_telemetry(&self, state: &CastState) {
        let Some(dev) = state.connected_device.as_ref() else {
            return;
        };
        let pb = &state.playback;
        let paused = pb.state != CastPlaybackState::Playing;
        let synthetic = Status {
            loaded: pb.loaded,
            buffering: pb.state == CastPlaybackState::Buffering,
            time: Some(pb.time),
            duration: (pb.duration > 0.0).then_some(pb.duration),
            buffered: Some(pb.time),
            paused: Some(paused),
            volume: Some(pb.volume),
            muted: Some(pb.muted),
            eof: pb.ended,
            ..Status::default()
        };

        if pb.loaded || pb.time > 0.0 {
            self.update_discord_playback(&synthetic);
            self.update_media_controls_playback(&synthetic);
        }

        if pb.duration > 0.0 && (pb.loaded || pb.time > 0.0) {
            let now_ms = (pb.time.max(0.0) * 1000.0) as i64;
            let prev_ms = self.cast_sync.last_reported_time_ms.load(Ordering::Acquire);
            if prev_ms < 0 || (now_ms - prev_ms).abs() >= 1000 {
                self.cast_sync
                    .last_reported_time_ms
                    .store(now_ms, Ordering::Release);
                player::time_changed(self.app.runtime(), pb.time, pb.duration, dev.name.clone());
            }
        }

        if pb.loaded {
            let next_paused = if paused { PAUSED_TRUE } else { PAUSED_FALSE };
            let prev = self
                .cast_sync
                .last_paused
                .swap(next_paused, Ordering::AcqRel);
            if prev != next_paused {
                player::paused_changed(self.app.runtime(), paused);
            }
        }

        if pb.ended && !self.cast_sync.ended_dispatched.swap(true, Ordering::AcqRel) {
            self.ended();
        }
    }
}
