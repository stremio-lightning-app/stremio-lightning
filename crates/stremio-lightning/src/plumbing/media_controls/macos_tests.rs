use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::artwork::{ArtworkData, ArtworkLoader};
use super::macos_state::{
    build_now_playing_snapshot, effective_playback_rate, sanitize_seek_position,
    sanitize_skip_interval, MacPlaybackState, NowPlayingSnapshot, RemoteCommandFlags,
};
use super::{
    MediaCapabilities, MediaMetadata, PlaybackStatus, TimelineState, DEFAULT_SEEK_STEP_SECS,
};

#[test]
fn now_playing_snapshot_maps_playing_paused_stopped_and_trims_artist() {
    let meta = MediaMetadata {
        title: "Good News About Hell (1x1)".into(),
        artist: Some("  Severance  ".into()),
        artwork_url: Some("https://img.example/poster.jpg".into()),
    };
    let timeline = TimelineState {
        position_secs: 125.5,
        duration_secs: Some(3400.0),
        rate: 1.5,
        is_seek: false,
    };

    assert_eq!(
        build_now_playing_snapshot(&meta, PlaybackStatus::Playing, timeline),
        NowPlayingSnapshot {
            title: "Good News About Hell (1x1)".into(),
            artist: Some("Severance".into()),
            duration_secs: Some(3400.0),
            elapsed_secs: 125.5,
            playback_rate: 1.5,
            playback_state: MacPlaybackState::Playing,
        }
    );

    // Paused and Stopped must advertise playback_rate 0.0 so macOS pauses its elapsed clock.
    let paused = build_now_playing_snapshot(&meta, PlaybackStatus::Paused, timeline);
    assert_eq!(paused.playback_rate, 0.0);
    assert_eq!(paused.playback_state, MacPlaybackState::Paused);

    let stopped = build_now_playing_snapshot(&meta, PlaybackStatus::Stopped, timeline);
    assert_eq!(stopped.playback_rate, 0.0);
    assert_eq!(stopped.playback_state, MacPlaybackState::Stopped);
    assert_eq!(effective_playback_rate(PlaybackStatus::Playing, 1.25), 1.25);

    // Blank artist trims to None while preserving pre-sanitized timeline values.
    let film = MediaMetadata {
        title: "Dune: Part Two".into(),
        artist: Some("   ".into()),
        artwork_url: None,
    };
    let snap = build_now_playing_snapshot(&film, PlaybackStatus::Playing, TimelineState::default());
    assert_eq!(snap.artist, None);
    assert_eq!(snap.elapsed_secs, 0.0);
    assert_eq!(snap.duration_secs, None);
    assert_eq!(snap.playback_rate, 1.0);
}

#[test]
fn remote_command_flags_and_inbound_event_sanitizers_work() {
    let active = RemoteCommandFlags::for_active(MediaCapabilities {
        can_go_next: true,
        can_go_previous: false,
        can_seek: true,
        seek_step_secs: 15.0,
    });
    assert!(active.play && active.pause && active.toggle_play_pause && active.stop);
    assert!(active.next_track);
    assert!(!active.previous_track);
    assert!(active.change_playback_position && active.skip_forward && active.skip_backward);

    let unseekable = RemoteCommandFlags::for_active(MediaCapabilities {
        can_go_next: false,
        can_go_previous: true,
        can_seek: false,
        seek_step_secs: DEFAULT_SEEK_STEP_SECS,
    });
    assert!(!unseekable.next_track);
    assert!(unseekable.previous_track);
    assert!(!unseekable.change_playback_position);
    assert!(!unseekable.skip_forward && !unseekable.skip_backward);

    assert_eq!(
        RemoteCommandFlags::disabled(),
        RemoteCommandFlags {
            play: false,
            pause: false,
            toggle_play_pause: false,
            stop: false,
            next_track: false,
            previous_track: false,
            change_playback_position: false,
            skip_forward: false,
            skip_backward: false,
        }
    );

    assert_eq!(sanitize_seek_position(42.5), Some(42.5));
    assert_eq!(sanitize_seek_position(-3.0), Some(0.0));
    assert_eq!(sanitize_seek_position(f64::NAN), None);
    assert_eq!(sanitize_seek_position(f64::INFINITY), None);

    assert_eq!(
        sanitize_skip_interval(DEFAULT_SEEK_STEP_SECS, true),
        Some(10.0)
    );
    assert_eq!(sanitize_skip_interval(15.0, false), Some(-15.0));
    assert_eq!(sanitize_skip_interval(0.0, true), None);
    assert_eq!(sanitize_skip_interval(-5.0, false), None);
    assert_eq!(sanitize_skip_interval(f64::NAN, true), None);
}

#[test]
fn artwork_callback_synchronizes_under_shared_lock_without_dropping_fast_fetches() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let loader = ArtworkLoader::with_fetcher(rt.handle().clone(), |url| {
        Box::pin(async move {
            Ok(ArtworkData {
                url,
                bytes: vec![1, 2, 3, 4],
                content_type: Some("image/png".into()),
            })
        })
    });

    #[derive(Default)]
    struct Shared {
        active: bool,
        artwork_gen: u64,
        delivered: Option<Vec<u8>>,
    }

    let shared = Arc::new(Mutex::new(Shared::default()));
    let (done_tx, done_rx) = std::sync::mpsc::channel();

    {
        // Mirrors MacOsBackend::set_metadata: hold `shared` while calling `loader.request`.
        let mut state = shared.lock().unwrap();
        state.active = true;
        let shared_cb = Arc::clone(&shared);
        let generation = loader
            .request(
                "https://img.example/instant.png",
                move |generation, data| {
                    let mut state = shared_cb.lock().unwrap();
                    if state.active && state.artwork_gen == generation {
                        state.delivered = Some(data.bytes);
                    }
                    let _ = done_tx.send(());
                },
            )
            .unwrap();
        // Even if the spawned task finishes immediately while we still hold the lock,
        // it waits on `shared.lock()` until `artwork_gen` is recorded here.
        std::thread::sleep(Duration::from_millis(20));
        state.artwork_gen = generation;
    }

    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(shared.lock().unwrap().delivered, Some(vec![1, 2, 3, 4]));
}
