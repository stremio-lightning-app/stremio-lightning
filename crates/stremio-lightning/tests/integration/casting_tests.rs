//! Headless Slint integration tests for Chromecast discovery, Cast picker lifecycle,
//! remote playback/control routing, local <-> Cast handoffs, and `/hlsv2` transcode fallback.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::time::Duration;

use slint::{ComponentHandle, Model};
use stremio_core::models::player::Selected as PlayerSelected;
use stremio_core::runtime::msg::{Action, ActionCtx, ActionLoad};
use stremio_core::runtime::RuntimeAction;
use stremio_core::types::resource::{Stream, StreamSource};
use stremio_lightning::app::AppModelField;
use stremio_lightning::plumbing::casting::fake::FakeCastBackend;
use stremio_lightning::plumbing::casting::{
    transcode, CastDevice, CastEvent, CastProtocol, DEFAULT_RECEIVER_APP_ID,
};
use stremio_lightning::{CastUi, PlayerUi};

use crate::support::ui_driver;

fn temp_dir(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "stremio-lightning-cast-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp data_dir");
    folder
}

fn sample_chromecast(id: &str, name: &str) -> CastDevice {
    CastDevice {
        id: id.to_owned(),
        name: name.to_owned(),
        model: "Chromecast with Google TV".to_owned(),
        host: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 55)),
        port: 8009,
        protocol: CastProtocol::Chromecast,
    }
}

fn pump_until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
        ui_driver::pump(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

fn set_streaming_server_url(booted: &stremio_lightning::Booted, url: &str) {
    let mut settings = booted
        .app
        .runtime()
        .model()
        .expect("model")
        .ctx
        .profile
        .settings
        .clone();
    settings.streaming_server_url = url.parse().expect("valid server url");
    booted.app.runtime().dispatch(RuntimeAction {
        field: None,
        action: Action::Ctx(ActionCtx::UpdateSettings(settings)),
    });
    pump_until("streaming_server_url updated", || {
        booted
            .app
            .runtime()
            .model()
            .is_ok_and(|m| m.ctx.profile.settings.streaming_server_url.as_str() == url)
    });
}

fn dispatch_player_stream(booted: &stremio_lightning::Booted, url: &str) {
    let stream = Stream {
        source: StreamSource::Url {
            url: url.parse().expect("valid stream url"),
        },
        name: Some("1080p".to_owned()),
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    booted.app.runtime().dispatch(RuntimeAction {
        field: Some(AppModelField::Player),
        action: Action::Load(ActionLoad::Player(Box::new(PlayerSelected {
            stream,
            stream_request: None,
            meta_request: None,
            subtitles_path: None,
        }))),
    });
}

#[test]
fn cast_picker_runs_discovery_on_demand_and_projects_connect_disconnect() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("picker");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let ui = booted.window.global::<CastUi>();

    assert_eq!(backend.discovery_starts(), 0);
    assert!(!ui.get_picker_open());
    assert!(!ui.get_scanning());

    ui.invoke_open_picker();
    ui_driver::pump(Duration::from_millis(20));
    assert!(ui.get_picker_open());
    assert_eq!(backend.discovery_starts(), 1);
    assert!(ui.get_scanning());

    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(ui.get_devices().row_count(), 1);
    let row = ui.get_devices().row_data(0).expect("row 0");
    assert_eq!(row.name.as_str(), "Living Room TV");
    assert!(!row.connected);

    ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(
        backend.connected_calls(),
        vec![("cc-living".to_owned(), DEFAULT_RECEIVER_APP_ID.to_owned())]
    );
    assert!(ui.get_connected());
    assert_eq!(ui.get_connected_device_name().as_str(), "Living Room TV");
    assert!(ui.get_devices().row_data(0).expect("row 0").connected);

    ui.invoke_disconnect();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.disconnect_calls(), 1);
    assert!(!ui.get_connected());
    assert_eq!(ui.get_connected_device_name().as_str(), "");

    ui.invoke_close_picker();
    ui_driver::pump(Duration::from_millis(20));
    assert!(!ui.get_picker_open());
    assert_eq!(backend.discovery_stops(), 1);
    assert!(!ui.get_scanning());

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn cast_connect_error_surfaces_in_cast_ui() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    backend.set_fail_connect(Some("TV refused connection".to_owned()));
    let data_dir = temp_dir("error");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let ui = booted.window.global::<CastUi>();

    ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-bed",
        "Bedroom TV",
    )));
    ui_driver::pump(Duration::from_millis(20));

    ui.invoke_connect("cc-bed".into());
    ui_driver::pump(Duration::from_millis(20));
    assert!(!ui.get_connected());
    assert_eq!(ui.get_error().as_str(), "TV refused connection");

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn active_cast_session_loads_video_shows_casting_overlay_and_routes_controls() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("playback");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let cast_ui = booted.window.global::<CastUi>();
    let player_ui = booted.window.global::<PlayerUi>();

    cast_ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    cast_ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));
    assert!(cast_ui.get_connected());

    dispatch_player_stream(&booted, "https://cdn.example.com/movie.mp4");
    pump_until("cast stream load and PlayerUi.loaded", || {
        !backend.loaded_requests().is_empty() && player_ui.get_loaded()
    });

    let loads = backend.loaded_requests();
    assert_eq!(loads.len(), 1);
    assert_eq!(loads[0].url, "https://cdn.example.com/movie.mp4");
    assert!(player_ui.get_loaded());
    assert!(!player_ui.get_paused());
    assert!((player_ui.get_duration() - 120.0).abs() < 0.1);
    assert!(
        ui_driver::texts(&booted.window)
            .iter()
            .any(|t| t == "Casting to Living Room TV"),
        "Player screen should show Casting to <Device> overlay"
    );

    player_ui.invoke_play_pause();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.pause_calls(), 1);
    assert!(player_ui.get_paused());

    player_ui.invoke_seek(45.0);
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.seek_calls(), vec![45.0]);
    assert!((player_ui.get_time() - 45.0).abs() < 0.1);

    player_ui.invoke_set_volume(65.0);
    player_ui.invoke_toggle_muted();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.volume_calls(), vec![65.0]);
    assert_eq!(backend.mute_calls(), vec![true]);
    assert!((player_ui.get_volume() - 65.0).abs() < 0.1);
    assert!(player_ui.get_muted());

    cast_ui.invoke_disconnect();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.disconnect_calls(), 1);
    assert!(!cast_ui.get_connected());
    assert!(booted.window.get_playing());

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn connecting_while_playing_exits_pip_and_hands_off_to_cast_device() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("handoff");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let cast_ui = booted.window.global::<CastUi>();
    let player_ui = booted.window.global::<PlayerUi>();

    dispatch_player_stream(&booted, "https://cdn.example.com/episode.mp4");
    pump_until("local player open and headless mpv error", || {
        booted.window.get_playing() && !player_ui.get_error().is_empty()
    });
    player_ui.set_error("".into());
    player_ui.set_loaded(true);
    player_ui.invoke_toggle_pip();
    assert!(player_ui.get_pip());

    cast_ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    cast_ui.invoke_connect("cc-living".into());
    pump_until("cast connect and handoff load", || {
        cast_ui.get_connected() && !backend.loaded_requests().is_empty()
    });

    assert!(cast_ui.get_connected());
    assert!(!player_ui.get_pip());
    assert_eq!(backend.loaded_requests().len(), 1);
    assert_eq!(
        backend.loaded_requests()[0].url,
        "https://cdn.example.com/episode.mp4"
    );

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn incompatible_mkv_with_offline_stream_server_surfaces_error_on_player_ui() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("offline-transcode");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let cast_ui = booted.window.global::<CastUi>();
    let player_ui = booted.window.global::<PlayerUi>();

    let closed_port = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("ephemeral port");
        listener.local_addr().unwrap().port()
    };
    set_streaming_server_url(&booted, &format!("http://127.0.0.1:{closed_port}/"));

    cast_ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    cast_ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));

    dispatch_player_stream(&booted, "https://cdn.example.com/movie.mkv");
    pump_until("offline stream-server error in PlayerUi", || {
        player_ui.get_error().as_str().contains("stream-server")
    });

    assert!(backend.loaded_requests().is_empty());
    assert!(cast_ui.get_error().as_str().contains("offline"));
    assert!(!player_ui.get_buffering());

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn direct_play_load_error_auto_retries_via_hlsv2_against_local_server() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let listener = TcpListener::bind("127.0.0.1:0").expect("mock server");
    let port = listener.local_addr().unwrap().port();
    let _server_thread = std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        }
    });

    let backend = FakeCastBackend::new();
    backend.set_fail_loads(1, "Cast Device failed to load media.");
    let data_dir = temp_dir("hlsv2-retry");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let cast_ui = booted.window.global::<CastUi>();
    let player_ui = booted.window.global::<PlayerUi>();

    set_streaming_server_url(&booted, &format!("http://127.0.0.1:{port}/"));

    cast_ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    cast_ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));

    dispatch_player_stream(&booted, "https://cdn.example.com/movie.mp4");
    pump_until("hlsv2 fallback load and PlayerUi.loaded", || {
        backend.loaded_requests().len() == 2 && player_ui.get_loaded()
    });

    let loads = backend.loaded_requests();
    assert_eq!(loads[0].url, "https://cdn.example.com/movie.mp4");
    assert!(loads[1].url.contains("/hlsv2/"));
    assert!(loads[1].url.contains("/master.m3u8?mediaURL="));
    assert_eq!(loads[1].content_type, transcode::HLS_CONTENT_TYPE);
    assert!(player_ui.get_error().is_empty());

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn leaving_player_while_casting_shows_mini_bar_and_disconnects_without_reopening_player() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("minibar");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let cast_ui = booted.window.global::<CastUi>();
    let player_ui = booted.window.global::<PlayerUi>();

    cast_ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    cast_ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));

    dispatch_player_stream(&booted, "https://cdn.example.com/movie.mp4");
    pump_until("cast stream loaded", || {
        !backend.loaded_requests().is_empty() && player_ui.get_loaded()
    });
    assert!(booted.window.get_playing());

    // Navigating back from Player keeps remote playback running and reveals mini-bar.
    player_ui.invoke_back();
    ui_driver::pump(Duration::from_millis(20));
    assert!(!booted.window.get_playing());
    assert!(cast_ui.get_connected());
    assert!(cast_ui.get_has_media());
    assert_eq!(backend.stop_media_calls(), 0);
    assert!(
        ui_driver::texts(&booted.window)
            .iter()
            .any(|t| t == "Casting to Living Room TV"),
        "Bottom mini-bar should show Casting to Living Room TV"
    );

    // Mini-bar play/pause controls remote playback.
    cast_ui.invoke_toggle_play_pause();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.pause_calls(), 1);
    assert!(cast_ui.get_paused());

    // Clicking mini-bar reopens Player screen.
    cast_ui.invoke_open_player();
    ui_driver::pump(Duration::from_millis(20));
    assert!(booted.window.get_playing());

    // Back out again and disconnect from mini-bar: Player screen stays closed.
    player_ui.invoke_back();
    ui_driver::pump(Duration::from_millis(20));
    assert!(!booted.window.get_playing());
    cast_ui.invoke_disconnect();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.disconnect_calls(), 1);
    assert!(!cast_ui.get_connected());
    assert!(!booted.window.get_playing());

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn remote_ended_event_and_new_stream_during_cast_session_route_cleanly() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("remote-sync");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let cast_ui = booted.window.global::<CastUi>();
    let player_ui = booted.window.global::<PlayerUi>();

    cast_ui.invoke_open_picker();
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    cast_ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));

    dispatch_player_stream(&booted, "https://cdn.example.com/ep1.mp4");
    pump_until("first cast stream loaded", || {
        backend.loaded_requests().len() == 1 && player_ui.get_loaded()
    });

    // Picking a second stream while casting routes directly to the Cast Device.
    dispatch_player_stream(&booted, "https://cdn.example.com/ep2.mp4");
    pump_until("second cast stream loaded", || {
        backend.loaded_requests().len() == 2
    });
    assert_eq!(
        backend.loaded_requests()[1].url,
        "https://cdn.example.com/ep2.mp4"
    );

    // Remote MediaStatus FINISHED dispatches Ended cleanly.
    backend.emit(CastEvent::MediaStatus(
        stremio_lightning::plumbing::casting::CastMediaStatus {
            loaded: false,
            state: stremio_lightning::plumbing::casting::CastPlaybackState::Idle,
            time: 120.0,
            duration: 120.0,
            volume: 100.0,
            muted: false,
            ended: true,
        },
    ));
    pump_until(
        "player exits after remote ended with no next episode",
        || !booted.window.get_playing(),
    );

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}
