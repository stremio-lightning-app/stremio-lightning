//! Headless UI test verifying the software-GL warning appears in Mods before opt-in.

use std::path::PathBuf;
use std::time::Duration;

use slint::{ComponentHandle, Model};
use stremio_lightning::{ModsUi, Section};

use crate::support::ui_driver;

const WARNING: &str = "No hardware GPU detected. Video Enhancer requires a hardware GPU.";

fn temp_dir(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "stremio-lightning-enhancer-warn-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp data_dir");
    folder
}

#[test]
fn mods_plugins_shows_software_gl_warning_before_video_enhancer_is_enabled() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let data_dir = temp_dir("mods");
    let booted = stremio_lightning::boot(data_dir.clone()).expect("app boots");
    let window = &booted.window;
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 960.0));
    ui_driver::pump_for(window);

    let mods_tab = ui_driver::find(window, "Mods").expect("Mods tab");
    mods_tab.mock_single_click(slint::platform::PointerEventButton::Left);
    ui_driver::pump(Duration::from_millis(50));
    assert_eq!(window.get_section(), Section::Mods);

    let plugins = window.global::<ModsUi>().get_data().plugins;
    let cards: Vec<_> = (0..plugins.row_count())
        .filter_map(|i| plugins.row_data(i))
        .collect();
    let enhancer = cards
        .iter()
        .find(|c| c.filename == "builtin:video-enhancer")
        .expect("Video Enhancer card");
    assert!(enhancer.needs_gpu);
    assert!(cards
        .iter()
        .filter(|c| c.filename != "builtin:video-enhancer")
        .all(|c| !c.needs_gpu));
    assert!(!enhancer.enabled);
    assert!(!ui_driver::texts(window).iter().any(|t| t == WARNING));

    window.global::<ModsUi>().set_software_gl(true);
    ui_driver::pump(Duration::from_millis(50));
    assert!(ui_driver::texts(window).iter().any(|t| t == WARNING));

    window.global::<ModsUi>().set_software_gl(false);
    ui_driver::pump(Duration::from_millis(50));
    assert!(!ui_driver::texts(window).iter().any(|t| t == WARNING));

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}
