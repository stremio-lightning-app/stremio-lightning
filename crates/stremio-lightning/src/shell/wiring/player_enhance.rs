//! Video Enhancer mod state, live GLSL shader / smooth-motion sync, and player menu callbacks.

use slint::ComponentHandle;

use super::Wiring;
use crate::plumbing::{logs, video_enhancer};
use crate::{MainWindow, PlayerUi};

impl Wiring {
    pub(crate) fn apply_video_enhancer(&self, force_mpv: bool) {
        let (enabled, settings) = {
            let extras = self.app.local_extras();
            (extras.video_enhancer, extras.video_enhancer_settings)
        };
        if enabled || force_mpv {
            let active_preset = if enabled {
                settings.preset
            } else {
                video_enhancer::EnhancePreset::Off
            };
            let active_smooth = enabled && settings.smooth_motion;
            let shaders = match video_enhancer::mpv_glsl_shaders(self.app.data_dir(), active_preset)
            {
                Ok(list) => list,
                Err(error) => {
                    self.app.logs().record(
                        logs::Source::App,
                        "VideoEnhancer",
                        logs::Level::Warn,
                        &error,
                    );
                    String::new()
                }
            };
            self.video.set_video_enhance(shaders, active_smooth);
        }

        let preset_id = settings.preset.as_id().to_owned();
        if let Some(window) = self.window.upgrade() {
            let ui = window.global::<PlayerUi>();
            ui.set_video_enhancer(enabled);
            ui.set_enhance_preset(preset_id.into());
            ui.set_smooth_motion(settings.smooth_motion);
            if !enabled && ui.get_menu() == "enhance" {
                ui.set_menu("".into());
            }
        }
    }

    fn set_enhance_preset(&self, id: &str) {
        let preset = video_enhancer::EnhancePreset::from_id(id);
        {
            let mut extras = self.app.local_extras();
            extras.video_enhancer_settings.preset = preset;
            extras.save(self.app.data_dir());
        }
        self.apply_video_enhancer(true);
    }

    fn set_smooth_motion(&self, enabled: bool) {
        {
            let mut extras = self.app.local_extras();
            extras.video_enhancer_settings.smooth_motion = enabled;
            extras.save(self.app.data_dir());
        }
        self.apply_video_enhancer(true);
    }
}

pub(super) fn wire(window: &MainWindow, wiring: &Wiring) {
    let ui = window.global::<PlayerUi>();
    let w = wiring.clone();
    ui.on_set_enhance_preset(move |id| w.set_enhance_preset(id.as_str()));
    let w = wiring.clone();
    ui.on_set_smooth_motion(move |on| w.set_smooth_motion(on));
}
