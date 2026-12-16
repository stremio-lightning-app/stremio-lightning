use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use super::fake::FakeCastBackend;
use super::{lan, wire, wire_media};
use super::{
    CastDevice, CastEvent, CastLoadRequest, CastPlaybackState, CastProtocol, CastService,
    DEFAULT_RECEIVER_APP_ID,
};

fn sample_device(id: &str, name: &str) -> CastDevice {
    CastDevice {
        id: id.to_owned(),
        name: name.to_owned(),
        model: "Chromecast Ultra".to_owned(),
        host: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
        port: 8009,
        protocol: CastProtocol::Chromecast,
    }
}

#[test]
fn cast_message_frame_round_trips() {
    let msg = wire::launch_msg(DEFAULT_RECEIVER_APP_ID, 7);
    let frame = wire::encode_frame(&msg);
    let len = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    assert_eq!(len, frame.len() - 4);
    let decoded = wire::decode_body(&frame[4..]).expect("valid CastMessage");
    assert_eq!(decoded, msg);
}

#[test]
fn parse_receiver_app_extracts_matching_session_and_transport() {
    let payload = r#"{
        "type": "RECEIVER_STATUS",
        "status": {
            "applications": [
                {"appId": "CC1AD845", "sessionId": "sess-1", "transportId": "web-9"}
            ],
            "volume": {"level": 0.65, "muted": true}
        }
    }"#;
    let app = wire::parse_receiver_app(payload, DEFAULT_RECEIVER_APP_ID).expect("app found");
    assert_eq!(app.session_id, "sess-1");
    assert_eq!(app.transport_id, "web-9");
    assert!(wire::parse_receiver_app(payload, "OTHER").is_none());
    let (vol, muted) = wire_media::parse_receiver_volume(payload).expect("volume parsed");
    assert!((vol - 65.0).abs() < 0.01);
    assert!(muted);
}

#[test]
fn lan_rewrite_replaces_loopback_and_preserves_external_urls() {
    let lan_ip = Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)));
    assert_eq!(
        lan::rewrite_stream_url_with("http://127.0.0.1:11470/abc/0?foo=bar", lan_ip),
        "http://192.168.1.10:11470/abc/0?foo=bar"
    );
    assert_eq!(
        lan::rewrite_stream_url_with("http://localhost:11470/hlsv2/1/master.m3u8", lan_ip),
        "http://192.168.1.10:11470/hlsv2/1/master.m3u8"
    );
    assert_eq!(
        lan::rewrite_stream_url_with("http://[::1]:11470/video.mp4", lan_ip),
        "http://192.168.1.10:11470/video.mp4"
    );
    // Already-reachable HTTP/HTTPS URLs pass through untouched.
    assert_eq!(
        lan::rewrite_stream_url_with("https://cdn.example.com/movie.mp4", lan_ip),
        "https://cdn.example.com/movie.mp4"
    );
    assert_eq!(
        lan::rewrite_stream_url_with("http://192.168.1.25:11470/movie.mp4", lan_ip),
        "http://192.168.1.25:11470/movie.mp4"
    );
}

#[test]
fn parse_network_info_skips_loopback_and_link_local() {
    let json = r#"{"availableInterfaces": ["127.0.0.1", "169.254.10.2", "192.168.0.77"]}"#;
    assert_eq!(
        lan::parse_network_info_ip(json),
        Some(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 77)))
    );
}

#[test]
fn media_status_and_load_wire_helpers_work() {
    let req = CastLoadRequest {
        url: "https://cdn.example.com/film.m3u8".to_owned(),
        title: "Sample Film".to_owned(),
        poster_url: Some("https://cdn.example.com/bg.jpg".to_owned()),
        content_type: wire_media::guess_content_type("https://cdn.example.com/film.m3u8")
            .to_owned(),
        start_time: 42.5,
    };
    assert_eq!(req.content_type, "application/x-mpegurl");
    let msg = wire_media::load_msg("web-9", 3, &req);
    assert_eq!(msg.namespace, wire_media::NS_MEDIA);
    assert!(msg.payload_utf8.contains("\"LOAD\""));
    assert!(msg.payload_utf8.contains("Sample Film"));

    let status_json = r#"{
        "type": "MEDIA_STATUS",
        "status": [{
            "mediaSessionId": 12,
            "playerState": "PLAYING",
            "currentTime": 55.25,
            "media": {"duration": 3600.0}
        }]
    }"#;
    let parsed = wire_media::parse_media_status(status_json, 80.0, false, 0.0).expect("parsed");
    assert_eq!(parsed.media_session_id, 12);
    assert!(parsed.status.loaded);
    assert_eq!(parsed.status.state, CastPlaybackState::Playing);
    assert!((parsed.status.time - 55.25).abs() < 0.01);
    assert!((parsed.status.duration - 3600.0).abs() < 0.01);
}

#[test]
fn on_demand_discovery_leases_start_stop_and_respect_warm_cache() {
    let backend = FakeCastBackend::new();
    let svc = CastService::with_warm_ttl(backend.clone(), Duration::from_secs(60));

    assert_eq!(backend.discovery_starts(), 0);
    assert!(!svc.state().scanning);

    svc.acquire_discovery();
    svc.acquire_discovery();
    assert_eq!(backend.discovery_starts(), 1);
    assert!(svc.state().scanning);

    backend.emit(CastEvent::DeviceFound(sample_device(
        "cc-1",
        "Living Room TV",
    )));
    assert_eq!(svc.state().devices.len(), 1);

    svc.release_discovery();
    assert_eq!(backend.discovery_stops(), 0);
    assert!(svc.state().scanning);

    svc.release_discovery();
    assert_eq!(backend.discovery_stops(), 1);
    assert!(!svc.state().scanning);
    assert_eq!(svc.state().devices.len(), 1);

    svc.acquire_discovery();
    assert_eq!(svc.state().devices.len(), 1);
}

#[test]
fn expired_warm_cache_clears_unconnected_devices_on_next_scan() {
    let backend = FakeCastBackend::new();
    let svc = CastService::with_warm_ttl(backend.clone(), Duration::ZERO);

    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-1", "Bedroom TV")));
    svc.release_discovery();

    std::thread::sleep(Duration::from_millis(2));
    svc.acquire_discovery();
    assert!(svc.state().devices.is_empty());
}

#[test]
fn connect_load_transport_and_disconnect_flow() {
    let backend = FakeCastBackend::new();
    let svc = CastService::new(backend.clone());

    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-2", "Studio TV")));
    svc.connect("cc-2");
    assert!(svc.is_connected());

    svc.load_media(CastLoadRequest {
        url: "https://example.com/video.mp4".to_owned(),
        title: "Test Movie".to_owned(),
        poster_url: None,
        content_type: "video/mp4".to_owned(),
        start_time: 15.0,
    });
    assert_eq!(backend.loaded_requests().len(), 1);
    assert_eq!(svc.state().playback.state, CastPlaybackState::Playing);
    assert!((svc.state().playback.time - 15.0).abs() < 0.01);

    svc.toggle_play_pause();
    assert_eq!(backend.pause_calls(), 1);
    assert_eq!(svc.state().playback.state, CastPlaybackState::Paused);

    svc.toggle_play_pause();
    assert_eq!(backend.play_calls(), 1);
    assert_eq!(svc.state().playback.state, CastPlaybackState::Playing);

    svc.seek(48.0);
    assert_eq!(backend.seek_calls(), vec![48.0]);
    assert!((svc.state().playback.time - 48.0).abs() < 0.01);

    svc.set_volume(70.0);
    svc.toggle_muted();
    assert_eq!(backend.volume_calls(), vec![70.0]);
    assert_eq!(backend.mute_calls(), vec![true]);
    assert!((svc.state().playback.volume - 70.0).abs() < 0.01);
    assert!(svc.state().playback.muted);

    svc.disconnect();
    assert_eq!(backend.disconnect_calls(), 1);
    assert!(!svc.is_connected());
    assert!(!svc.state().playback.loaded);
}

#[test]
fn connect_failure_surfaces_error_and_clears_connecting_state() {
    let backend = FakeCastBackend::new();
    backend.set_fail_connect(Some("device unreachable".to_owned()));
    let svc = CastService::new(backend.clone());

    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-3", "Den TV")));
    svc.connect("cc-3");

    let state = svc.state();
    assert!(state.connected_device.is_none());
    assert!(state.connecting_device_id.is_none());
    assert_eq!(state.error.as_deref(), Some("device unreachable"));
}
