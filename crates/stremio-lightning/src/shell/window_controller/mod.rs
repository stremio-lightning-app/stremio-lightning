//! Unified desktop `WindowController` (Focus-pause, Minimize/Tray, Always-on-Top, and PiP).
//!
//! Replaces the `ACTIVE_TRAY` thread-local global and unifies the 3 separate minimize/hide pause
//! paths (OS minimize, close-to-tray, and tray toggle-visible) behind one controller owned by
//! `shell::attach` and `Wiring`.

pub(crate) mod state;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use i_slint_backend_winit::WinitWindowAccessor;
use slint::{CloseRequestResponse, ComponentHandle};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::{Window, WindowLevel};

use crate::app::App;
use crate::plumbing::casting::CastService;
use crate::plumbing::tray::{TrayCommand, TrayHandle};
use crate::shell::focus_playback::FocusContext;
use crate::shell::pip::PipController;
use crate::shell::video_host::VideoPlayer;
use crate::{MainWindow, PlayerUi};

use state::{AlwaysOnTopDecision, CloseDecision, TrayVisibilityDecision, WindowPolicyState};

#[derive(Clone, Default)]
pub(crate) struct WindowController {
    policy: Rc<RefCell<WindowPolicyState>>,
    tray: Rc<RefCell<Option<TrayHandle>>>,
    pip: PipController,
}

impl WindowController {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn always_on_top(&self) -> bool {
        self.policy.borrow().always_on_top()
    }

    pub(crate) fn clear_tray_for_exit(&self) {
        self.policy.borrow_mut().on_tray_cleared();
        *self.tray.borrow_mut() = None;
    }

    pub(crate) fn clear_focus_pause(&self) {
        self.policy.borrow_mut().clear_focus_pause();
    }

    pub(crate) fn is_pip_active(&self) -> bool {
        self.pip.is_active()
    }

    pub(crate) fn toggle_pip(&self, window: &MainWindow, app: &App) -> Option<String> {
        let hint = self.pip.toggle(window, app, self.always_on_top());
        if self.pip.is_active() {
            self.clear_focus_pause();
        }
        hint
    }

    pub(crate) fn exit_pip(&self, window: &MainWindow, app: &App) {
        self.pip.exit(window, app, self.always_on_top());
    }

    pub(crate) fn toggle_fullscreen(&self, window: &MainWindow, app: &App) {
        if self.pip.is_active() {
            self.exit_pip(window, app);
        }
        let wanted = !window.window().is_fullscreen();
        window.window().set_fullscreen(wanted);
        window
            .global::<PlayerUi>()
            .set_fullscreen(window.window().is_fullscreen());
    }

    pub(crate) fn start_pip_drag(&self, window: &MainWindow) {
        self.pip.start_drag(window);
    }

    pub(crate) fn update_pip_drag(&self, slint_window: &slint::Window) {
        self.pip.update_drag(slint_window);
    }

    pub(crate) fn end_pip_drag(&self) {
        self.pip.end_drag();
    }

    pub(crate) fn on_window_resized(&self, size: PhysicalSize<u32>, scale: f64) {
        self.pip.on_window_resized(size, scale);
    }

    pub(crate) fn on_window_moved(&self, pos: PhysicalPosition<i32>) {
        self.pip.on_window_moved(pos);
    }

    pub(crate) fn on_focus_change(
        &self,
        window: Option<&MainWindow>,
        app: &App,
        video: &VideoPlayer,
        focused: bool,
        was_focused: bool,
    ) {
        let effects = self.policy.borrow_mut().on_focus_change(FocusContext {
            focused,
            was_focused,
            playing: window.is_some_and(|w| w.get_playing()),
            pip_active: self.pip.is_active(),
            pause_on_lost_focus: app.local_settings().read().pause_on_lost_focus,
            video_paused: video.is_paused(),
        });
        if effects.sync_account {
            app.sync_account();
        }
        if let Some(paused) = effects.set_paused {
            let _ = video.set_paused(paused);
        }
    }

    pub(crate) fn on_minimize(&self, window: Option<&MainWindow>, app: &App, video: &VideoPlayer) {
        let playing = window.is_some_and(|w| w.get_playing());
        let pause_on_minimize = app.settings().view().pause_on_minimize;
        if self
            .policy
            .borrow_mut()
            .on_minimize(playing, pause_on_minimize)
            && !video.is_paused()
        {
            let _ = video.set_paused(true);
        }
    }

    pub(crate) fn focus_window(&self, window: &MainWindow) {
        let _ = window.show();
        let _ = window.window().with_winit_window(|w: &Window| {
            w.set_minimized(false);
            w.focus_window();
        });
        self.policy.borrow_mut().on_show_window();
        if let Some(h) = self.tray.borrow().as_ref() {
            h.set_window_visible(true);
        }
    }

    pub(crate) fn install_close_handler(
        &self,
        window: &MainWindow,
        app: Arc<App>,
        video: VideoPlayer,
        cast: Arc<CastService>,
    ) {
        let weak = window.as_weak();
        let ctrl = self.clone();
        window.window().on_close_requested(move || {
            let settings = app.settings().view();
            let playing = weak.upgrade().is_some_and(|w| w.get_playing());
            match ctrl.policy.borrow_mut().on_close_request(
                settings.quit_on_close,
                playing,
                settings.pause_on_minimize,
            ) {
                CloseDecision::Quit => {
                    cast.disconnect();
                    *ctrl.tray.borrow_mut() = None;
                    let _ = slint::quit_event_loop();
                }
                CloseDecision::HideToTray { pause_video } => {
                    if pause_video && !video.is_paused() {
                        let _ = video.set_paused(true);
                    }
                    if let Some(h) = ctrl.tray.borrow().as_ref() {
                        h.set_window_visible(false);
                    }
                }
            }
            CloseRequestResponse::HideWindow
        });
    }

    pub(crate) fn spawn_tray(
        &self,
        window: &MainWindow,
        on_command: impl Fn(&MainWindow, TrayCommand) + Send + Sync + 'static,
    ) {
        if window.window().with_winit_window(|_: &Window| ()).is_none() {
            return;
        }
        let cmd_weak = window.as_weak();
        let on_command = Arc::new(on_command);
        match TrayHandle::spawn(move |cmd| {
            let w = cmd_weak.clone();
            let cb = Arc::clone(&on_command);
            let _ = w.upgrade_in_event_loop(move |window| cb(&window, cmd));
        }) {
            Ok(handle) => {
                *self.tray.borrow_mut() = Some(handle);
                self.policy.borrow_mut().on_tray_ready();
            }
            Err(err) => {
                eprintln!("[tray] {err}");
            }
        }
    }

    pub(crate) fn handle_tray_command(
        &self,
        window: &MainWindow,
        app: &App,
        video: &VideoPlayer,
        cast: &CastService,
        cmd: TrayCommand,
    ) {
        match cmd {
            TrayCommand::Show => self.focus_window(window),
            TrayCommand::ToggleVisible => {
                let pause_on_min = app.settings().view().pause_on_minimize;
                match self
                    .policy
                    .borrow_mut()
                    .on_tray_toggle_visible(window.get_playing(), pause_on_min)
                {
                    TrayVisibilityDecision::Show => self.focus_window(window),
                    TrayVisibilityDecision::Hide { pause_video } => {
                        if pause_video && !video.is_paused() {
                            let _ = video.set_paused(true);
                        }
                        let _ = window.hide();
                        if let Some(h) = self.tray.borrow().as_ref() {
                            h.set_window_visible(false);
                        }
                    }
                }
            }
            TrayCommand::ToggleAlwaysOnTop => {
                let blocked = window.window().is_fullscreen() || self.pip.is_active();
                match self
                    .policy
                    .borrow_mut()
                    .on_tray_toggle_always_on_top(blocked)
                {
                    AlwaysOnTopDecision::SyncTrayOnly(current) => {
                        if let Some(h) = self.tray.borrow().as_ref() {
                            h.set_always_on_top(current);
                        }
                    }
                    AlwaysOnTopDecision::Apply(next) => {
                        let _ = window.window().with_winit_window(|w: &Window| {
                            w.set_window_level(if next {
                                WindowLevel::AlwaysOnTop
                            } else {
                                WindowLevel::Normal
                            });
                        });
                        if let Some(h) = self.tray.borrow().as_ref() {
                            h.set_always_on_top(next);
                        }
                    }
                }
            }
            TrayCommand::Quit => {
                cast.disconnect();
                self.clear_tray_for_exit();
                let _ = slint::quit_event_loop();
            }
        }
    }
}

#[cfg(test)]
mod tests;
