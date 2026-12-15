//! macOS Now Playing backend using `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter`
//! via `objc2-media-player`.

use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_app_kit::NSImage;
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSMutableDictionary, NSNumber, NSSize, NSString,
};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPMediaItemArtwork, MPMediaItemPropertyArtist,
    MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration, MPMediaItemPropertyTitle,
    MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
    MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand,
    MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
    MPSkipIntervalCommandEvent,
};

use super::artwork::ArtworkLoader;
use super::macos_state::{
    build_now_playing_snapshot, sanitize_seek_position, sanitize_skip_interval, MacPlaybackState,
    RemoteCommandFlags, DEFAULT_SKIP_INTERVAL_SECS,
};
use super::{
    CommandHandler, MediaCapabilities, MediaCommand, MediaControlsBackend, MediaMetadata,
    PlaybackStatus, TimelineState,
};

struct SendArtwork(Retained<MPMediaItemArtwork>);

// SAFETY: `MPMediaItemArtwork` is immutable once constructed and only read under `shared`'s mutex.
unsafe impl Send for SendArtwork {}

struct CommandTarget {
    command: Retained<MPRemoteCommand>,
    target: Retained<AnyObject>,
}

// SAFETY: Opaque tokens registered with `MPRemoteCommandCenter` and only removed on `Drop`.
unsafe impl Send for CommandTarget {}

#[derive(Default)]
struct MacOsState {
    active: bool,
    metadata: MediaMetadata,
    status: PlaybackStatus,
    timeline: TimelineState,
    artwork: Option<SendArtwork>,
    artwork_gen: u64,
}

/// Native macOS Media Session backend backed by `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter`.
pub struct MacOsBackend {
    shared: Arc<Mutex<MacOsState>>,
    artwork_loader: ArtworkLoader,
    targets: Vec<CommandTarget>,
}

impl MacOsBackend {
    pub fn new(on_command: CommandHandler) -> Self {
        let targets = register_commands(&on_command);
        apply_command_flags(RemoteCommandFlags::disabled());
        Self {
            shared: Arc::new(Mutex::new(MacOsState::default())),
            artwork_loader: ArtworkLoader::new(),
            targets,
        }
    }
}

impl MediaControlsBackend for MacOsBackend {
    fn set_metadata(&mut self, metadata: &MediaMetadata) {
        let shared_cb = Arc::clone(&self.shared);
        let url_changed_gen =
            self.artwork_loader
                .request(metadata.artwork_url.as_deref(), move |gen, bytes| {
                    let Some(artwork) = build_artwork(&bytes) else {
                        return;
                    };
                    let mut state = shared_cb.lock().unwrap();
                    if state.active && state.artwork_gen == gen {
                        state.artwork = Some(SendArtwork(artwork));
                        publish_now_playing(&state);
                    }
                });

        let mut state = self.shared.lock().unwrap();
        state.active = true;
        state.metadata = metadata.clone();
        if let Some(gen) = url_changed_gen {
            state.artwork_gen = gen;
            state.artwork = None;
        }
        publish_now_playing(&state);
    }

    fn set_playback(&mut self, status: PlaybackStatus, timeline: TimelineState) {
        let mut state = self.shared.lock().unwrap();
        state.active = true;
        state.status = status;
        state.timeline = timeline;
        publish_now_playing(&state);
    }

    fn set_capabilities(&mut self, capabilities: MediaCapabilities) {
        apply_command_flags(RemoteCommandFlags::for_active(capabilities));
    }

    fn set_volume(&mut self, _volume: f64) {}

    fn clear(&mut self) {
        let gen = self.artwork_loader.cancel();
        {
            let mut state = self.shared.lock().unwrap();
            state.active = false;
            state.artwork = None;
            state.artwork_gen = gen;
        }
        clear_now_playing();
        apply_command_flags(RemoteCommandFlags::disabled());
    }
}

impl Drop for MacOsBackend {
    fn drop(&mut self) {
        self.clear();
        for reg in self.targets.drain(..) {
            unsafe { reg.command.removeTarget(Some(&*reg.target)) };
        }
    }
}

fn publish_now_playing(state: &MacOsState) {
    let snap = build_now_playing_snapshot(&state.metadata, state.status, state.timeline);
    let dict = NSMutableDictionary::<NSString, AnyObject>::new();

    unsafe {
        if !snap.title.is_empty() {
            let title = NSString::from_str(&snap.title);
            dict.insert(MPMediaItemPropertyTitle, &*title);
        }
        if let Some(artist) = &snap.artist {
            let artist_ns = NSString::from_str(artist);
            dict.insert(MPMediaItemPropertyArtist, &*artist_ns);
        }
        if let Some(duration) = snap.duration_secs {
            let duration_ns = NSNumber::numberWithDouble(duration);
            dict.insert(MPMediaItemPropertyPlaybackDuration, &*duration_ns);
        }
        let elapsed_ns = NSNumber::numberWithDouble(snap.elapsed_secs);
        dict.insert(MPNowPlayingInfoPropertyElapsedPlaybackTime, &*elapsed_ns);
        let rate_ns = NSNumber::numberWithDouble(snap.playback_rate);
        dict.insert(MPNowPlayingInfoPropertyPlaybackRate, &*rate_ns);
        if let Some(artwork) = &state.artwork {
            dict.insert(MPMediaItemPropertyArtwork, &*artwork.0);
        }

        let info: &NSDictionary<NSString, AnyObject> = &dict;
        let center = MPNowPlayingInfoCenter::defaultCenter();
        center.setNowPlayingInfo(Some(info));
        center.setPlaybackState(match snap.playback_state {
            MacPlaybackState::Playing => MPNowPlayingPlaybackState::Playing,
            MacPlaybackState::Paused => MPNowPlayingPlaybackState::Paused,
            MacPlaybackState::Stopped => MPNowPlayingPlaybackState::Stopped,
        });
    }
}

fn clear_now_playing() {
    unsafe {
        let center = MPNowPlayingInfoCenter::defaultCenter();
        center.setNowPlayingInfo(None);
        center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
    }
}

fn build_artwork(bytes: &[u8]) -> Option<Retained<MPMediaItemArtwork>> {
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    let size = image.size();
    if !size.width.is_finite()
        || !size.height.is_finite()
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return None;
    }
    let block = RcBlock::new(move |_requested: NSSize| NonNull::from(&*image));
    let artwork = unsafe {
        MPMediaItemArtwork::initWithBoundsSize_requestHandler(
            MPMediaItemArtwork::alloc(),
            size,
            &block,
        )
    };
    Some(artwork)
}

fn register_commands(on_command: &CommandHandler) -> Vec<CommandTarget> {
    let mut targets = Vec::with_capacity(9);
    unsafe {
        let center = MPRemoteCommandCenter::sharedCommandCenter();

        for (cmd, media_cmd) in [
            (center.playCommand(), MediaCommand::Play),
            (center.pauseCommand(), MediaCommand::Pause),
            (center.togglePlayPauseCommand(), MediaCommand::PlayPause),
            (center.stopCommand(), MediaCommand::Stop),
            (center.nextTrackCommand(), MediaCommand::Next),
            (center.previousTrackCommand(), MediaCommand::Previous),
        ] {
            let handler = Arc::clone(on_command);
            let block = RcBlock::new(move |_event: NonNull<MPRemoteCommandEvent>| {
                handler(media_cmd);
                MPRemoteCommandHandlerStatus::Success
            });
            let target = cmd.addTargetWithHandler(&block);
            targets.push(CommandTarget {
                command: cmd,
                target,
            });
        }

        let pos_cmd = center.changePlaybackPositionCommand();
        let pos_handler = Arc::clone(on_command);
        let pos_block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
            let pos = unsafe {
                event
                    .as_ref()
                    .downcast_ref::<MPChangePlaybackPositionCommandEvent>()
                    .map(|e| e.positionTime())
            };
            let Some(pos) = pos.and_then(sanitize_seek_position) else {
                return MPRemoteCommandHandlerStatus::CommandFailed;
            };
            pos_handler(MediaCommand::Seek(pos));
            MPRemoteCommandHandlerStatus::Success
        });
        let pos_target = pos_cmd.addTargetWithHandler(&pos_block);
        targets.push(CommandTarget {
            command: pos_cmd.into_super(),
            target: pos_target,
        });

        let interval = NSNumber::numberWithDouble(DEFAULT_SKIP_INTERVAL_SECS);
        let intervals = NSArray::from_slice(&[&*interval]);
        for (skip_cmd, forward) in [
            (center.skipForwardCommand(), true),
            (center.skipBackwardCommand(), false),
        ] {
            skip_cmd.setPreferredIntervals(&intervals);
            let handler = Arc::clone(on_command);
            let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
                let raw = unsafe {
                    event
                        .as_ref()
                        .downcast_ref::<MPSkipIntervalCommandEvent>()
                        .map(|e| e.interval())
                };
                let Some(delta) = raw.and_then(|i| sanitize_skip_interval(i, forward)) else {
                    return MPRemoteCommandHandlerStatus::CommandFailed;
                };
                handler(MediaCommand::SeekBy(delta));
                MPRemoteCommandHandlerStatus::Success
            });
            let target = skip_cmd.addTargetWithHandler(&block);
            targets.push(CommandTarget {
                command: skip_cmd.into_super(),
                target,
            });
        }
    }
    targets
}

fn apply_command_flags(flags: RemoteCommandFlags) {
    unsafe {
        let center = MPRemoteCommandCenter::sharedCommandCenter();
        center.playCommand().setEnabled(flags.play);
        center.pauseCommand().setEnabled(flags.pause);
        center
            .togglePlayPauseCommand()
            .setEnabled(flags.toggle_play_pause);
        center.stopCommand().setEnabled(flags.stop);
        center.nextTrackCommand().setEnabled(flags.next_track);
        center
            .previousTrackCommand()
            .setEnabled(flags.previous_track);
        center
            .changePlaybackPositionCommand()
            .setEnabled(flags.change_playback_position);
        center.skipForwardCommand().setEnabled(flags.skip_forward);
        center.skipBackwardCommand().setEnabled(flags.skip_backward);
    }
}
