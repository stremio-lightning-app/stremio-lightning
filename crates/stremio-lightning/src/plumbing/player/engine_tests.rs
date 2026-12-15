//! Lifecycle tests for `PlayerEngine` using an in-memory `FakeBackend` adapter.

use std::cell::RefCell;
use std::rc::Rc;

use stremio_core::types::player::VideoScale;

use super::backend::{PlayEffect, PlayerBackend};
use super::engine::{PlayerEngine, UNAVAILABLE};
use super::{DesiredSettings, PlayerConfig, Status};
use crate::plumbing::logs::Logs;

#[derive(Default)]
struct FakeLog {
    loaded: Vec<(String, f64)>,
    draws: Vec<(i32, i32)>,
    stops: usize,
    applied_shaders: Vec<String>,
    applied_desired: Vec<DesiredSettings>,
    next_status: Option<Status>,
}

struct FakeBackend {
    log: Rc<RefCell<FakeLog>>,
}

impl FakeBackend {
    fn new(log: Rc<RefCell<FakeLog>>) -> Self {
        Self { log }
    }
}

impl PlayerBackend for FakeBackend {
    fn draw(&self, width: i32, height: i32) {
        self.log.borrow_mut().draws.push((width, height));
    }
    fn load_stream(&mut self, url: &str, resume_at: f64) -> Result<(), String> {
        self.log
            .borrow_mut()
            .loaded
            .push((url.to_owned(), resume_at));
        Ok(())
    }
    fn stop(&self) {
        self.log.borrow_mut().stops += 1;
    }
    fn is_paused(&self) -> Option<bool> {
        Some(false)
    }
    fn set_paused(&self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn seek(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn set_volume(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn set_muted(&self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn set_speed(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn select_audio(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn select_subtitles(&self, _: Option<&str>) -> Result<(), String> {
        Ok(())
    }
    fn add_subtitles(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_subtitles_scale(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn set_subtitles_delay(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn apply_scale(&self, _: VideoScale) {}
    fn apply_config(&self, _: &PlayerConfig) {}
    fn apply_desired(&self, _: Option<&PlayerConfig>, desired: DesiredSettings) {
        self.log.borrow_mut().applied_desired.push(desired);
    }
    fn apply_subtitles_position(&self, _: f64, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn apply_video_enhance(&self, glsl_shaders: &str) -> Result<(), String> {
        self.log
            .borrow_mut()
            .applied_shaders
            .push(glsl_shaders.to_owned());
        Ok(())
    }
    fn poll_status(&mut self, _: &Status, _: &Logs) -> Option<Status> {
        self.log.borrow_mut().next_status.take()
    }
}

#[test]
fn play_before_gl_setup_fails_then_lazy_opens_and_tears_down() {
    let logs = Logs::new();
    let log = Rc::new(RefCell::new(FakeLog::default()));
    let mut engine = PlayerEngine::<FakeBackend>::default();

    assert_eq!(
        engine.play("https://a.mp4", 0.0),
        Err(UNAVAILABLE.to_owned())
    );

    engine.on_gl_setup(true, false);
    assert_eq!(
        engine.play("https://a.mp4", 12.5).unwrap(),
        PlayEffect {
            needs_redraw: true,
            start_timer: true
        }
    );
    // Pre-init settings buffer without error while pending_play is queued.
    assert!(engine.set_volume(75.0).is_ok());
    assert!(engine.set_speed(1.5).is_ok());
    engine.set_video_enhance("Anime4K.glsl".to_owned());
    engine.set_showing(true);

    let log_c = Rc::clone(&log);
    engine.on_before_rendering(
        move |_, sw| {
            assert!(!sw);
            Ok(FakeBackend::new(log_c))
        },
        Some((1280, 720)),
        &logs,
    );
    assert_eq!(
        log.borrow().loaded,
        vec![("https://a.mp4".to_owned(), 12.5)]
    );
    assert_eq!(log.borrow().draws, vec![(1280, 720)]);
    assert_eq!(
        log.borrow().applied_desired[0].glsl_shaders.as_deref(),
        Some("Anime4K.glsl")
    );

    // Next play reuses live backend without needing a redraw to open.
    assert_eq!(
        engine.play("https://b.mp4", 0.0).unwrap(),
        PlayEffect {
            needs_redraw: false,
            start_timer: true
        }
    );
    assert_eq!(log.borrow().loaded.len(), 2);

    // Stop requests deferred teardown; next frame drops backend.
    assert!(engine.stop());
    assert_eq!(log.borrow().stops, 1);
    engine.on_before_rendering(|_, _| unreachable!("must teardown, not open"), None, &logs);
    assert!(engine.set_paused(true).is_err());
}

#[test]
fn software_gl_strips_shaders_both_on_open_and_live_update() {
    let logs = Logs::new();
    let log = Rc::new(RefCell::new(FakeLog::default()));
    let mut engine = PlayerEngine::<FakeBackend>::default();

    engine.on_gl_setup(true, true);
    engine.set_video_enhance("KrigBilateral.glsl".to_owned());
    engine.play("https://a.mp4", 0.0).unwrap();

    let log_c = Rc::clone(&log);
    engine.on_before_rendering(
        move |_, sw| {
            assert!(sw);
            Ok(FakeBackend::new(log_c))
        },
        None,
        &logs,
    );
    assert_eq!(log.borrow().applied_desired[0].glsl_shaders, None);

    engine.set_video_enhance("Anime4K.glsl".to_owned());
    assert_eq!(log.borrow().applied_shaders, vec!["".to_owned()]);
}

#[test]
fn open_failure_surfaces_error_on_next_poll_tick() {
    let logs = Logs::new();
    let mut engine = PlayerEngine::<FakeBackend>::default();
    engine.on_gl_setup(true, false);
    engine.play("https://a.mp4", 0.0).unwrap();
    engine.on_before_rendering(|_, _| Err("no gl".to_owned()), None, &logs);

    let (status, redraw) = engine.poll_tick(&logs).expect("pending error must surface");
    assert!(!redraw);
    assert!(!status.loaded);
    assert!(status.error.contains("no gl"));
}

#[test]
fn subtitles_vertical_offset_tracks_player_tweaks_settings_changes_and_stop() {
    let mut engine = PlayerEngine::<FakeBackend>::default();
    assert_eq!(engine.subtitles_vertical_offset(), 5.0);

    let mut cfg = PlayerConfig {
        subtitles_offset: 12,
        ..PlayerConfig::default()
    };
    engine.apply_settings(&cfg);
    assert_eq!(engine.subtitles_vertical_offset(), 12.0);

    let (clamped, _, _) = engine.set_subtitles_vertical_offset(24.0);
    assert_eq!(clamped, 24.0);
    assert_eq!(engine.subtitles_vertical_offset(), 24.0);

    cfg.subtitles_bold = true;
    engine.apply_settings(&cfg);
    assert_eq!(engine.subtitles_vertical_offset(), 24.0);

    engine.stop();
    assert_eq!(engine.subtitles_vertical_offset(), 12.0);
    cfg.subtitles_offset = 8;
    engine.apply_settings(&cfg);
    assert_eq!(engine.subtitles_vertical_offset(), 8.0);
}
