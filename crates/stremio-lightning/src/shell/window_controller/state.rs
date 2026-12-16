//! Pure, Slint-free window policy state machine for `WindowController`.
//!
//! Unifies focus-pause, minimize/close-to-tray pause, window visibility, and always-on-top rules
//! in one place so all 3 minimize/hide paths share identical behavior and can be unit-tested
//! without winit, Slint, or a system tray.

use crate::shell::focus_playback::{FocusContext, FocusEffects, FocusPlaybackState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseDecision {
    Quit,
    HideToTray { pause_video: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayVisibilityDecision {
    Show,
    Hide { pause_video: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AlwaysOnTopDecision {
    SyncTrayOnly(bool),
    Apply(bool),
}

pub(crate) fn should_quit_on_close(quit_on_close: bool, tray_available: bool) -> bool {
    quit_on_close || !tray_available
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WindowPolicyState {
    focus: FocusPlaybackState,
    visible: bool,
    always_on_top: bool,
    tray_available: bool,
}

impl Default for WindowPolicyState {
    fn default() -> Self {
        Self {
            focus: FocusPlaybackState::default(),
            visible: true,
            always_on_top: false,
            tray_available: false,
        }
    }
}

impl WindowPolicyState {
    pub(crate) fn on_tray_ready(&mut self) {
        self.tray_available = true;
    }

    pub(crate) fn on_tray_cleared(&mut self) {
        self.tray_available = false;
    }

    pub(crate) fn always_on_top(&self) -> bool {
        self.always_on_top
    }

    pub(crate) fn on_focus_change(&mut self, ctx: FocusContext) -> FocusEffects {
        self.focus.on_focus_change(ctx)
    }

    pub(crate) fn clear_focus_pause(&mut self) {
        self.focus.clear_focus_pause();
    }

    /// Unified minimize/hide pause check used by OS minimize, close-to-tray, and tray ToggleVisible.
    pub(crate) fn on_minimize(&mut self, playing: bool, pause_on_minimize: bool) -> bool {
        if playing && pause_on_minimize {
            self.focus.on_minimize_pause();
            true
        } else {
            false
        }
    }

    pub(crate) fn on_close_request(
        &mut self,
        quit_on_close: bool,
        playing: bool,
        pause_on_minimize: bool,
    ) -> CloseDecision {
        if should_quit_on_close(quit_on_close, self.tray_available) {
            self.tray_available = false;
            return CloseDecision::Quit;
        }
        let pause_video = self.on_minimize(playing, pause_on_minimize);
        self.visible = false;
        CloseDecision::HideToTray { pause_video }
    }

    pub(crate) fn on_tray_toggle_visible(
        &mut self,
        playing: bool,
        pause_on_minimize: bool,
    ) -> TrayVisibilityDecision {
        if self.visible {
            let pause_video = self.on_minimize(playing, pause_on_minimize);
            self.visible = false;
            TrayVisibilityDecision::Hide { pause_video }
        } else {
            self.visible = true;
            TrayVisibilityDecision::Show
        }
    }

    pub(crate) fn on_tray_toggle_always_on_top(
        &mut self,
        blocked_by_fullscreen_or_pip: bool,
    ) -> AlwaysOnTopDecision {
        if blocked_by_fullscreen_or_pip {
            return AlwaysOnTopDecision::SyncTrayOnly(self.always_on_top);
        }
        self.always_on_top = !self.always_on_top;
        AlwaysOnTopDecision::Apply(self.always_on_top)
    }

    pub(crate) fn on_show_window(&mut self) {
        self.visible = true;
    }
}
