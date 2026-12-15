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
use objc2_media_player as mp;

use super::artwork::ArtworkLoader;
use super::macos_state::{
    build_now_playing_snapshot, sanitize_seek_position, sanitize_skip_interval, MacPlaybackState,
    RemoteCommandFlags,
};
use super::{
    CommandHandler, MediaCapabilities, MediaCommand, MediaControlsBackend, MediaMetadata,
    PlaybackStatus, TimelineState, DEFAULT_SEEK_STEP_SECS,
};

struct SendArtwork(Retained<mp::MPMediaItemArtwork>);
// SAFETY: `MPMediaItemArtwork` is immutable once constructed and only read under `shared`'s mutex.
unsafe impl Send for SendArtwork {}

struct CommandTarget {
    command: Retained<mp::MPRemoteCommand>,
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
    pub fn new(handle: tokio::runtime::Handle, on_command: CommandHandler) -> Self {
        let targets = register_commands(&on_command);
        apply_commands(RemoteCommandFlags::disabled(), Some(DEFAULT_SEEK_STEP_SECS));
        Self {
            shared: Arc::new(Mutex::new(MacOsState::default())),
            artwork_loader: ArtworkLoader::new(handle),
            targets,
        }
    }
}

impl MediaControlsBackend for MacOsBackend {
    fn set_metadata(&mut self, metadata: &MediaMetadata) {
        // Hold `shared` across `artwork_loader.request` so a fast async fetch cannot complete
        // and inspect `state.active`/`state.artwork_gen` before we record the new generation.
        let mut state = self.shared.lock().unwrap();
        state.active = true;
        state.metadata = metadata.clone();

        let https_url = metadata
            .artwork_url
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("https://"));

        if let Some(url) = https_url {
            let shared_cb = Arc::clone(&self.shared);
            if let Some(generation) = self.artwork_loader.request(url, move |generation, data| {
                let Some(artwork) = build_artwork(&data.bytes) else {
                    return;
                };
                let mut state = shared_cb.lock().unwrap();
                if state.active && state.artwork_gen == generation {
                    state.artwork = Some(SendArtwork(artwork));
                    publish_now_playing(&state);
                }
            }) {
                state.artwork_gen = generation;
                state.artwork = None;
            }
        } else {
            state.artwork_gen = self.artwork_loader.clear();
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
        apply_commands(
            RemoteCommandFlags::for_active(capabilities),
            Some(capabilities.seek_step_secs),
        );
    }

    fn set_volume(&mut self, _volume: f64) {}

    fn clear(&mut self) {
        {
            let mut state = self.shared.lock().unwrap();
            state.active = false;
            state.artwork = None;
            state.artwork_gen = self.artwork_loader.clear();
        }
        unsafe {
            let center = mp::MPNowPlayingInfoCenter::defaultCenter();
            center.setNowPlayingInfo(None);
            center.setPlaybackState(mp::MPNowPlayingPlaybackState::Stopped);
        }
        apply_commands(RemoteCommandFlags::disabled(), None);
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
            dict.insert(mp::MPMediaItemPropertyTitle, &*title);
        }
        if let Some(artist) = &snap.artist {
            let artist = NSString::from_str(artist);
            dict.insert(mp::MPMediaItemPropertyArtist, &*artist);
        }
        if let Some(duration) = snap.duration_secs {
            let n = NSNumber::numberWithDouble(duration);
            dict.insert(mp::MPMediaItemPropertyPlaybackDuration, &*n);
        }
        let elapsed = NSNumber::numberWithDouble(snap.elapsed_secs);
        dict.insert(mp::MPNowPlayingInfoPropertyElapsedPlaybackTime, &*elapsed);
        let rate = NSNumber::numberWithDouble(snap.playback_rate);
        dict.insert(mp::MPNowPlayingInfoPropertyPlaybackRate, &*rate);
        if let Some(artwork) = &state.artwork {
            dict.insert(mp::MPMediaItemPropertyArtwork, &*artwork.0);
        }

        let info: &NSDictionary<NSString, AnyObject> = &dict;
        let center = mp::MPNowPlayingInfoCenter::defaultCenter();
        center.setNowPlayingInfo(Some(info));
        center.setPlaybackState(match snap.playback_state {
            MacPlaybackState::Playing => mp::MPNowPlayingPlaybackState::Playing,
            MacPlaybackState::Paused => mp::MPNowPlayingPlaybackState::Paused,
            MacPlaybackState::Stopped => mp::MPNowPlayingPlaybackState::Stopped,
        });
    }
}

fn build_artwork(bytes: &[u8]) -> Option<Retained<mp::MPMediaItemArtwork>> {
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    let size = image.size();
    let valid =
        size.width.is_finite() && size.height.is_finite() && size.width > 0.0 && size.height > 0.0;
    if !valid {
        return None;
    }
    let block = RcBlock::new(move |_: NSSize| NonNull::from(&*image));
    Some(unsafe {
        mp::MPMediaItemArtwork::initWithBoundsSize_requestHandler(
            mp::MPMediaItemArtwork::alloc(),
            size,
            &block,
        )
    })
}

fn add_target(
    command: Retained<mp::MPRemoteCommand>,
    on_command: &CommandHandler,
    map: impl Fn(&mp::MPRemoteCommandEvent) -> Option<MediaCommand> + 'static,
) -> CommandTarget {
    let h = Arc::clone(on_command);
    let block = RcBlock::new(move |ev: NonNull<mp::MPRemoteCommandEvent>| {
        match map(unsafe { ev.as_ref() }) {
            Some(cmd) => {
                h(cmd);
                mp::MPRemoteCommandHandlerStatus::Success
            }
            None => mp::MPRemoteCommandHandlerStatus::CommandFailed,
        }
    });
    let target = unsafe { command.addTargetWithHandler(&block) };
    CommandTarget { command, target }
}

fn register_commands(on_command: &CommandHandler) -> Vec<CommandTarget> {
    let center = unsafe { mp::MPRemoteCommandCenter::sharedCommandCenter() };
    let mut targets = Vec::with_capacity(9);
    for (cmd, media_cmd) in [
        (unsafe { center.playCommand() }, MediaCommand::Play),
        (unsafe { center.pauseCommand() }, MediaCommand::Pause),
        (
            unsafe { center.togglePlayPauseCommand() },
            MediaCommand::PlayPause,
        ),
        (unsafe { center.stopCommand() }, MediaCommand::Stop),
        (unsafe { center.nextTrackCommand() }, MediaCommand::Next),
        (
            unsafe { center.previousTrackCommand() },
            MediaCommand::Previous,
        ),
    ] {
        targets.push(add_target(cmd, on_command, move |_| Some(media_cmd)));
    }

    let pos_cmd = unsafe { center.changePlaybackPositionCommand() }.into_super();
    targets.push(add_target(pos_cmd, on_command, |ev| {
        let raw = ev
            .downcast_ref::<mp::MPChangePlaybackPositionCommandEvent>()
            .map(|e| unsafe { e.positionTime() })?;
        sanitize_seek_position(raw).map(MediaCommand::Seek)
    }));

    for (skip_cmd, forward) in [
        (unsafe { center.skipForwardCommand() }.into_super(), true),
        (unsafe { center.skipBackwardCommand() }.into_super(), false),
    ] {
        targets.push(add_target(skip_cmd, on_command, move |ev| {
            let raw = ev
                .downcast_ref::<mp::MPSkipIntervalCommandEvent>()
                .map(|e| unsafe { e.interval() })?;
            sanitize_skip_interval(raw, forward).map(MediaCommand::SeekBy)
        }));
    }
    targets
}

fn apply_commands(flags: RemoteCommandFlags, skip_step_secs: Option<f64>) {
    unsafe {
        let c = mp::MPRemoteCommandCenter::sharedCommandCenter();
        if let Some(step) = skip_step_secs {
            let n = NSNumber::numberWithDouble(step);
            let intervals = NSArray::from_slice(&[&*n]);
            c.skipForwardCommand().setPreferredIntervals(&intervals);
            c.skipBackwardCommand().setPreferredIntervals(&intervals);
        }
        c.playCommand().setEnabled(flags.play);
        c.pauseCommand().setEnabled(flags.pause);
        c.togglePlayPauseCommand()
            .setEnabled(flags.toggle_play_pause);
        c.stopCommand().setEnabled(flags.stop);
        c.nextTrackCommand().setEnabled(flags.next_track);
        c.previousTrackCommand().setEnabled(flags.previous_track);
        c.changePlaybackPositionCommand()
            .setEnabled(flags.change_playback_position);
        c.skipForwardCommand().setEnabled(flags.skip_forward);
        c.skipBackwardCommand().setEnabled(flags.skip_backward);
    }
}
