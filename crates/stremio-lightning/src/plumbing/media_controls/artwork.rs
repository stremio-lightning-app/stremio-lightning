//! Cancellable async in-memory artwork fetcher for OS Media Session backends.
//!
//! Fetches spoiler-safe artwork over HTTP(S) on Tokio with a strict memory cap and a monotonic
//! generation token so rapid Video switches cancel in-flight requests and drop stale results.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// Maximum artwork payload buffered in memory (5 MiB).
pub(crate) const MAX_ARTWORK_BYTES: usize = 5 * 1024 * 1024;

const ARTWORK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ArtworkError {
    InvalidScheme,
    HttpStatus(u16),
    TooLarge,
    EmptyBody,
    Transport(String),
}

/// Outcome of scheduling an artwork fetch.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArtworkRequest {
    /// Same URL is already loaded or in flight; no new fetch started.
    Unchanged,
    /// Artwork was cleared (URL was absent or blank); any in-flight fetch was cancelled.
    Cleared,
    /// A new async fetch was started with this generation token.
    Started(u64),
}

/// Manages at most one in-flight artwork fetch with generation-based stale-result rejection.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) struct ArtworkLoader {
    tokio: Handle,
    client: reqwest::Client,
    max_bytes: usize,
    generation: Arc<AtomicU64>,
    in_flight: Option<JoinHandle<()>>,
    last_url: Option<String>,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl ArtworkLoader {
    pub(crate) fn new(tokio: Handle) -> Self {
        Self::with_max_bytes(tokio, MAX_ARTWORK_BYTES)
    }

    pub(crate) fn with_max_bytes(tokio: Handle, max_bytes: usize) -> Self {
        let client = reqwest::Client::builder()
            .timeout(ARTWORK_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            tokio,
            client,
            max_bytes,
            generation: Arc::new(AtomicU64::new(0)),
            in_flight: None,
            last_url: None,
        }
    }

    /// Requests artwork for `url`. Cancels any previous fetch when the URL changes or clears.
    pub(crate) fn request(
        &mut self,
        url: Option<&str>,
        on_loaded: impl FnOnce(u64, Vec<u8>) + Send + 'static,
    ) -> ArtworkRequest {
        let normalized = url.map(str::trim).filter(|u| !u.is_empty());
        let Some(target) = normalized else {
            self.cancel();
            return ArtworkRequest::Cleared;
        };
        if self.last_url.as_deref() == Some(target) {
            return ArtworkRequest::Unchanged;
        }

        if let Some(handle) = self.in_flight.take() {
            handle.abort();
        }
        let gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.last_url = Some(target.to_owned());

        let client = self.client.clone();
        let owned_url = target.to_owned();
        let max_bytes = self.max_bytes;
        let current_gen = Arc::clone(&self.generation);

        let task = self.tokio.spawn(async move {
            let Ok(bytes) = fetch_artwork_bytes(&client, &owned_url, max_bytes).await else {
                return;
            };
            if current_gen.load(Ordering::Acquire) == gen {
                on_loaded(gen, bytes);
            }
        });
        self.in_flight = Some(task);
        ArtworkRequest::Started(gen)
    }

    /// Cancels any in-flight fetch and forgets the last requested URL.
    pub(crate) fn cancel(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(handle) = self.in_flight.take() {
            handle.abort();
        }
        self.last_url = None;
    }

    /// Returns `true` if `gen` still matches the active artwork generation.
    pub(crate) fn is_current(&self, gen: u64) -> bool {
        gen != 0 && self.generation.load(Ordering::Acquire) == gen
    }
}

impl Drop for ArtworkLoader {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Fetches an HTTP(S) artwork payload in memory, rejecting oversized or empty bodies.
pub(crate) async fn fetch_artwork_bytes(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ArtworkError> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(ArtworkError::InvalidScheme);
    }

    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|err| ArtworkError::Transport(err.to_string()))?;

    let status = response.status();
    if !status.is_success() {
        return Err(ArtworkError::HttpStatus(status.as_u16()));
    }

    if let Some(content_len) = response.content_length() {
        if content_len > max_bytes as u64 {
            return Err(ArtworkError::TooLarge);
        }
    }

    let capacity = response
        .content_length()
        .and_then(|n| usize::try_from(n).ok())
        .map(|n| n.min(max_bytes))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| ArtworkError::Transport(err.to_string()))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ArtworkError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }

    if bytes.is_empty() {
        return Err(ArtworkError::EmptyBody);
    }
    Ok(bytes)
}
