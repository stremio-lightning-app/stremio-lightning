//! Lazy-spawned background worker for seekbar preview thumbnails.
//! Zero CPU, RAM, or network work until the first seekbar hover; tears down cleanly on stop,
//! stream change, or plugin disable.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use super::thumbnails_sw::SwMpvRenderer;
pub(crate) use super::thumbnails_sw::{DecodedThumb, DEFAULT_THUMB_WIDTH};

pub(crate) type ThumbCallback = Arc<dyn Fn(u64, f64, DecodedThumb) + Send + Sync>;

struct SharedSlot {
    pending: Option<(u64, f64)>,
    shutdown: bool,
}

struct ActiveWorker {
    stream_url: String,
    slot: Arc<(Mutex<SharedSlot>, Condvar)>,
    cancelled: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ActiveWorker {
    fn shutdown(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
            guard.shutdown = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ActiveWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct WorkerState {
    enabled: bool,
    stream_url: Option<String>,
    generation: u64,
    active: Option<ActiveWorker>,
}

/// Manages the lifecycle of a single lazy-spawned thumbnail extraction thread.
pub(crate) struct ThumbnailWorker {
    state: Mutex<WorkerState>,
    on_frame: ThumbCallback,
}

impl ThumbnailWorker {
    pub(crate) fn new(on_frame: ThumbCallback) -> Self {
        Self {
            state: Mutex::new(WorkerState {
                enabled: true,
                stream_url: None,
                generation: 0,
                active: None,
            }),
            on_frame,
        }
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        let to_drop = {
            let mut state = self.state.lock().unwrap();
            if state.enabled == enabled {
                return;
            }
            state.enabled = enabled;
            state.generation = state.generation.wrapping_add(1);
            if !enabled {
                state.active.take()
            } else {
                None
            }
        };
        drop(to_drop);
    }

    pub(crate) fn set_stream(&self, url: Option<String>) {
        let to_drop = {
            let mut state = self.state.lock().unwrap();
            if state.stream_url == url {
                return;
            }
            state.stream_url = url;
            state.generation = state.generation.wrapping_add(1);
            state.active.take()
        };
        drop(to_drop);
    }

    pub(crate) fn clear(&self) {
        let to_drop = {
            let mut state = self.state.lock().unwrap();
            state.stream_url = None;
            state.generation = state.generation.wrapping_add(1);
            state.active.take()
        };
        drop(to_drop);
    }

    pub(crate) fn cancel_hover(&self) {
        let state = self.state.lock().unwrap();
        if let Some(active) = state.active.as_ref() {
            let (lock, _) = &*active.slot;
            if let Ok(mut guard) = lock.lock() {
                guard.pending = None;
            }
        }
    }

    /// Requests a preview frame at `time_secs`, lazily spawning the worker on first hover.
    /// Returns the current stream generation so callers can ignore stale callbacks.
    pub(crate) fn request(&self, time_secs: f64) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        if !state.enabled || !time_secs.is_finite() || time_secs < 0.0 {
            return None;
        }
        let url = state.stream_url.clone()?;
        let generation = state.generation;

        let needs_spawn = state
            .active
            .as_ref()
            .is_none_or(|active| active.stream_url != url);
        if needs_spawn {
            let old = state.active.take();
            drop(old);
            state.active = Some(spawn_worker(url, Arc::clone(&self.on_frame)));
        }

        if let Some(active) = state.active.as_ref() {
            let (lock, cvar) = &*active.slot;
            if let Ok(mut guard) = lock.lock() {
                guard.pending = Some((generation, time_secs));
                cvar.notify_one();
            }
        }
        Some(generation)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.state.lock().unwrap().active.is_some()
    }
}

fn spawn_worker(url: String, on_frame: ThumbCallback) -> ActiveWorker {
    let slot = Arc::new((
        Mutex::new(SharedSlot {
            pending: None,
            shutdown: false,
        }),
        Condvar::new(),
    ));
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_slot = Arc::clone(&slot);
    let worker_cancelled = Arc::clone(&cancelled);
    let worker_url = url.clone();

    let handle = thread::Builder::new()
        .name("stremio-thumb-worker".to_owned())
        .spawn(move || {
            run_worker(worker_url, worker_slot, worker_cancelled, on_frame);
        })
        .ok();

    ActiveWorker {
        stream_url: url,
        slot,
        cancelled,
        handle,
    }
}

fn run_worker(
    url: String,
    slot: Arc<(Mutex<SharedSlot>, Condvar)>,
    cancelled: Arc<AtomicBool>,
    on_frame: ThumbCallback,
) {
    let Ok(mut renderer) = SwMpvRenderer::open() else {
        return;
    };
    if renderer.load(&url, &cancelled).is_err() {
        return;
    }

    let (lock, cvar) = &*slot;
    loop {
        let (generation, time_secs) = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            while guard.pending.is_none() && !guard.shutdown {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if guard.shutdown {
                return;
            }
            let Some(next) = guard.pending.take() else {
                continue;
            };
            next
        };

        if let Some(frame) = renderer.extract(time_secs, DEFAULT_THUMB_WIDTH, &cancelled) {
            on_frame(generation, time_secs, frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_stays_lazy_until_hover_and_ignores_invalid_or_disabled_requests() {
        let worker = ThumbnailWorker::new(Arc::new(|_, _, _| {}));
        assert!(!worker.is_running());

        worker.set_stream(Some("https://example.com/movie.mkv".to_owned()));
        assert!(!worker.is_running());

        worker.set_enabled(false);
        assert!(worker.request(12.0).is_none());
        assert!(!worker.is_running());

        worker.set_enabled(true);
        assert!(worker.request(-1.0).is_none());
        assert!(worker.request(f64::NAN).is_none());
        assert!(!worker.is_running());

        worker.clear();
        assert!(worker.request(10.0).is_none());
        assert!(!worker.is_running());
    }

    #[test]
    fn stream_changes_and_disable_advance_generation() {
        let worker = ThumbnailWorker::new(Arc::new(|_, _, _| {}));
        let g0 = worker.generation();
        worker.set_stream(Some("https://example.com/a.mkv".to_owned()));
        let g1 = worker.generation();
        assert!(g1 > g0);

        worker.set_stream(Some("https://example.com/a.mkv".to_owned()));
        assert_eq!(worker.generation(), g1);

        worker.set_enabled(false);
        assert!(worker.generation() > g1);
    }
}
