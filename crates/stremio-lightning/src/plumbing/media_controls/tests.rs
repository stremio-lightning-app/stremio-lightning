use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;

#[derive(Clone, Debug, PartialEq)]
enum SpyEvent {
    Metadata(MediaMetadata),
    Playback(PlaybackStatus, TimelineState),
    Capabilities(MediaCapabilities),
    Volume(f64),
    Clear,
}

#[derive(Clone, Default)]
struct SpyBackend {
    events: Arc<Mutex<Vec<SpyEvent>>>,
}

impl SpyBackend {
    fn push(&self, ev: SpyEvent) {
        self.events.lock().unwrap().push(ev);
    }

    fn take(&self) -> Vec<SpyEvent> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl MediaControlsBackend for SpyBackend {
    fn set_metadata(&mut self, metadata: &MediaMetadata) {
        self.push(SpyEvent::Metadata(metadata.clone()));
    }
    fn set_playback(&mut self, status: PlaybackStatus, timeline: TimelineState) {
        self.push(SpyEvent::Playback(status, timeline));
    }
    fn set_capabilities(&mut self, capabilities: MediaCapabilities) {
        self.push(SpyEvent::Capabilities(capabilities));
    }
    fn set_volume(&mut self, volume: f64) {
        self.push(SpyEvent::Volume(volume));
    }
    fn clear(&mut self) {
        self.push(SpyEvent::Clear);
    }
}

fn sample_input(title: &str, status: PlaybackStatus, pos: f64) -> MediaSessionInput {
    MediaSessionInput {
        metadata: MediaMetadata {
            title: title.to_owned(),
            artist: Some("Severance".to_owned()),
            artwork_url: Some("https://img.example/poster.jpg".to_owned()),
        },
        status,
        position_secs: pos,
        duration_secs: Some(3600.0),
        rate: 1.0,
        capabilities: MediaCapabilities {
            can_go_next: true,
            can_go_previous: true,
            can_seek: true,
            seek_step_secs: 15.0,
        },
        volume: Some(0.8),
        explicit_seek: false,
    }
}

#[test]
fn metadata_and_artwork_follow_stremio_web_and_https_only_rules() {
    let poster = Some("https://img.example/poster.jpg");
    let bg = Some("https://img.example/bg.jpg");
    let logo = Some("https://img.example/logo.png");
    assert_eq!(resolve_artwork_url(poster, bg, logo).as_deref(), poster);
    assert_eq!(
        resolve_artwork_url(Some("http://img.example/p.jpg"), bg, logo).as_deref(),
        bg
    );
    assert_eq!(
        resolve_artwork_url(Some(""), Some("file:///local.png"), logo).as_deref(),
        logo
    );
    assert_eq!(
        resolve_artwork_url(Some("http://only-http.example/p.jpg"), None, None),
        None
    );

    let art = poster.map(str::to_owned);
    let ep = format_metadata(
        "Severance",
        Some("Good News About Hell"),
        Some((1, 1)),
        art.clone(),
    );
    assert_eq!(ep.title, "Good News About Hell (1x1)");
    assert_eq!(ep.artist.as_deref(), Some("Severance"));

    let ep_untitled = format_metadata("Severance", Some("   "), Some((2, 4)), None);
    assert_eq!(ep_untitled.title, "2x4");
    assert_eq!(ep_untitled.artist.as_deref(), Some("Severance"));

    let special = format_metadata("Doctor Who", Some("The Star Beast"), Some((0, 1)), None);
    assert_eq!(special.title, "The Star Beast (SPECIAL 1)");
    assert_eq!(special.artist.as_deref(), Some("Doctor Who"));

    let special_untitled = format_metadata("Doctor Who", None, Some((0, 3)), None);
    assert_eq!(special_untitled.title, "SPECIAL 3");

    let film = format_metadata("Dune: Part Two", Some("Ignored"), None, art);
    assert_eq!(film.title, "Dune: Part Two");
    assert_eq!(film.artist, None);
}

#[test]
fn lifecycle_activates_paused_switches_episodes_without_clear_and_clears_once() {
    let spy = SpyBackend::default();
    let svc = MediaControlsService::with_backend(spy.clone());
    let t0 = Instant::now();

    svc.update_at(sample_input("Pilot (1x1)", PlaybackStatus::Paused, 0.0), t0);
    svc.flush();
    let events = spy.take();
    assert_eq!(events.len(), 4);
    assert!(matches!(events[0], SpyEvent::Metadata(ref m) if m.title == "Pilot (1x1)"));
    assert!(
        matches!(events[1], SpyEvent::Capabilities(c) if (c.seek_step_secs - 15.0).abs() < 1e-6)
    );
    assert!(matches!(events[2], SpyEvent::Playback(PlaybackStatus::Paused, t) if !t.is_seek));
    assert!(matches!(events[3], SpyEvent::Volume(v) if (v - 0.8).abs() < 1e-6));

    // Switching Episodes updates metadata & playback without calling clear() or flagging is_seek.
    svc.update_at(
        sample_input("Half Loop (1x2)", PlaybackStatus::Paused, 0.0),
        t0 + Duration::from_secs(1),
    );
    svc.flush();
    let events = spy.take();
    assert!(!events.iter().any(|e| matches!(e, SpyEvent::Clear)));
    assert!(events
        .iter()
        .any(|e| matches!(e, SpyEvent::Metadata(m) if m.title == "Half Loop (1x2)")));
    assert!(events
        .iter()
        .any(|e| matches!(e, SpyEvent::Playback(PlaybackStatus::Paused, t) if !t.is_seek)));

    svc.clear();
    svc.clear();
    svc.flush();
    assert_eq!(spy.take(), vec![SpyEvent::Clear]);
}

#[test]
fn timeline_throttling_and_is_seek_distinguish_seeks_from_rate_and_can_seek_updates() {
    let spy = SpyBackend::default();
    let svc = MediaControlsService::with_backend(spy.clone());
    let t0 = Instant::now();

    svc.update_at(
        sample_input("Pilot (1x1)", PlaybackStatus::Playing, 10.0),
        t0,
    );
    svc.flush();
    let _ = spy.take();

    // Steady playback ticks within <= 2.0s drift must be throttled out.
    svc.update_at(
        sample_input("Pilot (1x1)", PlaybackStatus::Playing, 11.0),
        t0 + Duration::from_secs(1),
    );
    svc.update_at(
        sample_input("Pilot (1x1)", PlaybackStatus::Playing, 12.5),
        t0 + Duration::from_secs(2),
    );
    svc.flush();
    assert!(spy.take().is_empty());

    // Speed change pushes playback with is_seek = false.
    let mut fast = sample_input("Pilot (1x1)", PlaybackStatus::Playing, 13.0);
    fast.rate = 2.0;
    svc.update_at(fast.clone(), t0 + Duration::from_secs(3));
    svc.flush();
    assert_eq!(
        spy.take(),
        vec![SpyEvent::Playback(
            PlaybackStatus::Playing,
            TimelineState {
                position_secs: 13.0,
                duration_secs: Some(3600.0),
                rate: 2.0,
                is_seek: false,
            }
        )]
    );

    // 2s later at 2.0x -> expected 17.0s, actual 17.0s -> no push.
    fast.position_secs = 17.0;
    svc.update_at(fast.clone(), t0 + Duration::from_secs(5));
    svc.flush();
    assert!(spy.take().is_empty());

    // Drift > 2.0s from interpolated clock pushes with is_seek = true.
    fast.position_secs = 30.0;
    svc.update_at(fast.clone(), t0 + Duration::from_secs(6));
    svc.flush();
    assert!(matches!(
        spy.take().as_slice(),
        [SpyEvent::Playback(PlaybackStatus::Playing, t)] if t.is_seek
    ));

    // Explicit seek pushes with is_seek = true even for tiny delta.
    let mut seeked = fast.clone();
    seeked.position_secs = 30.5;
    seeked.explicit_seek = true;
    svc.update_at(seeked, t0 + Duration::from_secs(6));
    svc.flush();
    assert!(matches!(
        spy.take().as_slice(),
        [SpyEvent::Playback(PlaybackStatus::Playing, t)] if t.is_seek
    ));

    // Duration change pushes with is_seek = false.
    let mut dur_changed = fast.clone();
    dur_changed.position_secs = 32.5;
    dur_changed.duration_secs = Some(4000.0);
    svc.update_at(dur_changed.clone(), t0 + Duration::from_secs(7));
    svc.flush();
    assert!(matches!(
        spy.take().as_slice(),
        [SpyEvent::Playback(PlaybackStatus::Playing, t)] if !t.is_seek
    ));

    // Toggling can_seek pushes Capabilities AND Playback (is_seek = false).
    dur_changed.capabilities.can_seek = false;
    dur_changed.position_secs = 34.5;
    svc.update_at(dur_changed, t0 + Duration::from_secs(8));
    svc.flush();
    assert!(matches!(
        spy.take().as_slice(),
        [SpyEvent::Capabilities(c), SpyEvent::Playback(PlaybackStatus::Playing, t)]
            if !c.can_seek && !t.is_seek
    ));
}

#[test]
fn capabilities_volume_and_command_routing_work_as_expected() {
    let spy = SpyBackend::default();
    let svc = MediaControlsService::with_backend(spy.clone());
    let t0 = Instant::now();

    let mut input = sample_input("Pilot (1x1)", PlaybackStatus::Playing, 0.0);
    input.capabilities.seek_step_secs = 0.0; // non-positive sanitizes to DEFAULT_SEEK_STEP_SECS
    svc.update_at(input.clone(), t0);
    svc.flush();
    assert!(matches!(
        spy.take()[1],
        SpyEvent::Capabilities(c) if (c.seek_step_secs - DEFAULT_SEEK_STEP_SECS).abs() < 1e-6
    ));

    input.capabilities.can_go_next = false;
    svc.update_at(input.clone(), t0 + Duration::from_millis(200));
    svc.flush();
    assert_eq!(
        spy.take(),
        vec![SpyEvent::Capabilities(MediaCapabilities {
            can_go_next: false,
            can_go_previous: true,
            can_seek: true,
            seek_step_secs: DEFAULT_SEEK_STEP_SECS,
        })]
    );

    input.volume = Some(0.5);
    svc.update_at(input, t0 + Duration::from_millis(400));
    svc.flush();
    assert_eq!(spy.take(), vec![SpyEvent::Volume(0.5)]);

    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = received.clone();
    let handler: CommandHandler = Arc::new(move |cmd| sink.lock().unwrap().push(cmd));
    let expected = [
        MediaCommand::Play,
        MediaCommand::Pause,
        MediaCommand::PlayPause,
        MediaCommand::Stop,
        MediaCommand::Seek(42.5),
        MediaCommand::SeekBy(-10.0),
        MediaCommand::Next,
        MediaCommand::Previous,
        MediaCommand::SetVolume(0.75),
        MediaCommand::Raise,
        MediaCommand::Quit,
    ];
    for &cmd in &expected {
        handler(cmd);
    }
    assert_eq!(received.lock().unwrap().as_slice(), expected);
}
