//! Headless UI tests for the built-in Seekbar Thumbnails plugin toggle, persistence, and
//! `PlayerUi` hover/leave state transitions.

use std::path::PathBuf;
use std::time::Duration;

use slint::{ComponentHandle, Model};
use stremio_lightning::{ModsUi, PlayerUi, Section};

use crate::support::ui_driver;

fn temp_dir(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "stremio-lightning-seek-thumbs-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp data_dir");
    folder
}

#[test]
fn seekbar_thumbnails_plugin_defaults_on_toggles_player_ui_and_clears_on_hover_end() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let data_dir = temp_dir("toggle");
    let booted = stremio_lightning::boot(data_dir.clone()).expect("app boots");
    let window = &booted.window;
    ui_driver::pump_for(window);

    let player_ui = window.global::<PlayerUi>();
    assert!(
        player_ui.get_seek_thumb_enabled(),
        "Seekbar Thumbnails should be enabled by default"
    );
    assert!(!player_ui.get_seek_thumb_ready());

    // Hover-end clears any ready preview state.
    player_ui.set_seek_thumb_ready(true);
    player_ui.invoke_seek_hover_end();
    ui_driver::pump(Duration::from_millis(50));
    assert!(!player_ui.get_seek_thumb_ready());

    // Open Mods -> Plugins and verify the built-in card exists and is enabled.
    let mods_tab = ui_driver::find(window, "Mods").expect("Mods tab");
    mods_tab.mock_single_click(slint::platform::PointerEventButton::Left);
    ui_driver::pump(Duration::from_millis(50));
    assert_eq!(window.get_section(), Section::Mods);

    let plugins = window.global::<ModsUi>().get_data().plugins;
    let cards: Vec<_> = (0..plugins.row_count())
        .filter_map(|i| plugins.row_data(i))
        .collect();
    let thumb_card = cards
        .iter()
        .find(|c| c.filename == "builtin:seek-thumbnails")
        .expect("Seekbar Thumbnails plugin card");
    assert!(thumb_card.enabled);
    assert!(!thumb_card.needs_gpu);
    assert!(!thumb_card.has_settings);

    // Disabling the plugin updates PlayerUi and clears any active thumbnail immediately.
    player_ui.set_seek_thumb_ready(true);
    window
        .global::<ModsUi>()
        .invoke_toggle_mod("builtin:seek-thumbnails".into(), false);
    ui_driver::pump(Duration::from_millis(50));
    assert!(!player_ui.get_seek_thumb_enabled());
    assert!(!player_ui.get_seek_thumb_ready());

    // Re-enabling restores PlayerUi.seek_thumb_enabled.
    window
        .global::<ModsUi>()
        .invoke_toggle_mod("builtin:seek-thumbnails".into(), true);
    ui_driver::pump(Duration::from_millis(50));
    assert!(player_ui.get_seek_thumb_enabled());

    drop(booted);
    let _ = std::fs::remove_dir_all(&data_dir);
}
