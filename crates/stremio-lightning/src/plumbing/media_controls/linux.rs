//! Linux MPRIS2 backend running an `mpris-server` D-Bus service on a background Tokio thread.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use mpris_server::zbus::Result as ZbusResult;
use mpris_server::{PlaybackStatus as MprisStatus, Property, Server, Signal};
use tokio::sync::mpsc::{self, UnboundedSender};

use super::linux_iface::{MprisPlayer, MprisState};
use super::linux_map::{
    clamp_volume, empty_metadata, fallback_bus_suffix, map_playback_status, primary_bus_suffix,
    secs_to_time,
};
use super::{
    CommandHandler, MediaCapabilities, MediaControlsBackend, MediaMetadata, PlaybackStatus,
    TimelineState,
};

enum BackendUpdate {
    Metadata(MediaMetadata),
    Playback {
        status: PlaybackStatus,
        timeline: TimelineState,
    },
    Capabilities(MediaCapabilities),
    Volume(f64),
    Clear,
}

/// Linux MPRIS backend running an `mpris-server` D-Bus service on a background Tokio thread.
pub(crate) struct LinuxBackend {
    tx: UnboundedSender<BackendUpdate>,
}

impl LinuxBackend {
    pub(crate) fn new(on_command: CommandHandler) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = std::thread::Builder::new()
            .name("stremio-mpris".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(run_mpris_server(on_command, rx));
            });
        Self { tx }
    }
}

impl MediaControlsBackend for LinuxBackend {
    fn set_metadata(&mut self, metadata: &MediaMetadata) {
        let _ = self.tx.send(BackendUpdate::Metadata(metadata.clone()));
    }

    fn set_playback(&mut self, status: PlaybackStatus, timeline: TimelineState) {
        let _ = self.tx.send(BackendUpdate::Playback { status, timeline });
    }

    fn set_capabilities(&mut self, capabilities: MediaCapabilities) {
        let _ = self.tx.send(BackendUpdate::Capabilities(capabilities));
    }

    fn set_volume(&mut self, volume: f64) {
        let _ = self.tx.send(BackendUpdate::Volume(clamp_volume(volume)));
    }

    fn clear(&mut self) {
        let _ = self.tx.send(BackendUpdate::Clear);
    }
}

fn playback_seeked_signal(timeline: TimelineState) -> Option<Signal> {
    timeline.is_seek.then(|| Signal::Seeked {
        position: secs_to_time(timeline.position_secs),
    })
}

async fn connect_server(player: MprisPlayer) -> ZbusResult<Server<MprisPlayer>> {
    match Server::new(primary_bus_suffix(), player.clone()).await {
        Ok(server) => Ok(server),
        Err(_) => {
            let fallback = fallback_bus_suffix(std::process::id());
            Server::new(&fallback, player).await
        }
    }
}

async fn run_mpris_server(
    on_command: CommandHandler,
    mut rx: mpsc::UnboundedReceiver<BackendUpdate>,
) {
    let state = Arc::new(Mutex::new(MprisState::default()));
    let player = MprisPlayer {
        state: Arc::clone(&state),
        on_command,
    };
    let Ok(server) = connect_server(player).await else {
        return;
    };

    while let Some(msg) = rx.recv().await {
        apply_update(&server, &state, msg).await;
    }
}

async fn apply_update(
    server: &Server<MprisPlayer>,
    state: &Arc<Mutex<MprisState>>,
    msg: BackendUpdate,
) {
    match msg {
        BackendUpdate::Metadata(meta) => {
            let mpris_meta = {
                let mut s = state.lock().unwrap();
                s.metadata = Some(meta);
                s.mpris_metadata()
            };
            let _ = server
                .properties_changed([
                    Property::Metadata(mpris_meta),
                    Property::CanPlay(true),
                    Property::CanPause(true),
                ])
                .await;
        }
        BackendUpdate::Playback { status, timeline } => {
            let (changed_meta, rate) = {
                let mut s = state.lock().unwrap();
                let dur_changed = s.timeline.duration_secs != timeline.duration_secs;
                s.status = status;
                s.timeline = timeline;
                s.timeline_at = Instant::now();
                let meta = dur_changed.then(|| s.mpris_metadata());
                (meta, s.timeline.rate)
            };
            let mut props = vec![
                Property::PlaybackStatus(map_playback_status(status)),
                Property::Rate(rate),
            ];
            if let Some(meta) = changed_meta {
                props.push(Property::Metadata(meta));
            }
            let _ = server.properties_changed(props).await;
            if let Some(signal) = playback_seeked_signal(timeline) {
                let _ = server.emit(signal).await;
            }
        }
        BackendUpdate::Capabilities(caps) => {
            state.lock().unwrap().capabilities = caps;
            let _ = server
                .properties_changed([
                    Property::CanGoNext(caps.can_go_next),
                    Property::CanGoPrevious(caps.can_go_previous),
                    Property::CanSeek(caps.can_seek),
                ])
                .await;
        }
        BackendUpdate::Volume(vol) => {
            state.lock().unwrap().volume = vol;
            let _ = server.properties_changed([Property::Volume(vol)]).await;
        }
        BackendUpdate::Clear => {
            {
                let mut s = state.lock().unwrap();
                let preserved_vol = s.volume;
                *s = MprisState {
                    volume: preserved_vol,
                    ..MprisState::default()
                };
            }
            let _ = server
                .properties_changed([
                    Property::PlaybackStatus(MprisStatus::Stopped),
                    Property::Metadata(empty_metadata()),
                    Property::CanGoNext(false),
                    Property::CanGoPrevious(false),
                    Property::CanSeek(false),
                    Property::CanPlay(false),
                    Property::CanPause(false),
                ])
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use mpris_server::Time;

    use super::*;

    #[test]
    fn seeked_signal_emitted_only_when_timeline_is_seek() {
        let non_seek = TimelineState {
            position_secs: 42.5,
            duration_secs: Some(3600.0),
            rate: 1.5,
            is_seek: false,
        };
        assert!(playback_seeked_signal(non_seek).is_none());

        let seek = TimelineState {
            is_seek: true,
            ..non_seek
        };
        match playback_seeked_signal(seek) {
            Some(Signal::Seeked { position }) => {
                assert_eq!(position, Time::from_micros(42_500_000));
            }
            other => panic!("expected Signal::Seeked, got {other:?}"),
        }
    }
}
