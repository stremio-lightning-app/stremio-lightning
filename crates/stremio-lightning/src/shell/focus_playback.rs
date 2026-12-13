use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FocusContext {
    pub focused: bool,
    pub was_focused: bool,
    pub playing: bool,
    pub pip_active: bool,
    pub pause_on_lost_focus: bool,
    pub video_paused: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FocusEffects {
    pub sync_account: bool,
    pub set_paused: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FocusPlaybackState {
    paused_by_focus: bool,
    paused_by_minimize: bool,
}

impl FocusPlaybackState {
    pub fn on_focus_change(&mut self, ctx: FocusContext) -> FocusEffects {
        match (ctx.was_focused, ctx.focused) {
            (true, false) => {
                if ctx.playing
                    && !ctx.pip_active
                    && ctx.pause_on_lost_focus
                    && !ctx.video_paused
                    && !self.paused_by_minimize
                {
                    self.paused_by_focus = true;
                    FocusEffects {
                        sync_account: false,
                        set_paused: Some(true),
                    }
                } else {
                    self.paused_by_focus = false;
                    FocusEffects::default()
                }
            }
            (false, true) => {
                self.paused_by_minimize = false;
                let was_paused_by_focus = std::mem::take(&mut self.paused_by_focus);
                let set_paused = (was_paused_by_focus
                    && ctx.playing
                    && !ctx.pip_active
                    && ctx.pause_on_lost_focus)
                    .then_some(false);
                FocusEffects {
                    sync_account: true,
                    set_paused,
                }
            }
            _ => FocusEffects::default(),
        }
    }

    pub fn on_minimize_pause(&mut self) {
        self.paused_by_focus = false;
        self.paused_by_minimize = true;
    }

    pub fn clear_focus_pause(&mut self) {
        self.paused_by_focus = false;
        self.paused_by_minimize = false;
    }
}

#[derive(Clone, Default)]
pub(crate) struct FocusPlayback {
    state: Arc<Mutex<FocusPlaybackState>>,
}

impl FocusPlayback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_focus_change(&self, ctx: FocusContext) -> FocusEffects {
        self.state.lock().unwrap().on_focus_change(ctx)
    }

    pub fn on_minimize_pause(&self) {
        self.state.lock().unwrap().on_minimize_pause();
    }

    pub fn clear_focus_pause(&self) {
        self.state.lock().unwrap().clear_focus_pause();
    }
}

#[cfg(test)]
#[path = "focus_playback_tests.rs"]
mod tests;
