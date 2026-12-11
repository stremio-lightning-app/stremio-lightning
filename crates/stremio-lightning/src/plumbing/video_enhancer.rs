//! Bundled GLSL video enhancement shaders (Movie FSRCNNX, Anime4K Fast/HQ) and settings.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const CLAMP_HIGHLIGHTS: (&str, &str) = (
    "Anime4K_Clamp_Highlights.glsl",
    include_str!("../../assets/shaders/Anime4K_Clamp_Highlights.glsl"),
);
const ANIME_RESTORE_M: (&str, &str) = (
    "Anime4K_Restore_CNN_M.glsl",
    include_str!("../../assets/shaders/Anime4K_Restore_CNN_M.glsl"),
);
const ANIME_UPSCALE_M: (&str, &str) = (
    "Anime4K_Upscale_CNN_x2_M.glsl",
    include_str!("../../assets/shaders/Anime4K_Upscale_CNN_x2_M.glsl"),
);
const ANIME_RESTORE_VL: (&str, &str) = (
    "Anime4K_Restore_CNN_VL.glsl",
    include_str!("../../assets/shaders/Anime4K_Restore_CNN_VL.glsl"),
);
const ANIME_UPSCALE_VL: (&str, &str) = (
    "Anime4K_Upscale_CNN_x2_VL.glsl",
    include_str!("../../assets/shaders/Anime4K_Upscale_CNN_x2_VL.glsl"),
);
const ANIME_DOWN_X2: (&str, &str) = (
    "Anime4K_AutoDownscalePre_x2.glsl",
    include_str!("../../assets/shaders/Anime4K_AutoDownscalePre_x2.glsl"),
);
const ANIME_DOWN_X4: (&str, &str) = (
    "Anime4K_AutoDownscalePre_x4.glsl",
    include_str!("../../assets/shaders/Anime4K_AutoDownscalePre_x4.glsl"),
);
const FSRCNNX: (&str, &str) = (
    "FSRCNNX_x2_8-0-4-1.glsl",
    include_str!("../../assets/shaders/FSRCNNX_x2_8-0-4-1.glsl"),
);
const ADAPTIVE_SHARPEN: (&str, &str) = (
    "adaptive-sharpen.glsl",
    include_str!("../../assets/shaders/adaptive-sharpen.glsl"),
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnhancePreset {
    #[default]
    Off,
    Movie,
    AnimeFast,
    AnimeHq,
}

impl EnhancePreset {
    #[must_use]
    pub const fn as_id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Movie => "movie",
            Self::AnimeFast => "anime-fast",
            Self::AnimeHq => "anime-hq",
        }
    }

    #[must_use]
    pub fn from_id(id: &str) -> Self {
        match id.trim() {
            "movie" => Self::Movie,
            "anime-fast" => Self::AnimeFast,
            "anime-hq" => Self::AnimeHq,
            _ => Self::Off,
        }
    }

    fn shaders(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Off => &[],
            Self::Movie => &[FSRCNNX, ADAPTIVE_SHARPEN],
            Self::AnimeFast => &[
                CLAMP_HIGHLIGHTS,
                ANIME_RESTORE_M,
                ANIME_UPSCALE_M,
                ANIME_DOWN_X2,
                ANIME_DOWN_X4,
                ANIME_UPSCALE_M,
            ],
            Self::AnimeHq => &[
                CLAMP_HIGHLIGHTS,
                ANIME_RESTORE_VL,
                ANIME_UPSCALE_VL,
                ANIME_DOWN_X2,
                ANIME_DOWN_X4,
                ANIME_UPSCALE_VL,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoEnhancerSettings {
    #[serde(default)]
    pub preset: EnhancePreset,
    #[serde(default)]
    pub smooth_motion: bool,
}

/// Materializes embedded GLSL shaders for `preset` into `data_dir/shaders` and returns
/// the OS-delimited list string expected by libmpv's `glsl-shaders` property.
pub(crate) fn mpv_glsl_shaders(data_dir: &Path, preset: EnhancePreset) -> Result<String, String> {
    let entries = preset.shaders();
    if entries.is_empty() {
        return Ok(String::new());
    }
    let dir = data_dir.join("shaders");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create shaders dir: {e}"))?;
    let mut paths = Vec::with_capacity(entries.len());
    for &(name, contents) in entries {
        let path = dir.join(name);
        let stale = std::fs::read(&path).ok().as_deref() != Some(contents.as_bytes());
        if stale {
            std::fs::write(&path, contents)
                .map_err(|e| format!("Failed to write shader {name}: {e}"))?;
        }
        paths.push(path);
    }
    Ok(join_shader_paths(&paths))
}

fn join_shader_paths(paths: &[PathBuf]) -> String {
    let sep = if cfg!(windows) { ";" } else { ":" };
    paths
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join(sep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_preset_ids_and_defaults_unknown_to_off() {
        assert_eq!(EnhancePreset::from_id("movie"), EnhancePreset::Movie);
        assert_eq!(
            EnhancePreset::from_id("anime-fast"),
            EnhancePreset::AnimeFast
        );
        assert_eq!(EnhancePreset::from_id("anime-hq"), EnhancePreset::AnimeHq);
        assert_eq!(EnhancePreset::from_id("off"), EnhancePreset::Off);
        assert_eq!(EnhancePreset::from_id("unknown"), EnhancePreset::Off);
    }

    #[test]
    fn materializes_shaders_and_formats_mpv_list() {
        let dir = std::env::temp_dir().join(format!("sl-shaders-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(mpv_glsl_shaders(&dir, EnhancePreset::Off).unwrap(), "");
        let fast = mpv_glsl_shaders(&dir, EnhancePreset::AnimeFast).unwrap();
        let sep = if cfg!(windows) { ';' } else { ':' };
        let parts: Vec<&str> = fast.split(sep).collect();
        assert_eq!(parts.len(), 6);
        for part in parts {
            assert!(Path::new(part).is_file());
        }

        let movie = mpv_glsl_shaders(&dir, EnhancePreset::Movie).unwrap();
        let movie_parts: Vec<&str> = movie.split(sep).collect();
        assert_eq!(movie_parts.len(), 2);
        assert!(movie_parts[0].ends_with("FSRCNNX_x2_8-0-4-1.glsl"));
        assert!(movie_parts[1].ends_with("adaptive-sharpen.glsl"));
        for part in movie_parts {
            assert!(Path::new(part).is_file());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
