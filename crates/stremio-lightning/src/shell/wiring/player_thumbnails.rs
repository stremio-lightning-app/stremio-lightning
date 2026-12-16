//! Wiring for Seekbar Preview Thumbnails: bridges `PlayerUi` hover callbacks, active stream
//! lifecycle, and `builtin:seek-thumbnails` toggle to `ThumbnailWorker`.

use std::sync::Arc;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};

use super::Wiring;
use crate::plumbing::player::{DecodedThumb, ThumbnailWorker};
use crate::{MainWindow, PlayerUi};

pub(super) fn create_worker(window: Weak<MainWindow>) -> Arc<ThumbnailWorker> {
    let worker_holder: Arc<std::sync::OnceLock<Arc<ThumbnailWorker>>> =
        Arc::new(std::sync::OnceLock::new());
    let weak_holder = Arc::clone(&worker_holder);
    let worker = Arc::new(ThumbnailWorker::new(Arc::new(
        move |generation, _time_secs, frame: Option<DecodedThumb>| {
            let current_gen = weak_holder
                .get()
                .map(|w| w.generation())
                .unwrap_or(generation);
            if generation != current_gen {
                return;
            }
            let _ = window.upgrade_in_event_loop(move |win| {
                let ui = win.global::<PlayerUi>();
                if !ui.get_seek_thumb_enabled() || ui.get_pip() {
                    return;
                }
                match frame {
                    Some(frame) => {
                        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                            &frame.rgba,
                            frame.width,
                            frame.height,
                        );
                        ui.set_seek_thumb(Image::from_rgba8(buffer));
                        ui.set_seek_thumb_ready(true);
                    }
                    None => {
                        ui.set_seek_thumb_ready(false);
                    }
                }
            });
        },
    )));
    let _ = worker_holder.set(Arc::clone(&worker));
    worker
}

impl Wiring {
    pub(crate) fn apply_seek_thumbnails(&self) {
        let enabled = self.app.local_settings().read().seek_thumbnails;
        self.thumbnails.set_enabled(enabled);
        if let Some(window) = self.window.upgrade() {
            let ui = window.global::<PlayerUi>();
            ui.set_seek_thumb_enabled(enabled);
            if !enabled {
                ui.set_seek_thumb_ready(false);
            }
        }
    }

    pub(crate) fn set_thumbnail_stream(&self, url: Option<String>) {
        self.thumbnails.set_stream(url);
        if let Some(window) = self.window.upgrade() {
            window.global::<PlayerUi>().set_seek_thumb_ready(false);
        }
    }

    pub(crate) fn clear_thumbnails(&self) {
        self.thumbnails.clear();
        if let Some(window) = self.window.upgrade() {
            window.global::<PlayerUi>().set_seek_thumb_ready(false);
        }
    }

    pub(super) fn player_seek_hover(&self, time: f32) {
        if self.window_ctrl.is_pip_active() || !self.app.local_settings().read().seek_thumbnails {
            return;
        }
        let _ = self.thumbnails.request(f64::from(time));
    }

    pub(super) fn player_seek_hover_end(&self) {
        self.thumbnails.cancel_hover();
        if let Some(window) = self.window.upgrade() {
            window.global::<PlayerUi>().set_seek_thumb_ready(false);
        }
    }
}

pub(super) fn wire(window: &MainWindow, wiring: &Wiring) {
    let ui = window.global::<PlayerUi>();
    let w = wiring.clone();
    ui.on_seek_hover(move |time| w.player_seek_hover(time));
    let w = wiring.clone();
    ui.on_seek_hover_end(move || w.player_seek_hover_end());
}
