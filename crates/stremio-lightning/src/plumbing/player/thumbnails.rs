//! Lazy-spawned background worker for seekbar preview thumbnails.
//! Debounces hover targets (~120ms), serves 2-second bucket hits from a bounded in-memory LRU,
//! supersedes stale targets (latest-wins), and sets `enginefs-prio: 0` on local stream-server URLs.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use super::thumbnails_cache::{
    extra_http_headers, quantize_bucket, PendingSlot, PendingTarget, ReadyAction, ThumbCache,
    DEBOUNCE, DEFAULT_CACHE_CAPACITY,
};
use super::thumbnails_sw::SwMpvRenderer;
pub(crate) use super::thumbnails_sw::{DecodedThumb, DEFAULT_THUMB_WIDTH};

pub(crate) type ThumbCallback = Arc<dyn Fn(u64, f64, Option<DecodedThumb>) + Send + Sync>;
type SharedSlot = Arc<(Mutex<PendingSlot>, Condvar)>;

struct ActiveWorker {
    stream_url: String,
    slot: SharedSlot,
    cancelled: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ActiveWorker {
    fn shutdown(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.request_shutdown();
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
    active: Option<ActiveWorker>,
}

/// Manages the lifecycle of a single lazy-spawned thumbnail extraction thread and its LRU cache.
pub(crate) struct ThumbnailWorker {
    state: Mutex<WorkerState>,
    generation: Arc<AtomicU64>,
    cache: Arc<Mutex<ThumbCache>>,
    on_frame: ThumbCallback,
}

impl ThumbnailWorker {
    pub(crate) fn new(on_frame: ThumbCallback) -> Self {
        Self {
            state: Mutex::new(WorkerState {
                enabled: true,
                stream_url: None,
                active: None,
            }),
            generation: Arc::new(AtomicU64::new(0)),
            cache: Arc::new(Mutex::new(ThumbCache::new(DEFAULT_CACHE_CAPACITY))),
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
            self.generation.fetch_add(1, Ordering::Relaxed);
            if !enabled {
                self.cache.lock().unwrap().clear();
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
            self.generation.fetch_add(1, Ordering::Relaxed);
            self.cache.lock().unwrap().clear();
            state.active.take()
        };
        drop(to_drop);
    }

    pub(crate) fn clear(&self) {
        let to_drop = {
            let mut state = self.state.lock().unwrap();
            state.stream_url = None;
            self.generation.fetch_add(1, Ordering::Relaxed);
            self.cache.lock().unwrap().clear();
            state.active.take()
        };
        drop(to_drop);
    }

    pub(crate) fn cancel_hover(&self) {
        let state = self.state.lock().unwrap();
        if let Some(active) = state.active.as_ref() {
            if let Ok(mut guard) = active.slot.0.lock() {
                guard.supersede();
                active.slot.1.notify_one();
            }
        }
    }

    /// Requests a preview frame at `time_secs` (quantized to 2-second buckets).
    /// Serves LRU hits immediately without spawning/decoding; debounces misses (~120ms).
    pub(crate) fn request(&self, time_secs: f64) -> Option<u64> {
        let (bucket, bucket_secs) = quantize_bucket(time_secs)?;
        let cached_hit = {
            let mut state = self.state.lock().unwrap();
            if !state.enabled {
                return None;
            }
            let url = state.stream_url.clone()?;
            let generation = self.generation.load(Ordering::Relaxed);

            if let Some(frame) = self.cache.lock().unwrap().get(bucket) {
                if let Some(active) = state.active.as_ref() {
                    if let Ok(mut guard) = active.slot.0.lock() {
                        guard.supersede();
                    }
                }
                Some((generation, frame))
            } else {
                if state
                    .active
                    .as_ref()
                    .is_none_or(|active| active.stream_url != url)
                {
                    drop(state.active.take());
                    state.active = Some(spawn_worker(
                        url,
                        generation,
                        Arc::clone(&self.generation),
                        Arc::clone(&self.cache),
                        Arc::clone(&self.on_frame),
                    ));
                }
                if let Some(active) = state.active.as_ref() {
                    if let Ok(mut guard) = active.slot.0.lock() {
                        guard.schedule(generation, bucket, bucket_secs, Instant::now() + DEBOUNCE);
                        active.slot.1.notify_one();
                    }
                }
                return Some(generation);
            }
        };

        let (generation, frame) = cached_hit?;
        (self.on_frame)(generation, bucket_secs, Some(frame));
        Some(generation)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.state.lock().unwrap().active.is_some()
    }
}

fn spawn_worker(
    url: String,
    stream_generation: u64,
    current_generation: Arc<AtomicU64>,
    cache: Arc<Mutex<ThumbCache>>,
    on_frame: ThumbCallback,
) -> ActiveWorker {
    let slot: SharedSlot = Arc::new((Mutex::new(PendingSlot::default()), Condvar::new()));
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_slot = Arc::clone(&slot);
    let worker_cancelled = Arc::clone(&cancelled);
    let worker_url = url.clone();

    let handle = thread::Builder::new()
        .name("stremio-thumb-worker".to_owned())
        .spawn(move || {
            run_worker(
                worker_url,
                stream_generation,
                current_generation,
                worker_slot,
                worker_cancelled,
                cache,
                on_frame,
            );
        })
        .ok();

    ActiveWorker {
        stream_url: url,
        slot,
        cancelled,
        handle,
    }
}

fn is_seq_current(slot: &SharedSlot, seq: u64) -> bool {
    slot.0.lock().map(|g| g.is_current(seq)).unwrap_or(false)
}

fn wait_ready_target(slot: &SharedSlot) -> Option<PendingTarget> {
    let mut guard = slot.0.lock().ok()?;
    loop {
        match guard.poll_ready(Instant::now()) {
            ReadyAction::Shutdown => return None,
            ReadyAction::Run(target) => return Some(target),
            ReadyAction::Idle => guard = slot.1.wait(guard).ok()?,
            ReadyAction::Wait(dur) => guard = slot.1.wait_timeout(guard, dur).ok()?.0,
        }
    }
}

fn run_worker(
    url: String,
    stream_generation: u64,
    current_generation: Arc<AtomicU64>,
    slot: SharedSlot,
    cancelled: Arc<AtomicBool>,
    cache: Arc<Mutex<ThumbCache>>,
    on_frame: ThumbCallback,
) {
    let Ok(mut renderer) = SwMpvRenderer::open(extra_http_headers(&url)) else {
        if !cancelled.load(Ordering::Relaxed) {
            on_frame(stream_generation, 0.0, None);
        }
        return;
    };
    if renderer.load(&url, &cancelled).is_err() {
        if !cancelled.load(Ordering::Relaxed) {
            on_frame(stream_generation, 0.0, None);
        }
        return;
    }

    while let Some(target) = wait_ready_target(&slot) {
        if let Some(hit) = cache.lock().unwrap().get(target.bucket) {
            if !cancelled.load(Ordering::Relaxed) && is_seq_current(&slot, target.seq) {
                on_frame(target.generation, target.time_secs, Some(hit));
            }
            continue;
        }
        let frame = renderer.extract(target.time_secs, DEFAULT_THUMB_WIDTH, || {
            cancelled.load(Ordering::Relaxed) || !is_seq_current(&slot, target.seq)
        });
        if cancelled.load(Ordering::Relaxed) || !is_seq_current(&slot, target.seq) {
            continue;
        }
        if let Some(frame) = frame {
            if current_generation.load(Ordering::Relaxed) == target.generation {
                cache.lock().unwrap().insert(target.bucket, frame.clone());
            }
            on_frame(target.generation, target.time_secs, Some(frame));
        } else {
            on_frame(target.generation, target.time_secs, None);
        }
    }
}

#[cfg(test)]
#[path = "thumbnails_tests.rs"]
mod tests;
