//! libmpv initialization, custom `mpv.conf` loading, and live `PlayerConfig` property application.

use std::path::Path;

use libmpv2::Mpv;

use super::PlayerConfig;
use crate::plumbing::logs::{Level, Logs, Source};

// Built-in defaults applied before optional user `mpv.conf`.
// `fbo-format=rgba8` avoids the dotted pattern rgba16f produced on OpenGL ES (RTX 3070, Windows).
// `audio-fallback-to-null=yes` keeps audio track selection working when no audio device is available.
const DEFAULT_INIT_PROPERTIES: [(&str, &str); 6] = [
    ("video-timing-offset", "0"),
    ("terminal", "yes"),
    ("cache", "yes"),
    ("fbo-format", "rgba8"),
    ("hwdec", "auto-safe"),
    ("audio-fallback-to-null", "yes"),
];

/// Initializes libmpv with built-in defaults, optional user `mpv.conf`, and mandatory embedded
/// invariants (`vo=libmpv`, `osc=no`, `keep-open=no`, `loop-file=no`, no mpv keyboard bindings).
pub(super) fn create_mpv(mpv_config_path: Option<&str>, logs: &Logs) -> Result<Mpv, String> {
    let custom_path = mpv_config_path.map(str::trim).filter(|p| !p.is_empty());
    let mut config_warning: Option<String> = None;

    let mpv = Mpv::with_initializer(|init| {
        for (prop, val) in DEFAULT_INIT_PROPERTIES {
            init.set_property(prop, val)?;
        }

        if let Some(path) = custom_path {
            if !Path::new(path).is_file() {
                config_warning = Some(format!("custom mpv config not found: {path}"));
            } else if let Err(err) = init.load_config(path) {
                config_warning = Some(format!("could not load custom mpv config '{path}': {err}"));
            }
        }

        // Re-enforce embedded libmpv invariants after user config so playback and controls cannot break.
        init.set_property("vo", "libmpv")?;
        init.set_property("osc", "no")?;
        init.set_property("input-default-bindings", "no")?;
        init.set_property("input-vo-keyboard", "no")?;
        init.set_property("keep-open", "no")?;
        init.set_property("loop-file", "no")?;
        Ok(())
    })
    .map_err(|error| format!("could not start mpv: {error}"))?;

    if let Some(warn) = config_warning {
        eprintln!("[mpv warn] {warn}");
        logs.record(Source::App, "Player", Level::Warn, warn);
    }
    Ok(mpv)
}

pub(super) fn apply_config(mpv: &Mpv, settings: &PlayerConfig) {
    let pick = |on: bool, yes: &'static str, no: &'static str| if on { yes } else { no };
    let _ = mpv.set_property(
        "sub-scale",
        f64::from(settings.subtitles_size).max(1.0) / 100.0,
    );
    let _ = mpv.set_property(
        "sub-pos",
        i64::from(100u32.saturating_sub(settings.subtitles_offset.min(100))),
    );
    let _ = mpv.set_property("sub-bold", settings.subtitles_bold);
    for (prop, val) in [
        ("hwdec", pick(settings.hardware_decoding, "auto-safe", "no")),
        (
            "sub-ass-override",
            pick(settings.ass_subtitles_styling, "force", "no"),
        ),
        (
            "audio-channels",
            pick(settings.surround_sound, "auto-safe", "stereo"),
        ),
        (
            "audio-spdif",
            pick(settings.audio_passthrough, "ac3,eac3,dts,dts-hd,truehd", ""),
        ),
    ] {
        let _ = mpv.set_property(prop, val);
    }
    if !settings.subtitles_language.is_empty() && settings.subtitles_language != "none" {
        let _ = mpv.set_property("slang", settings.subtitles_language.as_str());
        let _ = mpv.set_property("sub-visibility", "yes");
    } else if settings.subtitles_language == "none" {
        let _ = mpv.set_property("sub-visibility", "no");
    }
    for (prop, val) in [
        ("alang", &settings.audio_language),
        ("sub-color", &settings.subtitles_text_color),
        ("sub-back-color", &settings.subtitles_background_color),
        ("sub-border-color", &settings.subtitles_outline_color),
    ] {
        if !val.is_empty() {
            let _ = mpv.set_property(prop, val.as_str());
        }
    }
}

pub(super) fn fbo_format_for_shaders(glsl_shaders: &str) -> &'static str {
    // CNN shaders (Anime4K, FSRCNNX) write signed negative/positive feature maps; rgba8
    // clamps negatives to 0 and turns them into color tints, so switch to rgba16f when active.
    if glsl_shaders.is_empty() {
        "rgba8"
    } else {
        "rgba16f"
    }
}

pub(super) fn shader_property_updates(glsl_shaders: &str) -> [(&'static str, &str); 2] {
    let fbo = fbo_format_for_shaders(glsl_shaders);
    if glsl_shaders.is_empty() {
        [("glsl-shaders", ""), ("fbo-format", fbo)]
    } else {
        [("fbo-format", fbo), ("glsl-shaders", glsl_shaders)]
    }
}

pub(super) fn apply_shaders(mpv: &Mpv, glsl_shaders: &str) {
    for (prop, val) in shader_property_updates(glsl_shaders) {
        let _ = mpv.set_property(prop, val);
    }
}

/// External subtitle metadata needed to re-add the active track across a session rebuild.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternalSubtitle {
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) language: String,
}

/// Playback state restored on `FileLoaded` after rebuilding an `MpvSession` in place.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StreamRestore {
    pub(crate) paused: bool,
    pub(crate) audio_id: Option<String>,
    pub(crate) sub_id: Option<String>,
    pub(crate) external_sub: Option<ExternalSubtitle>,
    pub(crate) sub_scale: Option<f64>,
    pub(crate) sub_delay: Option<f64>,
    pub(crate) sub_pos: Option<f64>,
}

pub(super) fn apply_restore(mpv: &Mpv, restore: StreamRestore) {
    let _ = mpv.set_property("pause", restore.paused);
    if let Some(aid) = restore.audio_id.as_deref() {
        let _ = mpv.set_property("aid", aid);
    }
    if let Some(sub) = restore.external_sub.as_ref() {
        let args = super::sub_add_arguments(&sub.url, &sub.title, &sub.language);
        let _ = mpv.command("sub-add", &args);
    } else if let Some(sid) = restore.sub_id.as_deref() {
        let _ = mpv.set_property("sid", sid);
    }
    if let Some(scale) = restore.sub_scale {
        let _ = mpv.set_property("sub-scale", scale);
    }
    if let Some(delay) = restore.sub_delay {
        let _ = mpv.set_property("sub-delay", delay);
    }
    if let Some(pos) = restore.sub_pos {
        let _ = mpv.set_property("sub-pos", pos);
    }
}

#[cfg(test)]
mod tests {
    use super::{fbo_format_for_shaders, shader_property_updates, DEFAULT_INIT_PROPERTIES};

    #[test]
    fn default_init_enables_audio_fallback_to_null() {
        assert!(DEFAULT_INIT_PROPERTIES.contains(&("audio-fallback-to-null", "yes")));
    }

    #[test]
    fn fbo_format_switches_between_rgba8_and_rgba16f() {
        assert_eq!(fbo_format_for_shaders(""), "rgba8");
        assert_eq!(fbo_format_for_shaders("KrigBilateral.glsl"), "rgba16f");
    }

    #[test]
    fn shader_updates_clear_shaders_before_lowering_fbo_format() {
        assert_eq!(
            shader_property_updates(""),
            [("glsl-shaders", ""), ("fbo-format", "rgba8")]
        );
        assert_eq!(
            shader_property_updates("KrigBilateral.glsl"),
            [
                ("fbo-format", "rgba16f"),
                ("glsl-shaders", "KrigBilateral.glsl")
            ]
        );
    }
}
