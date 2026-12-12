use super::*;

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
