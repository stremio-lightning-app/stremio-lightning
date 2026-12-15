//! Windows System Media Transport Controls (SMTC) backend implementing [`MediaControlsBackend`].
//!
//! Coordinates WinRT MTA initialization on the worker thread, main-window `HWND` attachment
//! (replaying any active Video snapshot with elapsed-time adjustment once attached), and shared
//! cancellable async HTTPS artwork loading.

use std::num::NonZeroIsize;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

use super::artwork::ArtworkLoader;
use super::smtc_map::advance_timeline;
use super::windows_session::SmtcSession;
use super::{
    ArtworkSink, CommandHandler, MediaCapabilities, MediaControlsBackend, MediaMetadata,
    PlaybackStatus, TimelineState,
};

/// Windows SMTC implementation of [`MediaControlsBackend`].
pub(crate) struct WindowsSmtcBackend {
    on_command: CommandHandler,
    artwork_sink: ArtworkSink,
    artwork: ArtworkLoader,
    winrt_initialized: bool,
    session: Option<SmtcSession>,
    last_metadata: Option<MediaMetadata>,
    last_capabilities: MediaCapabilities,
    last_playback: Option<(PlaybackStatus, TimelineState, Instant)>,
    last_artwork_bytes: Option<Vec<u8>>,
}

impl WindowsSmtcBackend {
    pub(crate) fn new(
        on_command: CommandHandler,
        handle: tokio::runtime::Handle,
        artwork_sink: ArtworkSink,
    ) -> Self {
        Self {
            on_command,
            artwork_sink,
            artwork: ArtworkLoader::new(handle),
            winrt_initialized: false,
            session: None,
            last_metadata: None,
            last_capabilities: MediaCapabilities::default(),
            last_playback: None,
            last_artwork_bytes: None,
        }
    }

    fn ensure_winrt(&mut self) -> bool {
        if self.winrt_initialized {
            return true;
        }
        // SAFETY: Initializes WinRT MTA on the dedicated `stremio-media-controls` worker thread.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => {
                self.winrt_initialized = true;
                true
            }
            Err(err) if err.code() == RPC_E_CHANGED_MODE => true,
            Err(err) => {
                eprintln!("[media-controls] RoInitialize failed: {err}");
                false
            }
        }
    }
}

impl MediaControlsBackend for WindowsSmtcBackend {
    fn attach_window(&mut self, hwnd: NonZeroIsize) {
        if self.session.as_ref().is_some_and(|s| s.hwnd == hwnd) {
            return;
        }
        if !self.ensure_winrt() {
            return;
        }
        self.session = None;
        match SmtcSession::open(hwnd, &self.on_command) {
            Ok(session) => {
                if let Some(meta) = &self.last_metadata {
                    session.apply_metadata(meta, true);
                    if let Some(bytes) = &self.last_artwork_bytes {
                        session.apply_thumbnail(bytes);
                    }
                    session.apply_capabilities(self.last_capabilities);
                    if let Some((status, timeline, captured_at)) = self.last_playback {
                        let adjusted =
                            advance_timeline(status, timeline, captured_at.elapsed().as_secs_f64());
                        session.apply_playback(status, adjusted, self.last_capabilities.can_seek);
                    }
                }
                self.session = Some(session);
            }
            Err(err) => eprintln!("[media-controls] SMTC GetForWindow failed: {err}"),
        }
    }

    fn set_metadata(&mut self, metadata: &MediaMetadata) {
        self.last_metadata = Some(metadata.clone());
        let clear_thumb = match metadata
            .artwork_url
            .as_deref()
            .map(str::trim)
            .filter(|url| url.starts_with("https://"))
        {
            Some(url) => {
                let sink = Arc::clone(&self.artwork_sink);
                let started = self.artwork.request(url, move |gen, data| {
                    sink(gen, data.bytes);
                });
                if started.is_some() {
                    self.last_artwork_bytes = None;
                    true
                } else {
                    false
                }
            }
            None => {
                let _ = self.artwork.clear();
                self.last_artwork_bytes = None;
                true
            }
        };
        if let Some(session) = self.session.as_ref() {
            session.apply_metadata(metadata, clear_thumb);
        }
    }

    fn set_playback(&mut self, status: PlaybackStatus, timeline: TimelineState) {
        self.last_playback = Some((status, timeline, Instant::now()));
        let can_seek = self.last_capabilities.can_seek;
        if let Some(session) = self.session.as_ref() {
            session.apply_playback(status, timeline, can_seek);
        }
    }

    fn set_capabilities(&mut self, capabilities: MediaCapabilities) {
        self.last_capabilities = capabilities;
        if let Some(session) = self.session.as_ref() {
            session.apply_capabilities(capabilities);
        }
    }

    fn set_volume(&mut self, _volume: f64) {}

    fn apply_artwork(&mut self, generation: u64, bytes: Vec<u8>) {
        if generation == 0
            || self.artwork.generation() != generation
            || self.last_metadata.is_none()
        {
            return;
        }
        if let Some(session) = self.session.as_ref() {
            session.apply_thumbnail(&bytes);
        }
        self.last_artwork_bytes = Some(bytes);
    }

    fn clear(&mut self) {
        let _ = self.artwork.clear();
        self.last_metadata = None;
        self.last_playback = None;
        self.last_artwork_bytes = None;
        if let Some(session) = self.session.as_ref() {
            session.clear();
        }
    }
}

impl Drop for WindowsSmtcBackend {
    fn drop(&mut self) {
        let _ = self.artwork.clear();
        self.session = None;
        if self.winrt_initialized {
            // SAFETY: Matches the `RoInitialize` call on this worker thread.
            unsafe { RoUninitialize() };
        }
    }
}
