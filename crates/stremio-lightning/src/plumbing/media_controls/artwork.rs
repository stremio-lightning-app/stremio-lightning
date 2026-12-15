//! Cancellable async in-memory artwork loader with a strict byte-size cap.
//!
//! Fetches spoiler-safe poster/background/logo URLs off-thread without blocking the
//! Media Session worker, deduplicating repeated requests for the same URL and cancelling
//! any in-flight request when the active Video changes or playback clears.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::{Builder, Handle, Runtime};
use tokio::task::JoinHandle;

/// Maximum in-memory artwork payload accepted from a remote URL (5 MiB).
pub(crate) const MAX_ARTWORK_BYTES: usize = 5 * 1024 * 1024;

const ARTWORK_FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Downloads `url` into memory up to `max_bytes`, returning `None` on non-HTTP(S) URLs,
/// network/HTTP errors, empty bodies, or responses exceeding `max_bytes`.
pub(crate) async fn fetch_bounded_bytes(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if !is_http_url(url) || max_bytes == 0 {
        return None;
    }

    let mut resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return None;
    }

    let initial_cap = resp
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(max_bytes))
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);

    while let Some(chunk) = resp.chunk().await.ok()? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }

    (!buf.is_empty()).then_some(buf)
}

/// Manages single-flight cancellable artwork downloads keyed by URL and generation.
pub(crate) struct ArtworkLoader {
    runtime: Option<Runtime>,
    handle: Option<Handle>,
    client: reqwest::Client,
    current_url: Option<String>,
    generation: Arc<AtomicU64>,
    in_flight: Option<JoinHandle<()>>,
    max_bytes: usize,
}

impl ArtworkLoader {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(ARTWORK_FETCH_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            runtime: None,
            handle: None,
            client,
            current_url: None,
            generation: Arc::new(AtomicU64::new(0)),
            in_flight: None,
            max_bytes: MAX_ARTWORK_BYTES,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_handle(handle: Handle, max_bytes: usize) -> Self {
        let client = reqwest::Client::builder()
            .timeout(ARTWORK_FETCH_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            runtime: None,
            handle: Some(handle),
            client,
            current_url: None,
            generation: Arc::new(AtomicU64::new(0)),
            in_flight: None,
            max_bytes,
        }
    }

    /// Requests artwork for `url`.
    ///
    /// Returns `None` if `url` matches the already-active artwork URL (no new fetch started).
    /// Returns `Some(generation)` whenever the target URL changes (including to `None`),
    /// cancelling any prior in-flight download so stale bytes are never delivered.
    pub(crate) fn request<F>(&mut self, url: Option<&str>, on_loaded: F) -> Option<u64>
    where
        F: FnOnce(u64, Vec<u8>) + Send + 'static,
    {
        let normalized = url.map(str::trim).filter(|u| is_http_url(u));
        if normalized == self.current_url.as_deref() {
            return None;
        }

        let gen = self.bump_generation();
        self.current_url = normalized.map(str::to_owned);

        let Some(target_url) = self.current_url.clone() else {
            return Some(gen);
        };

        let Some(handle) = self.runtime_handle() else {
            return Some(gen);
        };

        let client = self.client.clone();
        let generation = Arc::clone(&self.generation);
        let max_bytes = self.max_bytes;

        self.in_flight = Some(handle.spawn(async move {
            let Some(bytes) = fetch_bounded_bytes(&client, &target_url, max_bytes).await else {
                return;
            };
            if generation.load(Ordering::Acquire) == gen {
                on_loaded(gen, bytes);
            }
        }));

        Some(gen)
    }

    /// Cancels any active artwork download and clears the tracked URL.
    pub(crate) fn cancel(&mut self) -> u64 {
        self.current_url = None;
        self.bump_generation()
    }

    fn bump_generation(&mut self) -> u64 {
        if let Some(task) = self.in_flight.take() {
            task.abort();
        }
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn runtime_handle(&mut self) -> Option<Handle> {
        if let Some(handle) = &self.handle {
            return Some(handle.clone());
        }
        if let Ok(handle) = Handle::try_current() {
            self.handle = Some(handle.clone());
            return Some(handle);
        }
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("stremio-media-artwork")
            .build()
            .ok()?;
        let handle = runtime.handle().clone();
        self.runtime = Some(runtime);
        self.handle = Some(handle.clone());
        Some(handle)
    }
}

impl Drop for ArtworkLoader {
    fn drop(&mut self) {
        let _ = self.bump_generation();
    }
}

fn is_http_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}
