//! Per-window OpenGL playback state machine driven by `shell::video_host`.

use std::rc::Rc;

use slint::{ComponentHandle, GraphicsAPI, Weak};

use crate::plumbing::logs::Logs;
use crate::plumbing::player::{
    is_software_gl_renderer, player_unavailable, DesiredSettings, MpvSession, PlayerConfig, Status,
};
use crate::MainWindow;

const UNAVAILABLE: &str = "video playback is not available in this window";

pub(super) type StatusListener = Rc<dyn Fn(Status)>;
pub(super) type RendererListener = Rc<dyn Fn(bool)>;

#[derive(Default)]
pub(super) struct HostState {
    pub(super) session: Option<MpvSession>,
    pub(super) gl_available: bool,
    pub(super) software_gl: Option<bool>,
    pub(super) config: Option<PlayerConfig>,
    pub(super) desired: DesiredSettings,
    pub(super) active_url: Option<String>,
    pub(super) shaders_applied: bool,
    pub(super) reset_session: bool,
    pub(super) pending_play: Option<(String, f64)>,
    pub(super) pending_error: Option<String>,
    pub(super) teardown_requested: bool,
    pub(super) showing: bool,
    pub(super) status: Status,
    pub(super) listener: Option<StatusListener>,
    pub(super) renderer_listener: Option<RendererListener>,
}

impl HostState {
    pub(super) fn on_setup(&mut self, api: &GraphicsAPI<'_>) {
        let is_software = match api {
            GraphicsAPI::NativeOpenGL { get_proc_address } => {
                self.gl_available = true;
                // SAFETY: RenderingSetup guarantees the host OpenGL context is current.
                unsafe { is_software_gl_renderer(get_proc_address) }
            }
            _ => {
                self.gl_available = false;
                false
            }
        };
        self.software_gl = Some(is_software);
        if let Some(listener) = self.renderer_listener.as_ref() {
            listener(is_software);
        }
    }

    pub(super) fn on_teardown(&mut self) {
        self.gl_available = false;
        self.software_gl = None;
        self.shaders_applied = false;
        self.reset_session = false;
        self.active_url = None;
        drop(self.session.take());
        if let Some(listener) = self.renderer_listener.as_ref() {
            listener(false);
        }
    }

    pub(super) fn on_before_rendering(
        &mut self,
        api: &GraphicsAPI<'_>,
        weak: &Weak<MainWindow>,
        logs: &Logs,
    ) {
        if self.teardown_requested && self.pending_play.is_none() && !self.showing {
            self.teardown_requested = false;
            self.shaders_applied = false;
            self.reset_session = false;
            drop(self.session.take());
            return;
        }
        self.teardown_requested = false;
        if self.reset_session {
            self.reset_session = false;
            self.shaders_applied = false;
            self.status.loaded = false;
            self.status.ended = false;
            self.status.error.clear();
            if let Some(old) = self.session.take() {
                old.stop();
            }
        }
        if let Some((url, resume_at)) = self.pending_play.take() {
            if let Some(error) = self.start_or_load(api, weak, logs, &url, resume_at) {
                self.pending_error = Some(format!("Can't play this stream: {error}"));
            }
        }
        if self.showing {
            if let (Some(s), Some(w)) = (self.session.as_ref(), weak.upgrade()) {
                let size = w.window().size();
                s.draw(size.width as i32, size.height as i32);
            }
        }
    }

    fn start_or_load(
        &mut self,
        api: &GraphicsAPI<'_>,
        weak: &Weak<MainWindow>,
        logs: &Logs,
        url: &str,
        resume_at: f64,
    ) -> Option<String> {
        if let Some(existing) = self.session.as_mut() {
            return existing.load_stream(url, resume_at).err();
        }
        let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
            return Some(UNAVAILABLE.to_owned());
        };
        let frame_weak = weak.clone();
        let cfg_path = self
            .config
            .as_ref()
            .and_then(|c| c.mpv_config_path.as_deref());
        match MpvSession::open(get_proc_address, cfg_path, logs, move || {
            let _ = frame_weak.upgrade_in_event_loop(|w| w.window().request_redraw());
        }) {
            Ok(mut created) => {
                created.apply_desired(self.config.as_ref(), self.desired.clone());
                self.shaders_applied = self
                    .desired
                    .glsl_shaders
                    .as_deref()
                    .is_some_and(|s| !s.is_empty());
                let err = created.load_stream(url, resume_at).err();
                self.session = Some(created);
                err
            }
            Err(error) => {
                player_unavailable(logs, &error);
                Some(error)
            }
        }
    }

    pub(super) fn poll_tick(
        &mut self,
        logs: &Logs,
    ) -> Option<(Status, Option<StatusListener>, bool)> {
        if let Some(error) = self.pending_error.take() {
            self.status.loaded = false;
            self.status.error = error;
            return Some((self.status.clone(), self.listener.clone(), false));
        }
        let previous = self.status.clone();
        let next = self.session.as_mut()?.poll_status(&previous, logs)?;
        self.status = next.clone();
        Some((next, self.listener.clone(), self.showing))
    }
}
