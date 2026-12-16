use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::fake::FakeCastBackend;
use super::subtitles::{self, CastSubtitleChoice, CastSubtitleStyle};
use super::transcode::{
    self, MetadataDecision, PlaybackRoute, ProbeInfo, ProbeOutcome, StreamProber,
};
use super::{lan, wire, wire_media};
use super::{
    CastDevice, CastEvent, CastLoadRequest, CastPlaybackState, CastProtocol, CastService,
    StreamMetadata, DEFAULT_RECEIVER_APP_ID,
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

fn load_req(url: &str) -> CastLoadRequest {
    CastLoadRequest {
        url: url.to_owned(),
        title: "Test Movie".to_owned(),
        poster_url: None,
        content_type: wire_media::guess_content_type(url).to_owned(),
        start_time: 15.0,
        metadata: StreamMetadata::default(),
        server_base_url: Some("http://127.0.0.1:11470/".to_owned()),
        subtitle: None,
    }
}

struct FakeProber {
    reachable: bool,
    outcome: Mutex<ProbeOutcome>,
    probe_calls: AtomicUsize,
}

impl FakeProber {
    fn new(reachable: bool, outcome: ProbeOutcome) -> Arc<Self> {
        Arc::new(Self {
            reachable,
            outcome: Mutex::new(outcome),
            probe_calls: AtomicUsize::new(0),
        })
    }

    fn probe_calls(&self) -> usize {
        self.probe_calls.load(Ordering::Acquire)
    }
}

impl StreamProber for FakeProber {
    fn probe(&self, _server_base_url: &str, _media_url: &str) -> ProbeOutcome {
        self.probe_calls.fetch_add(1, Ordering::AcqRel);
        self.outcome.lock().unwrap().clone()
    }

    fn is_server_reachable(&self, _server_base_url: &str) -> bool {
        self.reachable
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
fn media_status_load_and_error_wire_helpers_work() {
    let mut req = load_req("https://cdn.example.com/film.m3u8");
    req.title = "Sample Film".to_owned();
    req.poster_url = Some("https://cdn.example.com/bg.jpg".to_owned());
    req.start_time = 42.5;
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
    assert!(wire_media::parse_media_load_error(status_json).is_none());

    let load_failed = r#"{"type": "LOAD_FAILED", "detailedErrorCode": 104}"#;
    assert!(wire_media::parse_media_load_error(load_failed)
        .unwrap()
        .contains("104"));
    assert!(wire_media::parse_media_load_error(r#"{"type": "INVALID_REQUEST"}"#).is_some());
    let idle_err = r#"{
        "type": "MEDIA_STATUS",
        "status": [{"mediaSessionId": 12, "playerState": "IDLE", "idleReason": "ERROR"}]
    }"#;
    assert!(wire_media::parse_media_load_error(idle_err).is_some());
}

#[test]
fn transcode_decision_matrix_classifies_metadata_and_codecs() {
    let empty = StreamMetadata::default();
    assert_eq!(
        transcode::classify_metadata("https://cdn.example.com/video.mp4", &empty),
        MetadataDecision::DirectPlay
    );
    assert_eq!(
        transcode::classify_metadata("https://cdn.example.com/video.webm", &empty),
        MetadataDecision::DirectPlay
    );
    assert_eq!(
        transcode::classify_metadata("https://cdn.example.com/master.m3u8", &empty),
        MetadataDecision::DirectPlay
    );
    assert_eq!(
        transcode::classify_metadata("https://cdn.example.com/video.mkv", &empty),
        MetadataDecision::Transcode
    );
    assert_eq!(
        transcode::classify_metadata("http://127.0.0.1:11470/abcdef/0", &empty),
        MetadataDecision::Unknown
    );

    let mkv_meta = StreamMetadata {
        filename: Some("Movie.2025.1080p.WEB-DL.mkv".to_owned()),
        ..Default::default()
    };
    assert_eq!(
        transcode::classify_metadata("http://127.0.0.1:11470/abcdef/0", &mkv_meta),
        MetadataDecision::Transcode
    );

    for hint in ["DDP5.1", "AC3", "EAC3", "DTS-HD", "TrueHD", "x265", "HEVC"] {
        let meta = StreamMetadata {
            filename: Some(format!("Movie.1080p.{hint}.mp4")),
            ..Default::default()
        };
        assert_eq!(
            transcode::classify_metadata("https://cdn.example.com/video.mp4", &meta),
            MetadataDecision::Transcode,
            "expected transcode for codec hint {hint}"
        );
    }
}

#[test]
fn probe_json_classification_handles_stream_server_and_ffprobe_shapes() {
    let mp4_h264_aac = r#"{
        "format": {"name": "mov,mp4,m4a,3gp,3g2,mj2"},
        "streams": [
            {"track": "video", "codec": "h264"},
            {"track": "audio", "codec": "aac"}
        ]
    }"#;
    let info = transcode::parse_probe_json(mp4_h264_aac).expect("parsed");
    assert_eq!(transcode::classify_probe(&info), PlaybackRoute::DirectPlay);

    let webm_vp9_mp3 = r#"{
        "format": {"name": "matroska,webm"},
        "streams": [
            {"track": "video", "codec": "vp9"},
            {"track": "audio", "codec": "mp3"}
        ]
    }"#;
    let info = transcode::parse_probe_json(webm_vp9_mp3).expect("parsed");
    assert_eq!(transcode::classify_probe(&info), PlaybackRoute::DirectPlay);

    let mkv_h264_aac = r#"{
        "format": {"name": "matroska,webm"},
        "streams": [
            {"track": "video", "codec": "h264"},
            {"track": "audio", "codec": "aac"}
        ]
    }"#;
    let info = transcode::parse_probe_json(mkv_h264_aac).expect("parsed");
    assert_eq!(transcode::classify_probe(&info), PlaybackRoute::Transcode);

    for bad_audio in ["ac3", "eac3", "dts"] {
        let ffprobe_shape = format!(
            r#"{{
                "format": {{"format_name": "mov,mp4,m4a,3gp,3g2,mj2"}},
                "streams": [
                    {{"codec_type": "video", "codec_name": "h264"}},
                    {{"codec_type": "audio", "codec_name": "{bad_audio}"}}
                ]
            }}"#
        );
        let info = transcode::parse_probe_json(&ffprobe_shape).expect("parsed");
        assert_eq!(
            transcode::classify_probe(&info),
            PlaybackRoute::Transcode,
            "expected transcode for audio codec {bad_audio}"
        );
    }
}

#[test]
fn hlsv2_url_builder_rewrites_server_to_lan_ip() {
    let lan_ip = Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)));
    let url = transcode::build_hlsv2_url_with(
        "http://127.0.0.1:11470/",
        "http://127.0.0.1:11470/abcdef/0",
        lan_ip,
    )
    .expect("hlsv2 url");
    assert!(url.starts_with("http://192.168.1.10:11470/hlsv2/"));
    assert!(url.contains("/master.m3u8?mediaURL=http%3A%2F%2F127.0.0.1%3A11470%2Fabcdef%2F0"));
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

    svc.load_media(load_req("https://example.com/video.mp4"));
    assert_eq!(backend.loaded_requests().len(), 1);
    assert_eq!(
        backend.loaded_requests()[0].url,
        "https://example.com/video.mp4"
    );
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
fn probe_and_metadata_route_incompatible_streams_through_hlsv2() {
    let backend = FakeCastBackend::new();
    let prober = FakeProber::new(
        true,
        ProbeOutcome::Probed(ProbeInfo {
            container: Some("mov,mp4,m4a,3gp,3g2,mj2".to_owned()),
            video_codecs: vec!["h264".to_owned()],
            audio_codecs: vec!["ac3".to_owned()],
        }),
    );
    let svc = CastService::with_prober(backend.clone(), prober.clone(), Duration::from_secs(30));
    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-4", "Office TV")));
    svc.connect("cc-4");

    // Compatible MP4 skips /probe and /hlsv2.
    svc.load_media(load_req("https://cdn.example.com/direct.mp4"));
    assert_eq!(prober.probe_calls(), 0);
    assert_eq!(
        backend.loaded_requests()[0].url,
        "https://cdn.example.com/direct.mp4"
    );

    // Extensionless URL triggers /probe; AC3 audio routes via /hlsv2.
    svc.load_media(load_req("http://127.0.0.1:11470/abcdef/0"));
    assert_eq!(prober.probe_calls(), 1);
    let probed_load = &backend.loaded_requests()[1];
    assert!(probed_load.url.contains("/hlsv2/"));
    assert!(probed_load.url.contains("/master.m3u8?mediaURL="));
    assert_eq!(probed_load.content_type, transcode::HLS_CONTENT_TYPE);
}

#[test]
fn direct_play_load_error_retries_once_via_hlsv2_before_surfacing_error() {
    let backend = FakeCastBackend::new();
    let prober = FakeProber::new(true, ProbeOutcome::Unavailable);
    let svc = CastService::with_prober(backend.clone(), prober, Duration::from_secs(30));
    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-5", "Living TV")));
    svc.connect("cc-5");

    // Single direct-play failure succeeds on automatic /hlsv2 retry.
    backend.set_fail_loads(1, "Cast Device failed to load media (code 104).");
    svc.load_media(load_req("https://cdn.example.com/movie.mp4"));
    let loads = backend.loaded_requests();
    assert_eq!(loads.len(), 2);
    assert_eq!(loads[0].url, "https://cdn.example.com/movie.mp4");
    assert!(loads[1].url.contains("/hlsv2/"));
    assert_eq!(loads[1].content_type, transcode::HLS_CONTENT_TYPE);
    assert_eq!(svc.state().playback.state, CastPlaybackState::Playing);
    assert!(svc.state().error.is_none());

    // Failure on both direct-play and /hlsv2 retry surfaces the error without looping.
    backend.set_fail_loads(2, "Cast Device failed to load media (code 104).");
    svc.load_media(load_req("https://cdn.example.com/broken.mp4"));
    let loads = backend.loaded_requests();
    assert_eq!(loads.len(), 4);
    assert!(loads[3].url.contains("/hlsv2/"));
    assert_eq!(svc.state().playback.state, CastPlaybackState::Idle);
    assert_eq!(
        svc.state().error.as_deref(),
        Some("Cast Device failed to load media (code 104).")
    );
}

#[test]
fn offline_stream_server_reports_clear_error_when_transcoding_is_required() {
    let backend = FakeCastBackend::new();
    let prober = FakeProber::new(false, ProbeOutcome::ServerOffline("refused".to_owned()));
    let svc = CastService::with_prober(backend.clone(), prober, Duration::from_secs(30));
    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-6", "Lounge TV")));
    svc.connect("cc-6");

    svc.load_media(load_req("https://cdn.example.com/movie.mkv"));
    assert!(backend.loaded_requests().is_empty());
    let err = svc.state().error.expect("offline error");
    assert!(err.contains("stream-server is offline"));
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

#[test]
fn subtitle_webvtt_url_and_text_track_style_mapping_work() {
    let lan_ip = Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)));
    let vtt = subtitles::build_webvtt_url_with(
        "http://127.0.0.1:11470/",
        "https://subs.example.com/en.srt",
        lan_ip,
    )
    .expect("vtt url");
    assert_eq!(
        vtt,
        "http://192.168.1.10:11470/subtitles.vtt?from=https%3A%2F%2Fsubs.example.com%2Fen.srt"
    );

    let style = CastSubtitleStyle::from_settings(150, "#FFFFFF00", "#80000000", "#FF000000");
    assert!((style.font_scale - 1.5).abs() < 0.01);
    assert_eq!(style.foreground_color, "#FFFF00FF");
    assert_eq!(style.background_color, "#00000080");
    assert_eq!(style.edge_color, "#000000FF");
    assert_eq!(style.edge_type, "OUTLINE");
}

#[test]
fn subtitle_sidecar_disable_image_burn_in_and_audio_switch_preserve_position() {
    let backend = FakeCastBackend::new();
    let prober = FakeProber::new(true, ProbeOutcome::Unavailable);
    let svc = CastService::with_prober(backend.clone(), prober, Duration::from_secs(30));
    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-sub", "Den TV")));
    svc.connect("cc-sub");

    svc.load_media(load_req("https://cdn.example.com/movie.mp4"));
    svc.seek(95.0);

    // Selecting a text subtitle on direct-play loads sidecar WebVTT track at current position.
    svc.select_subtitle(Some(CastSubtitleChoice {
        url: Some("https://subs.example.com/en.srt".to_owned()),
        embedded_index: None,
        codec: Some("subrip".to_owned()),
        name: "English".to_owned(),
        language: "eng".to_owned(),
        style: CastSubtitleStyle::default(),
    }));
    let loads = backend.loaded_requests();
    assert_eq!(loads.len(), 2);
    assert!((loads[1].start_time - 95.0).abs() < 0.1);
    let sub = loads[1].subtitle.as_ref().expect("sidecar subtitle");
    assert!(sub.url.contains("/subtitles.vtt?from="));
    let wire_load = wire_media::load_msg("web-9", 5, &loads[1]);
    assert!(wire_load.payload_utf8.contains("textTrackStyle"));
    assert!(wire_load.payload_utf8.contains("activeTrackIds"));

    // Disabling subtitles clears active text tracks via EDIT_TRACKS_INFO.
    svc.select_subtitle(None);
    assert_eq!(backend.active_tracks_calls(), vec![Vec::<i64>::new()]);

    // Image-based PGS subtitle falls back to /hlsv2/{id}/burn at current position.
    svc.select_subtitle(Some(CastSubtitleChoice {
        url: None,
        embedded_index: Some(2),
        codec: Some("hdmv_pgs_subtitle".to_owned()),
        name: "English PGS".to_owned(),
        language: "eng".to_owned(),
        style: CastSubtitleStyle::default(),
    }));
    let loads = backend.loaded_requests();
    assert_eq!(loads.len(), 3);
    assert!(loads[2].url.contains("/hlsv2/"));
    assert!(loads[2].url.contains("/burn?"));
    assert!(loads[2].url.contains("subtitleTrack=2"));
    assert!((loads[2].start_time - 95.0).abs() < 0.1);

    // Switching audio tracks routes through /hlsv2 with audioTrack and preserves position.
    svc.select_audio_track("1".to_owned());
    let loads = backend.loaded_requests();
    assert_eq!(loads.len(), 4);
    assert!(loads[3].url.contains("/hlsv2/"));
    assert!(loads[3].url.contains("audioTrack=1"));
    assert!((loads[3].start_time - 95.0).abs() < 0.1);
}

#[test]
fn dlna_ssdp_response_parses_media_renderer_and_ignores_other_devices() {
    let valid = "HTTP/1.1 200 OK\r\n\
        CACHE-CONTROL: max-age=1800\r\n\
        LOCATION: http://192.168.1.50:1400/xml/device_description.xml\r\n\
        ST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\
        USN: uuid:tv-living-room::urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
    let hit = super::dlna_xml::parse_ssdp_response(valid).expect("valid SSDP response");
    assert_eq!(
        hit.location,
        "http://192.168.1.50:1400/xml/device_description.xml"
    );
    assert!(hit.usn.contains("uuid:tv-living-room"));

    let router = "HTTP/1.1 200 OK\r\n\
        LOCATION: http://192.168.1.1:5000/rootDesc.xml\r\n\
        ST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
    assert!(super::dlna_xml::parse_ssdp_response(router).is_none());
}

#[test]
fn dlna_device_xml_resolves_relative_control_urls_and_caption_support() {
    let xml = r#"<?xml version="1.0"?>
        <root xmlns="urn:schemas-upnp-org:device-1-0">
          <device>
            <friendlyName>Living Room Samsung TV</friendlyName>
            <modelName>QN65S90C</modelName>
            <UDN>uuid:samsung-65</UDN>
            <sec:ProductCap>smi,DCM10,getMediaInfo.sec</sec:ProductCap>
            <serviceList>
              <service>
                <serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
                <controlURL>/upnp/control/AVTransport1</controlURL>
              </service>
              <service>
                <serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType>
                <controlURL>control/RenderingControl1</controlURL>
              </service>
            </serviceList>
          </device>
        </root>"#;
    let desc = super::dlna_xml::parse_device_xml(xml, "http://192.168.1.50:9197/dmr/desc.xml")
        .expect("valid UPnP device XML");
    assert_eq!(desc.udn, "uuid:samsung-65");
    assert_eq!(desc.friendly_name, "Living Room Samsung TV");
    assert_eq!(desc.model_name, "QN65S90C");
    assert_eq!(
        desc.av_transport_url,
        "http://192.168.1.50:9197/upnp/control/AVTransport1"
    );
    assert_eq!(
        desc.rendering_control_url.as_deref(),
        Some("http://192.168.1.50:9197/dmr/control/RenderingControl1")
    );
    assert!(desc.supports_caption_info_ex);
}

#[test]
fn dlna_soap_envelopes_and_response_parsers_work() {
    let set_uri = super::dlna_xml::soap_set_av_transport_uri(
        "http://192.168.1.10:11470/movie.mp4?a=1&b=2",
        "Tom & Jerry",
        "video/mp4",
        Some("http://192.168.1.10:11470/subtitles.vtt?from=https://subs.test/en.srt"),
    );
    assert!(set_uri.contains("SetAVTransportURI"));
    assert!(set_uri.contains("Tom &amp;amp; Jerry"));
    assert!(set_uri.contains("CaptionInfoEx"));

    let seek = super::dlna_xml::soap_seek(3665.0);
    assert!(seek.contains("<Target>01:01:05</Target>"));
    let vol = super::dlna_xml::soap_set_volume(72.4);
    assert!(vol.contains("<DesiredVolume>72</DesiredVolume>"));
    let mute = super::dlna_xml::soap_set_mute(true);
    assert!(mute.contains("<DesiredMute>1</DesiredMute>"));

    let pos_xml = "<GetPositionInfoResponse><TrackDuration>01:30:00</TrackDuration><RelTime>00:12:34</RelTime></GetPositionInfoResponse>";
    let (rel, dur) = super::dlna_xml::parse_position_info(pos_xml).expect("position parsed");
    assert_eq!(rel, 754.0);
    assert_eq!(dur, 5400.0);

    let state_xml = "<GetTransportInfoResponse><CurrentTransportState>PAUSED_PLAYBACK</CurrentTransportState></GetTransportInfoResponse>";
    assert_eq!(
        super::dlna_xml::parse_transport_state(state_xml),
        Some(CastPlaybackState::Paused)
    );
}
