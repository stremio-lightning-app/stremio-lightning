//! Shared async HTTPS artwork loader for native OS Media Session backends (macOS, Windows).
//!
//! Enforces `https://`-only URLs, a 5 MiB size cap (via `Content-Length` pre-check and streaming
//! chunk guard), a 10-second timeout, monotonic generation cancellation, and URL deduplication
//! that clears `last_url` on failure so transient network errors retry cleanly.

#![allow(dead_code)] // Consumed by macOS (#157) and Windows (#158) backends.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Maximum permitted artwork payload size (5 MiB).
pub const MAX_ARTWORK_BYTES: usize = 5 * 1024 * 1024;

/// Request timeout for artwork downloads.
pub const ARTWORK_TIMEOUT: Duration = Duration::from_secs(10);

/// Downloaded artwork payload delivered to an OS backend callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtworkData {
    pub url: String,
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
}

type FetchFuture = Pin<Box<dyn Future<Output = Result<ArtworkData, String>> + Send>>;
type FetchFn = Arc<dyn Fn(String) -> FetchFuture + Send + Sync>;

#[derive(Default)]
struct LoaderState {
    generation: u64,
    last_url: Option<String>,
}

/// Async artwork loader with generation-based cancellation and retry-on-failure deduplication.
#[derive(Clone)]
pub struct ArtworkLoader {
    handle: tokio::runtime::Handle,
    state: Arc<Mutex<LoaderState>>,
    fetcher: FetchFn,
}

impl ArtworkLoader {
    /// Creates an [`ArtworkLoader`] backed by `reqwest` on the given Tokio runtime handle.
    pub fn new(handle: tokio::runtime::Handle) -> Self {
        let client = reqwest::Client::builder()
            .timeout(ARTWORK_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self::with_fetcher(handle, move |url| {
            let client = client.clone();
            Box::pin(async move { fetch_artwork(&client, &url).await })
        })
    }

    pub(crate) fn with_fetcher<F>(handle: tokio::runtime::Handle, fetcher: F) -> Self
    where
        F: Fn(String) -> FetchFuture + Send + Sync + 'static,
    {
        Self {
            handle,
            state: Arc::new(Mutex::new(LoaderState::default())),
            fetcher: Arc::new(fetcher),
        }
    }

    /// Requests artwork for `url`, invoking `on_loaded(generation, data)` if it completes while
    /// still current. Returns `None` if `url` is not `https://` or matches the already-active URL.
    pub fn request<F>(&self, url: &str, on_loaded: F) -> Option<u64>
    where
        F: FnOnce(u64, ArtworkData) + Send + 'static,
    {
        let trimmed = url.trim();
        if !trimmed.starts_with("https://") {
            return None;
        }
        let gen = {
            let mut state = self.state.lock().unwrap();
            if state.last_url.as_deref() == Some(trimmed) {
                return None;
            }
            state.generation = state.generation.saturating_add(1);
            state.last_url = Some(trimmed.to_owned());
            state.generation
        };

        let url_owned = trimmed.to_owned();
        let state = Arc::clone(&self.state);
        let fut = (self.fetcher)(url_owned);
        self.handle.spawn(async move {
            let result = fut.await;
            let current = {
                let mut guard = state.lock().unwrap();
                if guard.generation != gen {
                    return;
                }
                if result.is_err() {
                    guard.last_url = None;
                    return;
                }
                guard.generation
            };
            if let Ok(data) = result {
                on_loaded(current, data);
            }
        });
        Some(gen)
    }

    /// Cancels any in-flight fetch and resets URL deduplication, returning the new generation.
    pub fn clear(&self) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.generation = state.generation.saturating_add(1);
        state.last_url = None;
        state.generation
    }

    /// Returns the latest monotonic generation token for staleness checks on backend threads.
    pub fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }
}

/// Fetches an `https://` artwork URL with a 5 MiB cap on both `Content-Length` and streamed body.
pub(crate) async fn fetch_artwork(
    client: &reqwest::Client,
    url: &str,
) -> Result<ArtworkData, String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return Err("artwork URL must use https://".to_owned());
    }
    fetch_response(client, trimmed, MAX_ARTWORK_BYTES).await
}

pub(crate) async fn fetch_response(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<ArtworkData, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|err| format!("artwork request failed: {err}"))?;
    if !response.status().is_success() {
        return Err(format!("artwork HTTP status {}", response.status()));
    }
    if let Some(len) = response.content_length() {
        if len > max_bytes as u64 {
            return Err(format!("artwork exceeds {max_bytes} byte limit"));
        }
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| format!("artwork body read failed: {err}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("artwork stream exceeded {max_bytes} byte limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err("artwork body was empty".to_owned());
    }
    Ok(ArtworkData {
        url: url.to_owned(),
        bytes,
        content_type,
    })
}

#[cfg(test)]
#[path = "artwork_tests.rs"]
mod tests;
