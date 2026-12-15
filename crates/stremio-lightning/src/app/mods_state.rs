//! Consolidated Mods screen state and typed shell-effect types for `ModsHandle`.

use std::sync::Arc;

use super::ArmedMod;
use crate::screens::mods;
use crate::screens::mods::builtin::BuiltinPluginId;
use crate::screens::mods::catalogue::Kind;

/// Consolidated Mods screen state (previously spread across 7 separate `AppStore` mutexes).
#[derive(Default)]
pub(crate) struct ModsState {
    pub(crate) page: mods::Page,
    pub(crate) plugin: String,
    pub(crate) edits: mods::settings::Edits,
    pub(crate) log_selection: mods::log_selection::LogSelection,
    pub(crate) clearing: bool,
    pub(crate) export: Option<String>,
    pub(crate) armed: Option<ArmedMod>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisarmTimer {
    Unchanged,
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModsEffect {
    None,
    ApplyThemes,
    ApplyVideoEnhancer { disable_shaders: bool },
    ApplySeekThumbnails,
    ClearFocusPause,
    SyncSkipSubmitButton(bool),
}

pub struct ModsOutcome {
    pub data: Arc<mods::Data>,
    pub page: Option<&'static str>,
    pub disarm_timer: DisarmTimer,
    pub effect: ModsEffect,
}

pub(crate) fn toggle_effect(kind: Kind, filename: &str, enabled: bool) -> ModsEffect {
    match kind {
        Kind::Theme => ModsEffect::ApplyThemes,
        Kind::Plugin => match BuiltinPluginId::from_id(filename) {
            Some(BuiltinPluginId::VideoEnhancer) => ModsEffect::ApplyVideoEnhancer {
                disable_shaders: !enabled,
            },
            Some(BuiltinPluginId::SeekThumbnails) => ModsEffect::ApplySeekThumbnails,
            Some(BuiltinPluginId::PauseOnLostFocus) if !enabled => ModsEffect::ClearFocusPause,
            _ => ModsEffect::None,
        },
    }
}
