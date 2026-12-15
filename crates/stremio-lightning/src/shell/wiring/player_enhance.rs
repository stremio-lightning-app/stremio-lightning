//! Video Enhancer mod state, live GLSL shader sync, and player menu callbacks.

use slint::ComponentHandle;

use super::Wiring;
use crate::app::ScreenMask;
use crate::plumbing::{logs, video_enhancer};
use crate::{MainWindow, PlayerUi};

impl Wiring {
    pub(crate) fn apply_video_enhancer(&self, clear_when_off: bool) {
        let (enabled, settings) = {
            let extras = self.app.local_settings().read();
            (extras.video_enhancer, extras.video_enhancer_settings)
        };
        match video_enhancer::resolve_mpv_shaders(
            self.app.data_dir(),
            enabled,
            settings.preset,
            clear_when_off,
        ) {
            Ok(Some(shaders)) => self.video.set_video_enhance(shaders),
            Ok(None) => {}
            Err(error) => {
                self.app.logs().record(
                    logs::Source::App,
                    "VideoEnhancer",
                    logs::Level::Warn,
                    &error,
                );
                self.video.set_video_enhance(String::new());
            }
        }

        let preset_id = settings.preset.as_id().to_owned();
        if let Some(window) = self.window.upgrade() {
            let ui = window.global::<PlayerUi>();
            ui.set_video_enhancer(enabled);
            ui.set_enhance_preset(preset_id.into());
            if !enabled && ui.get_menu() == "enhance" {
                ui.set_menu("".into());
            }
        }
    }

    fn set_enhance_preset(&self, id: &str) {
        let preset = video_enhancer::EnhancePreset::from_id(id);
        self.app
            .local_settings()
            .update(ScreenMask::EMPTY, |extras| {
                extras.video_enhancer_settings.preset = preset;
            });
        self.apply_video_enhancer(true);
    }
}

pub(super) fn wire(window: &MainWindow, wiring: &Wiring) {
    let ui = window.global::<PlayerUi>();
    let w = wiring.clone();
    ui.on_set_enhance_preset(move |id| w.set_enhance_preset(id.as_str()));
}
