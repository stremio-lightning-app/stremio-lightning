use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use super::fake::FakeCastBackend;
use super::wire;
use super::{CastDevice, CastEvent, CastProtocol, CastService, DEFAULT_RECEIVER_APP_ID};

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
            ]
        }
    }"#;
    let app = wire::parse_receiver_app(payload, DEFAULT_RECEIVER_APP_ID).expect("app found");
    assert_eq!(app.session_id, "sess-1");
    assert_eq!(app.transport_id, "web-9");
    assert!(wire::parse_receiver_app(payload, "OTHER").is_none());
}

#[test]
fn on_demand_discovery_leases_start_stop_and_respect_warm_cache() {
    let backend = FakeCastBackend::new();
    let svc = CastService::with_warm_ttl(backend.clone(), Duration::from_secs(60));

    // Idle until first lease.
    assert_eq!(backend.discovery_starts(), 0);
    assert!(!svc.state().scanning);

    // Overlapping leases only start discovery once.
    svc.acquire_discovery();
    svc.acquire_discovery();
    assert_eq!(backend.discovery_starts(), 1);
    assert!(svc.state().scanning);

    backend.emit(CastEvent::DeviceFound(sample_device(
        "cc-1",
        "Living Room TV",
    )));
    assert_eq!(svc.state().devices.len(), 1);

    // Releasing one of two leases keeps scanning alive.
    svc.release_discovery();
    assert_eq!(backend.discovery_stops(), 0);
    assert!(svc.state().scanning);

    // Releasing final lease stops scanning and keeps warm cache.
    svc.release_discovery();
    assert_eq!(backend.discovery_stops(), 1);
    assert!(!svc.state().scanning);
    assert_eq!(svc.state().devices.len(), 1);

    // Re-acquiring within warm TTL retains cached device.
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
fn connect_launches_default_receiver_and_disconnect_clears_session() {
    let backend = FakeCastBackend::new();
    let svc = CastService::new(backend.clone());

    svc.acquire_discovery();
    backend.emit(CastEvent::DeviceFound(sample_device("cc-2", "Studio TV")));
    svc.connect("cc-2");

    let connected = svc.state();
    assert_eq!(
        backend.connected_calls(),
        vec![("cc-2".to_owned(), DEFAULT_RECEIVER_APP_ID.to_owned())]
    );
    assert_eq!(
        connected.connected_device.as_ref().map(|d| d.name.as_str()),
        Some("Studio TV")
    );
    assert!(connected.error.is_none());

    svc.disconnect();
    assert_eq!(backend.disconnect_calls(), 1);
    assert!(svc.state().connected_device.is_none());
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
