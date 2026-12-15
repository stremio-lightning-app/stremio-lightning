//! MPRIS2 `RootInterface` and `PlayerInterface` implementations backed by shared state.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use mpris_server::zbus::{fdo, Result as ZbusResult};
use mpris_server::{
    LoopStatus, Metadata, PlaybackRate, PlaybackStatus as MprisStatus, PlayerInterface,
    RootInterface, Time, TrackId, Volume,
};

use super::linux_map::{
    active_track_id, build_metadata, clamp_volume, empty_metadata, map_playback_status,
    secs_to_time, time_to_secs, APP_ID, IDENTITY,
};
use super::{
    CommandHandler, MediaCapabilities, MediaCommand, MediaMetadata, PlaybackStatus, TimelineState,
};

const MIN_RATE: PlaybackRate = 0.25;
const MAX_RATE: PlaybackRate = 4.0;

#[derive(Debug)]
pub(super) struct MprisState {
    pub(super) metadata: Option<MediaMetadata>,
    pub(super) status: PlaybackStatus,
    pub(super) timeline: TimelineState,
    pub(super) timeline_at: Instant,
    pub(super) capabilities: MediaCapabilities,
    pub(super) volume: f64,
}

impl Default for MprisState {
    fn default() -> Self {
        Self {
            metadata: None,
            status: PlaybackStatus::Stopped,
            timeline: TimelineState::default(),
            timeline_at: Instant::now(),
            capabilities: MediaCapabilities::default(),
            volume: 1.0,
        }
    }
}

impl MprisState {
    pub(super) fn is_active(&self) -> bool {
        self.metadata.is_some()
    }

    pub(super) fn current_position(&self) -> Time {
        let pos = if self.status == PlaybackStatus::Playing {
            let elapsed = self.timeline_at.elapsed().as_secs_f64();
            let projected = self.timeline.position_secs + elapsed * self.timeline.rate;
            match self.timeline.duration_secs {
                Some(dur) if dur.is_finite() && dur > 0.0 => projected.clamp(0.0, dur),
                _ => projected.max(0.0),
            }
        } else {
            self.timeline.position_secs.max(0.0)
        };
        secs_to_time(pos)
    }

    pub(super) fn mpris_metadata(&self) -> Metadata {
        match self.metadata.as_ref() {
            Some(meta) => build_metadata(meta, self.timeline.duration_secs),
            None => empty_metadata(),
        }
    }
}

#[derive(Clone)]
pub(super) struct MprisPlayer {
    pub(super) state: Arc<Mutex<MprisState>>,
    pub(super) on_command: CommandHandler,
}

impl RootInterface for MprisPlayer {
    async fn raise(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Raise);
        Ok(())
    }

    async fn quit(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Quit);
        Ok(())
    }

    async fn can_quit(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_fullscreen(&self, _fullscreen: bool) -> ZbusResult<()> {
        Ok(())
    }

    async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn can_raise(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn has_track_list(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn identity(&self) -> fdo::Result<String> {
        Ok(IDENTITY.to_owned())
    }

    async fn desktop_entry(&self) -> fdo::Result<String> {
        Ok(APP_ID.to_owned())
    }

    async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

impl PlayerInterface for MprisPlayer {
    async fn next(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Next);
        Ok(())
    }

    async fn previous(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Previous);
        Ok(())
    }

    async fn pause(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Pause);
        Ok(())
    }

    async fn play_pause(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::PlayPause);
        Ok(())
    }

    async fn stop(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Stop);
        Ok(())
    }

    async fn play(&self) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::Play);
        Ok(())
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        (self.on_command)(MediaCommand::SeekBy(time_to_secs(offset)));
        Ok(())
    }

    async fn set_position(&self, track_id: TrackId, position: Time) -> fdo::Result<()> {
        if track_id == active_track_id() && position.as_micros() >= 0 {
            (self.on_command)(MediaCommand::Seek(time_to_secs(position)));
        }
        Ok(())
    }

    async fn open_uri(&self, _uri: String) -> fdo::Result<()> {
        Ok(())
    }

    async fn playback_status(&self) -> fdo::Result<MprisStatus> {
        Ok(map_playback_status(self.state.lock().unwrap().status))
    }

    async fn loop_status(&self) -> fdo::Result<LoopStatus> {
        Ok(LoopStatus::None)
    }

    async fn set_loop_status(&self, _loop_status: LoopStatus) -> ZbusResult<()> {
        Ok(())
    }

    async fn rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(self.state.lock().unwrap().timeline.rate)
    }

    async fn set_rate(&self, _rate: PlaybackRate) -> ZbusResult<()> {
        Ok(())
    }

    async fn shuffle(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_shuffle(&self, _shuffle: bool) -> ZbusResult<()> {
        Ok(())
    }

    async fn metadata(&self) -> fdo::Result<Metadata> {
        Ok(self.state.lock().unwrap().mpris_metadata())
    }

    async fn volume(&self) -> fdo::Result<Volume> {
        Ok(self.state.lock().unwrap().volume)
    }

    async fn set_volume(&self, volume: Volume) -> ZbusResult<()> {
        let clamped = clamp_volume(volume);
        self.state.lock().unwrap().volume = clamped;
        (self.on_command)(MediaCommand::SetVolume(clamped));
        Ok(())
    }

    async fn position(&self) -> fdo::Result<Time> {
        Ok(self.state.lock().unwrap().current_position())
    }

    async fn minimum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(MIN_RATE)
    }

    async fn maximum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(MAX_RATE)
    }

    async fn can_go_next(&self) -> fdo::Result<bool> {
        Ok(self.state.lock().unwrap().capabilities.can_go_next)
    }

    async fn can_go_previous(&self) -> fdo::Result<bool> {
        Ok(self.state.lock().unwrap().capabilities.can_go_previous)
    }

    async fn can_play(&self) -> fdo::Result<bool> {
        Ok(self.state.lock().unwrap().is_active())
    }

    async fn can_pause(&self) -> fdo::Result<bool> {
        Ok(self.state.lock().unwrap().is_active())
    }

    async fn can_seek(&self) -> fdo::Result<bool> {
        Ok(self.state.lock().unwrap().capabilities.can_seek)
    }

    async fn can_control(&self) -> fdo::Result<bool> {
        Ok(true)
    }
}
