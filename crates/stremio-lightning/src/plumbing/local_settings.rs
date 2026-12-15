//! Disk persistence for local shell/streaming settings (`<data_dir>/settings.json`) and
//! random UUIDv4 generation for local client identifiers.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

pub use super::pip_settings::PipSettings;
pub use super::profile_store::{
    AccountProfiles, LocalProfile, LocalProfileAvatar, ProfilesSettings, DEFAULT_AVATAR_SVG_ID,
    MAX_PROFILES, MAX_PROFILE_NAME_LEN,
};
pub use super::video_enhancer::{EnhancePreset, VideoEnhancerSettings};

/// Stable identity of an addon catalog (mirrors `stremio-core` `ResourceRequest`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogKey {
    pub transport_url: String,
    pub r#type: String,
    pub id: String,
}

pub type SpotlightCatalogPick = CatalogKey;

/// User-defined stream tag filter preset persisted on this device.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamFilterPreset {
    pub id: String,
    pub name: String,
    pub include_tags: Vec<String>,
    pub exclude_tags: Vec<String>,
}

/// Content settings (catalog order/visibility on Board & Discover, stream addon toggles, and
/// stream filter presets) persisted in `<data_dir>/settings.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContentSettings {
    pub catalog_order: Vec<CatalogKey>,
    pub discover_order: Vec<CatalogKey>,
    pub search_order: Vec<CatalogKey>,
    pub stream_order: Vec<String>,
    pub hidden_board_catalogs: Vec<CatalogKey>,
    pub hidden_discover_catalogs: Vec<CatalogKey>,
    pub hidden_search_catalogs: Vec<CatalogKey>,
    pub disabled_stream_addons: Vec<String>,
    pub custom_titles: HashMap<String, String>,
    pub stream_presets: Vec<StreamFilterPreset>,
    pub active_stream_preset: Option<String>,
}

/// Board Spotlight settings kept in `<data_dir>/settings.json` (mirrors upstream `BoardSpotlight`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SpotlightConfig {
    pub enabled: bool,
    pub catalogs: Vec<SpotlightCatalogPick>,
    pub show_catalog_rows: bool,
}

impl Default for SpotlightConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            catalogs: Vec::new(),
            show_catalog_rows: true,
        }
    }
}

/// Settings kept beside the stremio-core profile (`<data_dir>/settings.json`).
/// Unknown keys are ignored on load so a file from another build never resets active choices.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LocalExtras {
    pub overrides: HashMap<String, Value>,
    #[serde(default)]
    pub wrap_streams: bool,
    #[serde(default = "yes")]
    pub skip_intros: bool,
    #[serde(default)]
    pub pause_on_lost_focus: bool,
    #[serde(default)]
    pub enabled_themes: Vec<String>,
    #[serde(default)]
    pub builtin_settings: HashMap<String, HashMap<String, Value>>,
    #[serde(default)]
    pub mpv_config_path: Option<String>,
    #[serde(default)]
    pub spotlight: SpotlightConfig,
    #[serde(default)]
    pub content: ContentSettings,
    #[serde(default)]
    pub profiles: ProfilesSettings,
    #[serde(default)]
    pub pip: PipSettings,
    #[serde(default)]
    pub dismissed_update_version: Option<String>,
    #[serde(default)]
    pub video_enhancer: bool,
    #[serde(default)]
    pub video_enhancer_settings: VideoEnhancerSettings,
    #[serde(default = "yes")]
    pub seek_thumbnails: bool,
}

fn yes() -> bool {
    true
}

impl Default for LocalExtras {
    fn default() -> Self {
        Self {
            overrides: HashMap::new(),
            wrap_streams: false,
            skip_intros: true,
            pause_on_lost_focus: false,
            enabled_themes: Vec::new(),
            builtin_settings: HashMap::new(),
            mpv_config_path: None,
            spotlight: SpotlightConfig::default(),
            content: ContentSettings::default(),
            profiles: ProfilesSettings::default(),
            pip: PipSettings::default(),
            dismissed_update_version: None,
            video_enhancer: false,
            video_enhancer_settings: VideoEnhancerSettings::default(),
            seek_thumbnails: true,
        }
    }
}

impl LocalExtras {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("settings.json");
        let previous = data_dir.join("native_settings.json");
        if !path.exists() && previous.exists() {
            let _ = std::fs::rename(&previous, &path);
        }
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) {
        let path = data_dir.join("settings.json");
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::create_dir_all(data_dir);
            let tmp = data_dir.join(format!("settings.json.tmp.{}", std::process::id()));
            if std::fs::write(&tmp, &json).is_ok() {
                if std::fs::rename(&tmp, &path).is_err() {
                    let _ = std::fs::write(&path, &json);
                    let _ = std::fs::remove_file(&tmp);
                }
            } else {
                let _ = std::fs::write(&path, &json);
            }
        }
    }
}

/// Generates a random RFC-4122 v4 UUID using OS entropy, or `None` if entropy is unavailable.
pub(crate) fn new_uuid() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Some(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_flags_survive_restart_and_legacy_filename_migrates() {
        let dir =
            std::env::temp_dir().join(format!("stremio-local-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut extras = LocalExtras::default();
        assert!(!extras.wrap_streams);
        assert!(!extras.pause_on_lost_focus);
        assert!(extras.dismissed_update_version.is_none());
        assert!(!extras.video_enhancer);
        assert_eq!(extras.video_enhancer_settings.preset, EnhancePreset::Off);
        extras.wrap_streams = true;
        extras.pause_on_lost_focus = true;
        extras.dismissed_update_version = Some("0.3.0".into());
        extras.video_enhancer = true;
        extras.video_enhancer_settings = VideoEnhancerSettings {
            preset: EnhancePreset::AnimeHq,
        };
        extras.save(&dir);
        let reloaded = LocalExtras::load(&dir);
        assert!(reloaded.wrap_streams);
        assert!(reloaded.pause_on_lost_focus);
        assert_eq!(reloaded.dismissed_update_version.as_deref(), Some("0.3.0"));
        assert!(reloaded.video_enhancer);
        assert_eq!(
            reloaded.video_enhancer_settings.preset,
            EnhancePreset::AnimeHq
        );

        let legacy = dir.join("legacy");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("native_settings.json"), r#"{"overrides":{}}"#).unwrap();
        let legacy_loaded = LocalExtras::load(&legacy);
        assert!(!legacy_loaded.wrap_streams);
        assert!(!legacy_loaded.pause_on_lost_focus);
        assert!(legacy.join("settings.json").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
