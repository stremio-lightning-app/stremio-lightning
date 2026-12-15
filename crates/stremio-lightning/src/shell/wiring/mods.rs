//! Mods Screen (Plugins, Themes, Settings, armed Remove) thin effect dispatcher.

use super::Wiring;
use crate::app::{DisarmTimer, ModsEffect, ModsOutcome};
use crate::shell;
use slint::ComponentHandle;

use crate::{MainWindow, ModsUi, PlayerUi};

const DISARM_MS: u64 = 5000;

impl Wiring {
    pub(crate) fn init_mods(&self) {
        let (data, skip_submit_shown) = self.app.mods().init();
        self.set_skip_submit_button(skip_submit_shown);
        self.apply_video_enhancer(false);
        self.apply_seek_thumbnails();
        if let Some(window) = self.window.upgrade() {
            shell::view::show_mods(&window, &data);
        }
    }

    pub(super) fn select_mods_page(&self, id: String) {
        let outcome = self.app.mods().select_page(&id);
        self.apply_mods_outcome(outcome);
    }

    pub(super) fn toggle_mod(&self, filename: String, enabled: bool) {
        if let Some(outcome) = self.app.mods().toggle(&filename, enabled) {
            self.apply_mods_outcome(outcome);
        }
    }

    pub(super) fn pick_plugin(&self, filename: String) {
        let outcome = self.app.mods().pick_plugin(filename);
        self.apply_mods_outcome(outcome);
    }

    pub(super) fn edit_plugin_setting(&self, key: String, value: serde_json::Value) {
        let data = self.app.mods().edit_setting(&key, &value);
        if let Some(window) = self.window.upgrade() {
            shell::view::show_mods(&window, &data);
        }
    }

    pub(super) fn save_plugin_settings(&self) {
        if let Some(outcome) = self.app.mods().save_settings() {
            self.apply_mods_outcome(outcome);
        }
    }

    pub(super) fn remove_mod(&self, id: String) {
        if let Some(outcome) = self.app.mods().arm_or_remove(&id) {
            self.apply_mods_outcome(outcome);
        }
    }

    pub(super) fn dismiss_mods_remove(&self) {
        if let Some(data) = self.app.mods().dismiss_remove() {
            self.mods_disarm.stop();
            if let Some(window) = self.window.upgrade() {
                shell::view::show_mods(&window, &data);
            }
        }
    }

    fn apply_mods_outcome(&self, outcome: ModsOutcome) {
        match outcome.disarm_timer {
            DisarmTimer::Unchanged => {}
            DisarmTimer::Stop => self.mods_disarm.stop(),
            DisarmTimer::Start => self.restart_disarm(),
        }
        match outcome.effect {
            ModsEffect::None => {}
            ModsEffect::ApplyThemes => self.apply_themes(),
            ModsEffect::ApplyVideoEnhancer { disable_shaders } => {
                self.apply_video_enhancer(disable_shaders);
            }
            ModsEffect::ApplySeekThumbnails => self.apply_seek_thumbnails(),
            ModsEffect::ClearFocusPause => self.window_ctrl.clear_focus_pause(),
            ModsEffect::SyncSkipSubmitButton(shown) => self.set_skip_submit_button(shown),
        }
        if let Some(window) = self.window.upgrade() {
            if let Some(page) = outcome.page {
                window.global::<ModsUi>().set_page(page.into());
            }
            shell::view::show_mods(&window, &outcome.data);
        }
    }

    fn set_skip_submit_button(&self, shown: bool) {
        self.player_session.set_skip_submit_shown(shown);
        if let Some(window) = self.window.upgrade() {
            window.global::<PlayerUi>().set_skip_submit(shown);
        }
    }

    fn restart_disarm(&self) {
        let app = self.app.clone();
        self.mods_disarm.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(DISARM_MS),
            move || app.mods().disarm_timeout(),
        );
    }

    pub(super) fn after_mod_action(&self, notice: Option<crate::screens::mods::Notice>) {
        let data = self.app.mods().rebuild(notice);
        if let Some(window) = self.window.upgrade() {
            shell::view::show_mods(&window, &data);
        }
    }

    fn apply_themes(&self) {
        let data_dir = self.app.data_dir().to_path_buf();
        let enabled = self.app.local_settings().read().enabled_themes.clone();
        let logs = self.app.logs().clone();
        let _ = self.window.upgrade_in_event_loop(move |window| {
            crate::shell::theme_apply::apply_and_record(&window, &data_dir, &enabled, &logs);
        });
    }
}

pub(super) fn wire(window: &MainWindow, wiring: &Wiring) {
    let ui = window.global::<ModsUi>();
    let w = wiring.clone();
    ui.on_select_page(move |page| w.select_mods_page(page.to_string()));
    let w = wiring.clone();
    ui.on_toggle_mod(move |filename, enabled| w.toggle_mod(filename.to_string(), enabled));
    let w = wiring.clone();
    ui.on_remove_mod(move |filename| w.remove_mod(filename.to_string()));
    let w = wiring.clone();
    ui.on_dismiss_remove(move || w.dismiss_mods_remove());
    let w = wiring.clone();
    ui.on_pick_settings_plugin(move |filename| w.pick_plugin(filename.to_string()));
    let w = wiring.clone();
    ui.on_edit_settings_toggle(move |key, on| {
        w.edit_plugin_setting(key.to_string(), serde_json::Value::Bool(on))
    });
    let w = wiring.clone();
    ui.on_edit_settings_text(move |key, text| {
        w.edit_plugin_setting(key.to_string(), serde_json::Value::String(text.to_string()))
    });
    let w = wiring.clone();
    ui.on_edit_settings_number(move |key, number| {
        if let Some(n) = serde_json::Number::from_f64(f64::from(number)) {
            w.edit_plugin_setting(key.to_string(), serde_json::Value::Number(n));
        }
    });
    let w = wiring.clone();
    ui.on_save_settings(move || w.save_plugin_settings());
}
