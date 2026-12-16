//! Headless Slint integration tests for Ticket 01: Chromecast discovery, Cast picker lifecycle,
//! and Cast Session connect/disconnect projection on `CastUi`.

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::time::Duration;

use slint::{ComponentHandle, Model};
use stremio_lightning::plumbing::casting::fake::FakeCastBackend;
use stremio_lightning::plumbing::casting::{
    CastDevice, CastEvent, CastProtocol, DEFAULT_RECEIVER_APP_ID,
};
use stremio_lightning::CastUi;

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

#[test]
fn cast_picker_runs_discovery_on_demand_and_projects_connect_disconnect() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let backend = FakeCastBackend::new();
    let data_dir = temp_dir("picker");
    let booted = stremio_lightning::boot_with_cast_backend(data_dir.clone(), backend.clone())
        .expect("app boots with fake cast backend");
    ui_driver::pump_for(&booted.window);
    let ui = booted.window.global::<CastUi>();

    // Discovery stays idle at startup until the picker or Player opens.
    assert_eq!(backend.discovery_starts(), 0);
    assert!(!ui.get_picker_open());
    assert!(!ui.get_scanning());

    // Opening the picker starts on-demand discovery.
    ui.invoke_open_picker();
    ui_driver::pump(Duration::from_millis(20));
    assert!(ui.get_picker_open());
    assert_eq!(backend.discovery_starts(), 1);
    assert!(ui.get_scanning());

    // Discovered Chromecast appears in CastUi.devices.
    backend.emit(CastEvent::DeviceFound(sample_chromecast(
        "cc-living",
        "Living Room TV",
    )));
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(ui.get_devices().row_count(), 1);
    let row = ui.get_devices().row_data(0).expect("row 0");
    assert_eq!(row.name.as_str(), "Living Room TV");
    assert!(!row.connected);

    // Connecting launches Default Media Receiver and marks CastUi connected.
    ui.invoke_connect("cc-living".into());
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(
        backend.connected_calls(),
        vec![("cc-living".to_owned(), DEFAULT_RECEIVER_APP_ID.to_owned())]
    );
    assert!(ui.get_connected());
    assert_eq!(ui.get_connected_device_name().as_str(), "Living Room TV");
    assert!(ui.get_devices().row_data(0).expect("row 0").connected);

    // Disconnecting clears the Cast Session.
    ui.invoke_disconnect();
    ui_driver::pump(Duration::from_millis(20));
    assert_eq!(backend.disconnect_calls(), 1);
    assert!(!ui.get_connected());
    assert_eq!(ui.get_connected_device_name().as_str(), "");

    // Closing the picker stops discovery cleanly.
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
