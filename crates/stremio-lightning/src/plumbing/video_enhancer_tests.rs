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
    for preset in [
        EnhancePreset::Off,
        EnhancePreset::MovieLight,
        EnhancePreset::MovieFilm,
        EnhancePreset::MovieFast,
        EnhancePreset::MovieHq,
        EnhancePreset::AnimeFast,
        EnhancePreset::AnimeBalanced,
        EnhancePreset::AnimeHq,
    ] {
        assert_eq!(EnhancePreset::from_id(preset.as_id()), preset);
    }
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
        (
            EnhancePreset::AnimeFast,
            vec![
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_M.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
            ],
        ),
        (
            EnhancePreset::AnimeBalanced,
            vec![
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_L.glsl",
                "Anime4K_Upscale_CNN_x2_L.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_L.glsl",
            ],
        ),
        (
            EnhancePreset::AnimeHq,
            vec![
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_VL.glsl",
                "Anime4K_Upscale_CNN_x2_VL.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_VL.glsl",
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

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn serde_aliases_legacy_movie_preset_and_resolves_startup_vs_toggle() {
    let legacy: VideoEnhancerSettings = serde_json::from_str(r#"{"preset":"movie"}"#).unwrap();
    assert_eq!(legacy.preset, EnhancePreset::MovieFast);

    let dir = std::env::temp_dir().join(format!("sl-shaders-resolve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        resolve_mpv_shaders(&dir, false, EnhancePreset::MovieHq, false).unwrap(),
        None
    );
    assert_eq!(
        resolve_mpv_shaders(&dir, true, EnhancePreset::Off, false).unwrap(),
        None
    );
    assert_eq!(
        resolve_mpv_shaders(&dir, false, EnhancePreset::MovieHq, true).unwrap(),
        Some(String::new())
    );
    assert_eq!(
        resolve_mpv_shaders(&dir, true, EnhancePreset::Off, true).unwrap(),
        Some(String::new())
    );
    let active = resolve_mpv_shaders(&dir, true, EnhancePreset::MovieLight, false)
        .unwrap()
        .unwrap();
    assert!(active.contains("KrigBilateral.glsl"));

    let _ = std::fs::remove_dir_all(&dir);
}
