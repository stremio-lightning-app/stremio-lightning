use super::{toggle_effect, ModsEffect, ModsState};
use crate::plumbing::local_settings::LocalExtras;
use crate::screens::mods::builtin::{self, BuiltinPluginId};
use crate::screens::mods::catalogue::Kind;
use crate::screens::mods::Page;

#[test]
fn builtin_plugin_id_round_trips_all_variants() {
    for id in [
        BuiltinPluginId::AniSkip,
        BuiltinPluginId::PauseOnLostFocus,
        BuiltinPluginId::VideoEnhancer,
        BuiltinPluginId::SeekThumbnails,
    ] {
        assert_eq!(BuiltinPluginId::from_id(id.id()), Some(id));
    }
    assert_eq!(BuiltinPluginId::from_id("builtin:unknown"), None);
    assert_eq!(BuiltinPluginId::from_id("custom.theme.css"), None);
}

#[test]
fn toggle_effect_maps_builtin_plugins_and_themes_without_string_matching() {
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::VideoEnhancer.id(), true),
        ModsEffect::ApplyVideoEnhancer {
            disable_shaders: false
        }
    );
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::VideoEnhancer.id(), false),
        ModsEffect::ApplyVideoEnhancer {
            disable_shaders: true
        }
    );
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::SeekThumbnails.id(), true),
        ModsEffect::ApplySeekThumbnails
    );
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::SeekThumbnails.id(), false),
        ModsEffect::ApplySeekThumbnails
    );
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::PauseOnLostFocus.id(), false),
        ModsEffect::ClearFocusPause
    );
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::PauseOnLostFocus.id(), true),
        ModsEffect::None
    );
    assert_eq!(
        toggle_effect(Kind::Plugin, BuiltinPluginId::AniSkip.id(), true),
        ModsEffect::None
    );
    assert_eq!(
        toggle_effect(Kind::Theme, "builtin:amoled", true),
        ModsEffect::ApplyThemes
    );
}

#[test]
fn skip_submit_shown_defaults_true_and_tracks_aniskip_setting() {
    let mut extras = LocalExtras::default();
    assert!(builtin::skip_submit_shown(&extras));
    builtin::set_value(
        &mut extras,
        BuiltinPluginId::AniSkip.id(),
        "submit_button",
        serde_json::json!(false),
    );
    assert!(!builtin::skip_submit_shown(&extras));
}

#[test]
fn mods_state_defaults_cleanly() {
    let state = ModsState::default();
    assert_eq!(state.page, Page::default());
    assert!(state.plugin.is_empty());
    assert!(state.armed.is_none());
    assert!(!state.clearing);
    assert!(state.export.is_none());
}
