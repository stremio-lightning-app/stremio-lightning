//! libmpv initialization, custom `mpv.conf` loading, and live `PlayerConfig` property application.

use std::path::Path;

use libmpv2::Mpv;

use super::{DesiredSettings, PlayerConfig};
use crate::plumbing::logs::{Level, Logs, Source};

impl DesiredSettings {
    pub(crate) fn resolved_subtitles_offset(&self, config: Option<&PlayerConfig>) -> f64 {
        self.subtitles_offset
            .or_else(|| config.map(|c| f64::from(c.subtitles_offset.min(100))))
            .unwrap_or(5.0)
    }

    pub(crate) fn set_subtitles_vertical_offset(&mut self, offset: f64) -> f64 {
        let clamped = offset.clamp(0.0, 100.0);
        self.subtitles_offset = Some(clamped);
        clamped
    }

    pub(crate) fn set_controls_clearance(&mut self, clearance: f64) -> bool {
        let clearance = clearance.clamp(0.0, 50.0);
        if (self.controls_clearance - clearance).abs() < 0.01 {
            return false;
        }
        self.controls_clearance = clearance;
        true
    }

    pub(crate) fn sync_subtitles_offset_from_config(
        &mut self,
        prev: Option<&PlayerConfig>,
        next: &PlayerConfig,
    ) {
        if prev.is_none_or(|p| p.subtitles_offset != next.subtitles_offset) {
            self.subtitles_offset = Some(f64::from(next.subtitles_offset.min(100)));
        }
    }

    pub(crate) fn reset_subtitles_position(&mut self, config: Option<&PlayerConfig>) {
        self.subtitles_offset = config.map(|c| f64::from(c.subtitles_offset.min(100)));
        self.controls_clearance = 0.0;
    }
}

pub(super) fn software_gl_properties(software_gl: bool) -> &'static [(&'static str, &'static str)] {
    // Bypass FBO and multi-pass scaling on software GL (llvmpipe) where vo=libmpv
    // intermittently produces green or black-grid frames on initial playback (mpv#14577).
    if software_gl {
        &[("gpu-dumb-mode", "yes")]
    } else {
        &[]
    }
}

/// Initializes libmpv with built-in defaults, optional user `mpv.conf`, and mandatory embedded
/// invariants (`vo=libmpv`, `osc=no`, `keep-open=no`, `loop-file=no`, `media-controls=no`, no mpv
/// keyboard bindings).
pub(super) fn create_mpv(
    mpv_config_path: Option<&str>,
    software_gl: bool,
    logs: &Logs,
) -> Result<Mpv, String> {
    let custom_path = mpv_config_path.map(str::trim).filter(|p| !p.is_empty());
    let mut config_warning: Option<String> = None;

    let mpv = Mpv::with_initializer(|init| {
        init.set_property("video-timing-offset", "0")?;
        init.set_property("terminal", "yes")?;
        init.set_property("cache", "yes")?;
        // rgba8 avoids the dotted pattern rgba16f produced on OpenGL ES (RTX 3070, Windows).
        init.set_property("fbo-format", "rgba8")?;
        for &(prop, val) in software_gl_properties(software_gl) {
            let _ = init.set_property(prop, val);
        }
        init.set_property("hwdec", "auto-safe")?;
        // Keep mpv audio track selection active when no audio output device is available.
        init.set_property("audio-fallback-to-null", "yes")?;
        // Match the Settings preview scale at 100% (overridable via custom mpv.conf).
        init.set_property("sub-font-size", "36")?;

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
        // Prevent mpv from registering a competing OS Media Session (ignored on older libmpv <0.38).
        let _ = init.set_property("media-controls", "no");
        Ok(())
    })
    .map_err(|error| format!("could not start mpv: {error}"))?;

    if let Some(warn) = config_warning {
        eprintln!("[mpv warn] {warn}");
        logs.record(Source::App, "Player", Level::Warn, warn);
    }
    Ok(mpv)
}

pub(super) fn mpv_sub_pos(bottom_offset: f64, controls_clearance: f64) -> f64 {
    let offset = bottom_offset.clamp(0.0, 100.0);
    let clearance = controls_clearance.clamp(0.0, 50.0);
    100.0 - (clearance + offset * (100.0 - clearance) / 100.0)
}

pub(super) fn apply_config(mpv: &Mpv, settings: &PlayerConfig) {
    let pick = |on: bool, yes: &'static str, no: &'static str| if on { yes } else { no };
    let _ = mpv.set_property(
        "sub-scale",
        f64::from(settings.subtitles_size).max(1.0) / 100.0,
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

#[cfg(test)]
mod tests {
    use super::{
        fbo_format_for_shaders, mpv_sub_pos, shader_property_updates, software_gl_properties,
    };

    #[test]
    fn mpv_sub_pos_maps_bottom_offset_and_controls_clearance() {
        assert_eq!(mpv_sub_pos(5.0, 0.0), 95.0);
        assert_eq!(mpv_sub_pos(0.0, 0.0), 100.0);
        assert_eq!(mpv_sub_pos(100.0, 0.0), 0.0);
        assert_eq!(mpv_sub_pos(0.0, 12.0), 88.0);
        assert!((mpv_sub_pos(5.0, 12.0) - 83.6).abs() < 1e-9);
        assert_eq!(mpv_sub_pos(100.0, 12.0), 0.0);
        assert_eq!(mpv_sub_pos(-5.0, 80.0), 50.0);
        assert_eq!(mpv_sub_pos(150.0, 80.0), 0.0);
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

    #[test]
    fn software_gl_enables_gpu_dumb_mode() {
        assert_eq!(software_gl_properties(true), &[("gpu-dumb-mode", "yes")]);
        assert!(software_gl_properties(false).is_empty());
    }
}
