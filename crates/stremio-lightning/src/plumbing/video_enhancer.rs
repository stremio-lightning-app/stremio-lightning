//! Bundled GLSL video enhancement shaders (Movie presets, Anime4K Fast/HQ) and settings.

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
const ANIME_RESTORE_L: (&str, &str) = (
    "Anime4K_Restore_CNN_L.glsl",
    include_str!("../../assets/shaders/Anime4K_Restore_CNN_L.glsl"),
);
const ANIME_UPSCALE_L: (&str, &str) = (
    "Anime4K_Upscale_CNN_x2_L.glsl",
    include_str!("../../assets/shaders/Anime4K_Upscale_CNN_x2_L.glsl"),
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
const KRIG_BILATERAL: (&str, &str) = (
    "KrigBilateral.glsl",
    include_str!("../../assets/shaders/KrigBilateral.glsl"),
);
const SSIM_SUPERRES: (&str, &str) = (
    "SSimSuperRes.glsl",
    include_str!("../../assets/shaders/SSimSuperRes.glsl"),
);
const RAVU_LITE_R3: (&str, &str) = (
    "ravu-lite-ar-r3.glsl",
    include_str!("../../assets/shaders/ravu-lite-ar-r3.glsl"),
);
const FSRCNNX_8: (&str, &str) = (
    "FSRCNNX_x2_8-0-4-1.glsl",
    include_str!("../../assets/shaders/FSRCNNX_x2_8-0-4-1.glsl"),
);
const FSRCNNX_16: (&str, &str) = (
    "FSRCNNX_x2_16-0-4-1.glsl",
    include_str!("../../assets/shaders/FSRCNNX_x2_16-0-4-1.glsl"),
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
    MovieLight,
    MovieFilm,
    #[serde(alias = "movie")]
    MovieFast,
    MovieHq,
    AnimeFast,
    AnimeBalanced,
    AnimeHq,
}

impl EnhancePreset {
    #[must_use]
    pub const fn as_id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::MovieLight => "movie-light",
            Self::MovieFilm => "movie-film",
            Self::MovieFast => "movie-fast",
            Self::MovieHq => "movie-hq",
            Self::AnimeFast => "anime-fast",
            Self::AnimeBalanced => "anime-balanced",
            Self::AnimeHq => "anime-hq",
        }
    }

    #[must_use]
    pub fn from_id(id: &str) -> Self {
        match id.trim() {
            "movie-light" => Self::MovieLight,
            "movie-film" => Self::MovieFilm,
            "movie" | "movie-fast" => Self::MovieFast,
            "movie-hq" => Self::MovieHq,
            "anime-fast" => Self::AnimeFast,
            "anime-balanced" => Self::AnimeBalanced,
            "anime-hq" => Self::AnimeHq,
            _ => Self::Off,
        }
    }

    fn shaders(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Off => &[],
            Self::MovieLight => &[KRIG_BILATERAL, SSIM_SUPERRES],
            Self::MovieFilm => &[KRIG_BILATERAL, RAVU_LITE_R3, SSIM_SUPERRES],
            Self::MovieFast => &[KRIG_BILATERAL, FSRCNNX_8, ADAPTIVE_SHARPEN],
            Self::MovieHq => &[KRIG_BILATERAL, FSRCNNX_16, ADAPTIVE_SHARPEN],
            Self::AnimeFast => &[
                CLAMP_HIGHLIGHTS,
                ANIME_RESTORE_M,
                ANIME_UPSCALE_M,
                ANIME_DOWN_X2,
                ANIME_DOWN_X4,
                ANIME_UPSCALE_M,
            ],
            Self::AnimeBalanced => &[
                CLAMP_HIGHLIGHTS,
                ANIME_RESTORE_L,
                ANIME_UPSCALE_L,
                ANIME_DOWN_X2,
                ANIME_DOWN_X4,
                ANIME_UPSCALE_L,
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
        assert_eq!(
            EnhancePreset::from_id("movie-light"),
            EnhancePreset::MovieLight
        );
        assert_eq!(
            EnhancePreset::from_id("movie-film"),
            EnhancePreset::MovieFilm
        );
        assert_eq!(
            EnhancePreset::from_id("movie-fast"),
            EnhancePreset::MovieFast
        );
        assert_eq!(EnhancePreset::from_id("movie"), EnhancePreset::MovieFast);
        assert_eq!(EnhancePreset::from_id("movie-hq"), EnhancePreset::MovieHq);
        assert_eq!(
            EnhancePreset::from_id("anime-fast"),
            EnhancePreset::AnimeFast
        );
        assert_eq!(
            EnhancePreset::from_id("anime-balanced"),
            EnhancePreset::AnimeBalanced
        );
        assert_eq!(EnhancePreset::from_id("anime-hq"), EnhancePreset::AnimeHq);
        assert_eq!(EnhancePreset::from_id("off"), EnhancePreset::Off);
        assert_eq!(EnhancePreset::from_id("unknown"), EnhancePreset::Off);
    }

    #[test]
    fn materializes_shaders_and_formats_mpv_list() {
        let dir = std::env::temp_dir().join(format!("sl-shaders-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sep = if cfg!(windows) { ';' } else { ':' };

        assert_eq!(mpv_glsl_shaders(&dir, EnhancePreset::Off).unwrap(), "");
        for (preset, expected_files) in [
            (
                EnhancePreset::MovieLight,
                vec!["KrigBilateral.glsl", "SSimSuperRes.glsl"],
            ),
            (
                EnhancePreset::MovieFilm,
                vec![
                    "KrigBilateral.glsl",
                    "ravu-lite-ar-r3.glsl",
                    "SSimSuperRes.glsl",
                ],
            ),
            (
                EnhancePreset::MovieFast,
                vec![
                    "KrigBilateral.glsl",
                    "FSRCNNX_x2_8-0-4-1.glsl",
                    "adaptive-sharpen.glsl",
                ],
            ),
            (
                EnhancePreset::MovieHq,
                vec![
                    "KrigBilateral.glsl",
                    "FSRCNNX_x2_16-0-4-1.glsl",
                    "adaptive-sharpen.glsl",
                ],
            ),
        ] {
            let list = mpv_glsl_shaders(&dir, preset).unwrap();
            let parts: Vec<&str> = list.split(sep).collect();
            assert_eq!(parts.len(), expected_files.len());
            for (part, expected) in parts.iter().zip(expected_files.iter()) {
                assert!(part.ends_with(expected));
                assert!(Path::new(part).is_file());
            }
        }

        for preset in [
            EnhancePreset::AnimeFast,
            EnhancePreset::AnimeBalanced,
            EnhancePreset::AnimeHq,
        ] {
            let chain = mpv_glsl_shaders(&dir, preset).unwrap();
            let parts: Vec<&str> = chain.split(sep).collect();
            assert_eq!(parts.len(), 6);
            for part in parts {
                assert!(Path::new(part).is_file());
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
