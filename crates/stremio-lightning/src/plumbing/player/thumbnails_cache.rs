//! Pure scheduling, 2-second bucket quantization, bounded LRU cache, and local stream-server
//! header routing for seekbar preview thumbnails. Zero `libmpv` or Slint dependencies.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::thumbnails_sw::DecodedThumb;

pub(crate) const BUCKET_SECS: f64 = 2.0;
pub(crate) const DEFAULT_CACHE_CAPACITY: usize = 64;
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(120);
pub(crate) const ENGINEFS_BG_HEADER: &str = "enginefs-prio: 0";

/// Quantizes a hover timestamp into a 2-second bucket `(bucket_index, bucket_start_secs)`.
/// Returns `None` for negative or non-finite inputs.
#[must_use]
pub(crate) fn quantize_bucket(time_secs: f64) -> Option<(u64, f64)> {
    if !time_secs.is_finite() || time_secs < 0.0 {
        return None;
    }
    let bucket = (time_secs / BUCKET_SECS).floor() as u64;
    Some((bucket, (bucket as f64) * BUCKET_SECS))
}

/// Returns `enginefs-prio: 0` when `url` targets the local Stremio streaming server (`:11470`)
/// so thumbnail range reads use `PlaybackIntent::Background` without starving active playback.
#[must_use]
pub(crate) fn extra_http_headers(url: &str) -> Option<&'static str> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("HTTP://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let lower = host_port.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "127.0.0.1:11470" | "localhost:11470" | "[::1]:11470"
    ) {
        Some(ENGINEFS_BG_HEADER)
    } else {
        None
    }
}

/// Bounded in-memory LRU cache keyed by 2-second bucket index for a single stream session.
pub(crate) struct ThumbCache {
    capacity: usize,
    order: VecDeque<u64>,
    entries: HashMap<u64, DecodedThumb>,
}

impl ThumbCache {
    #[must_use]
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            order: VecDeque::with_capacity(capacity),
            entries: HashMap::with_capacity(capacity),
        }
    }

    pub(crate) fn get(&mut self, bucket: u64) -> Option<DecodedThumb> {
        let thumb = self.entries.get(&bucket)?.clone();
        self.touch(bucket);
        Some(thumb)
    }

    pub(crate) fn insert(&mut self, bucket: u64, thumb: DecodedThumb) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.contains_key(&bucket) {
            self.entries.insert(bucket, thumb);
            self.touch(bucket);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            } else {
                break;
            }
        }
        self.order.push_back(bucket);
        self.entries.insert(bucket, thumb);
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.entries.clear();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    fn touch(&mut self, bucket: u64) {
        if let Some(pos) = self.order.iter().position(|&b| b == bucket) {
            self.order.remove(pos);
        }
        self.order.push_back(bucket);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PendingTarget {
    pub(crate) generation: u64,
    pub(crate) bucket: u64,
    pub(crate) time_secs: f64,
    pub(crate) seq: u64,
    pub(crate) due: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ReadyAction {
    Idle,
    Wait(Duration),
    Run(PendingTarget),
    Shutdown,
}

/// Latest-wins debounced request slot shared between UI hover events and the worker thread.
#[derive(Default)]
pub(crate) struct PendingSlot {
    pending: Option<PendingTarget>,
    latest_seq: u64,
    shutdown: bool,
}

impl PendingSlot {
    pub(crate) fn schedule(
        &mut self,
        generation: u64,
        bucket: u64,
        time_secs: f64,
        due: Instant,
    ) -> u64 {
        self.latest_seq = self.latest_seq.wrapping_add(1);
        let seq = self.latest_seq;
        self.pending = Some(PendingTarget {
            generation,
            bucket,
            time_secs,
            seq,
            due,
        });
        seq
    }

    /// Cancels any pending target and advances `latest_seq` so an in-flight decode aborts.
    pub(crate) fn supersede(&mut self) {
        self.latest_seq = self.latest_seq.wrapping_add(1);
        self.pending = None;
    }

    pub(crate) fn request_shutdown(&mut self) {
        self.shutdown = true;
        self.latest_seq = self.latest_seq.wrapping_add(1);
        self.pending = None;
    }

    pub(crate) fn poll_ready(&mut self, now: Instant) -> ReadyAction {
        if self.shutdown {
            return ReadyAction::Shutdown;
        }
        let Some(target) = self.pending else {
            return ReadyAction::Idle;
        };
        if now >= target.due {
            self.pending = None;
            ReadyAction::Run(target)
        } else {
            ReadyAction::Wait(target.due.saturating_duration_since(now))
        }
    }

    #[must_use]
    pub(crate) fn is_current(&self, seq: u64) -> bool {
        !self.shutdown && self.latest_seq == seq
    }
}

#[cfg(test)]
#[path = "thumbnails_cache_tests.rs"]
mod tests;
