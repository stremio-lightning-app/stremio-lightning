//! Thin Slint OpenGL + timer adapter over `plumbing::player::PlayerEngine`.
//!
//! Bridges `RenderingNotifier` callbacks, `slint::Timer` polling, and redraw requests onto
//! `PlayerEngine<MpvSession>` without holding playback state or mpv property names.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use slint::{ComponentHandle, GraphicsAPI, RenderingState, Timer, TimerMode, Weak};
use stremio_core::types::player::VideoScale;

use crate::plumbing::logs::Logs;
use crate::plumbing::player::{
    is_software_gl_renderer, player_unavailable, MpvSession, PlayerConfig, PlayerEngine, Status,
    UNAVAILABLE,
};
use crate::MainWindow;

const TICK: Duration = Duration::from_millis(200);

type StatusListener = Rc<dyn Fn(Status)>;
type RendererListener = Rc<dyn Fn(bool)>;

#[derive(Default)]
struct Listeners {
    status: Option<StatusListener>,
    renderer: Option<RendererListener>,
}

#[derive(Clone)]
pub(crate) struct VideoPlayer {
    weak: Weak<MainWindow>,
    engine: Rc<RefCell<PlayerEngine<MpvSession>>>,
    listeners: Rc<RefCell<Listeners>>,
    events: Rc<Timer>,
}

impl VideoPlayer {
    pub(crate) fn install(window: &MainWindow, logs: Arc<Logs>) -> Self {
        let engine = Rc::new(RefCell::new(PlayerEngine::<MpvSession>::default()));
        let listeners = Rc::new(RefCell::new(Listeners::default()));
        let installed = window.window().set_rendering_notifier({
            let (engine, listeners, logs, weak) = (
                engine.clone(),
                listeners.clone(),
                logs.clone(),
                window.as_weak(),
            );
            move |rendering, api| match rendering {
                RenderingState::RenderingSetup => {
                    let (gl_available, is_software) = match api {
                        GraphicsAPI::NativeOpenGL { get_proc_address } => {
                            // SAFETY: RenderingSetup guarantees the host OpenGL context is current.
                            (true, unsafe { is_software_gl_renderer(get_proc_address) })
                        }
                        _ => (false, false),
                    };
                    engine.borrow_mut().on_gl_setup(gl_available, is_software);
                    if let Some(cb) = listeners.borrow().renderer.as_ref() {
                        cb(is_software);
                    }
                }
                RenderingState::BeforeRendering => {
                    let draw_size = weak.upgrade().map(|w| {
                        let s = w.window().size();
                        (s.width as i32, s.height as i32)
                    });
                    engine.borrow_mut().on_before_rendering(
                        |cfg_path, software_gl| {
                            let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
                                return Err(UNAVAILABLE.to_owned());
                            };
                            let frame_weak = weak.clone();
                            MpvSession::open(
                                get_proc_address,
                                cfg_path,
                                software_gl,
                                &logs,
                                move || {
                                    let _ = frame_weak
                                        .upgrade_in_event_loop(|w| w.window().request_redraw());
                                },
                            )
                        },
                        draw_size,
                        &logs,
                    );
                }
                RenderingState::RenderingTeardown => {
                    engine.borrow_mut().on_gl_teardown();
                    if let Some(cb) = listeners.borrow().renderer.as_ref() {
                        cb(false);
                    }
                }
                _ => {}
            }
        });
        if let Err(error) = installed {
            player_unavailable(&logs, &error.to_string());
        }

        let events = Timer::default();
        events.start(TimerMode::Repeated, TICK, {
            let (engine, listeners, logs, weak) = (
                engine.clone(),
                listeners.clone(),
                logs.clone(),
                window.as_weak(),
            );
            move || {
                let Some((next, redraw)) = engine.borrow_mut().poll_tick(&logs) else {
                    return;
                };
                if redraw {
                    if let Some(w) = weak.upgrade() {
                        w.window().request_redraw();
                    }
                }
                let listener = listeners.borrow().status.clone();
                if let Some(listener) = listener {
                    listener(next);
                }
            }
        });
        events.stop();
        Self {
            weak: window.as_weak(),
            engine,
            listeners,
            events: Rc::new(events),
        }
    }

    fn request_redraw(&self) {
        if let Some(w) = self.weak.upgrade() {
            w.window().request_redraw();
        }
    }

    pub(crate) fn listen(&self, listener: impl Fn(Status) + 'static) {
        self.listeners.borrow_mut().status = Some(Rc::new(listener));
    }

    pub(crate) fn listen_renderer(&self, listener: impl Fn(bool) + 'static) {
        let listener: RendererListener = Rc::new(listener);
        self.listeners.borrow_mut().renderer = Some(Rc::clone(&listener));
        if let Some(is_software) = self.engine.borrow().software_gl() {
            listener(is_software);
        }
    }

    pub(crate) fn show(&self, showing: bool) {
        self.engine.borrow_mut().set_showing(showing);
    }

    pub(crate) fn status(&self) -> Status {
        self.engine.borrow().status()
    }

    pub(crate) fn play(&self, url: &str, resume_at: f64) -> Result<(), String> {
        let effect = self.engine.borrow_mut().play(url, resume_at)?;
        if effect.start_timer && !self.events.running() {
            self.events.restart();
        }
        if effect.needs_redraw {
            self.request_redraw();
        }
        Ok(())
    }

    pub(crate) fn stop(&self) {
        self.events.stop();
        if self.engine.borrow_mut().stop() {
            self.request_redraw();
        }
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.engine.borrow().is_paused()
    }

    pub(crate) fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.engine.borrow().set_paused(paused)
    }

    pub(crate) fn seek(&self, time: f64) -> Result<(), String> {
        self.engine.borrow().seek(time)
    }

    pub(crate) fn set_volume(&self, v: f64) -> Result<(), String> {
        self.engine.borrow_mut().set_volume(v)
    }

    pub(crate) fn set_muted(&self, m: bool) -> Result<(), String> {
        self.engine.borrow_mut().set_muted(m)
    }

    pub(crate) fn set_speed(&self, v: f64) -> Result<(), String> {
        self.engine.borrow_mut().set_speed(v)
    }

    pub(crate) fn select_audio(&self, id: &str) -> Result<(), String> {
        self.engine.borrow().select_audio(id)
    }

    pub(crate) fn select_subtitles(&self, id: Option<&str>) -> Result<(), String> {
        self.engine.borrow().select_subtitles(id)
    }

    pub(crate) fn add_subtitles(&self, url: &str, title: &str, lang: &str) -> Result<(), String> {
        self.engine.borrow().add_subtitles(url, title, lang)
    }

    pub(crate) fn set_subtitles_scale(&self, v: f64) -> Result<(), String> {
        self.engine.borrow().set_subtitles_scale(v)
    }

    pub(crate) fn subtitles_vertical_offset(&self) -> f64 {
        self.engine.borrow().subtitles_vertical_offset()
    }

    pub(crate) fn set_subtitles_vertical_offset(&self, offset: f64) -> Result<f64, String> {
        let (clamped, redraw, result) = self
            .engine
            .borrow_mut()
            .set_subtitles_vertical_offset(offset);
        if redraw {
            self.request_redraw();
        }
        result.map(|()| clamped)
    }

    pub(crate) fn set_subtitles_clearance(&self, clearance: f64) {
        if self.engine.borrow_mut().set_subtitles_clearance(clearance) {
            self.request_redraw();
        }
    }

    pub(crate) fn set_subtitles_delay(&self, v: f64) -> Result<(), String> {
        self.engine.borrow().set_subtitles_delay(v)
    }

    pub(crate) fn set_scale(&self, scale: VideoScale) -> Result<(), String> {
        self.engine.borrow_mut().set_scale(scale)
    }

    pub(crate) fn set_video_enhance(&self, shaders: String) {
        self.engine.borrow_mut().set_video_enhance(shaders);
    }

    pub(crate) fn apply_settings(&self, settings: &PlayerConfig) {
        self.engine.borrow_mut().apply_settings(settings);
    }
}
