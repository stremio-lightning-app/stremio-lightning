//! Windows System Media Transport Controls (SMTC) backend implementing [`MediaControlsBackend`].
//!
//! Coordinates WinRT MTA initialization on the worker thread, main-window `HWND` binding (with a
//! hidden fallback window if playback starts before the shell window is ready), and cancellable
//! async artwork loading.

use std::sync::Arc;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

use super::artwork::{ArtworkLoader, ArtworkRequest};
use super::windows_session::{create_fallback_hwnd, destroy_hwnd, SmtcSession};
use super::{
    ArtworkSink, CommandHandler, MediaCapabilities, MediaControlsBackend, MediaMetadata,
    PlaybackStatus, TimelineState,
};

/// Windows SMTC implementation of [`MediaControlsBackend`].
pub(crate) struct WindowsSmtcBackend {
    on_command: CommandHandler,
    artwork_sink: ArtworkSink,
    artwork: Option<ArtworkLoader>,
    winrt_initialized: bool,
    session: Option<SmtcSession>,
    last_metadata: Option<MediaMetadata>,
    last_capabilities: MediaCapabilities,
    last_playback: Option<(PlaybackStatus, TimelineState)>,
    last_artwork_bytes: Option<Vec<u8>>,
}

impl WindowsSmtcBackend {
    pub(crate) fn new(
        on_command: CommandHandler,
        tokio: Option<tokio::runtime::Handle>,
        artwork_sink: ArtworkSink,
    ) -> Self {
        Self {
            on_command,
            artwork_sink,
            artwork: tokio.map(ArtworkLoader::new),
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

    fn ensure_session(&mut self) -> Option<&SmtcSession> {
        if self.session.is_some() {
            return self.session.as_ref();
        }
        if !self.ensure_winrt() {
            return None;
        }
        let fallback_hwnd = create_fallback_hwnd()?;
        match SmtcSession::open(fallback_hwnd, true, &self.on_command) {
            Ok(session) => {
                self.session = Some(session);
                self.session.as_ref()
            }
            Err(err) => {
                eprintln!("[media-controls] SMTC fallback init failed: {err}");
                destroy_hwnd(fallback_hwnd);
                None
            }
        }
    }
}

impl MediaControlsBackend for WindowsSmtcBackend {
    fn attach_window(&mut self, raw_hwnd: isize) {
        if raw_hwnd == 0 {
            return;
        }
        if self
            .session
            .as_ref()
            .is_some_and(|s| !s.owns_hwnd && s.hwnd == raw_hwnd)
        {
            return;
        }
        if !self.ensure_winrt() {
            return;
        }
        // Drop any fallback session before binding to the real main window HWND.
        self.session = None;
        match SmtcSession::open(raw_hwnd, false, &self.on_command) {
            Ok(session) => {
                if let Some(meta) = &self.last_metadata {
                    session.apply_metadata(meta, true);
                    if let Some(bytes) = &self.last_artwork_bytes {
                        session.apply_thumbnail(bytes);
                    }
                    session.apply_capabilities(self.last_capabilities);
                    if let Some((status, timeline)) = self.last_playback {
                        session.apply_playback(status, timeline, self.last_capabilities.can_seek);
                    }
                }
                self.session = Some(session);
            }
            Err(err) => eprintln!("[media-controls] SMTC GetForWindow failed: {err}"),
        }
    }

    fn set_metadata(&mut self, metadata: &MediaMetadata) {
        self.last_metadata = Some(metadata.clone());
        let clear_thumb = match self.artwork.as_mut() {
            Some(loader) => {
                let sink = Arc::clone(&self.artwork_sink);
                match loader.request(metadata.artwork_url.as_deref(), move |gen, bytes| {
                    sink(gen, bytes);
                }) {
                    ArtworkRequest::Unchanged => false,
                    ArtworkRequest::Cleared | ArtworkRequest::Started(_) => {
                        self.last_artwork_bytes = None;
                        true
                    }
                }
            }
            None => {
                self.last_artwork_bytes = None;
                true
            }
        };
        if let Some(session) = self.ensure_session() {
            session.apply_metadata(metadata, clear_thumb);
        }
    }

    fn set_playback(&mut self, status: PlaybackStatus, timeline: TimelineState) {
        self.last_playback = Some((status, timeline));
        let can_seek = self.last_capabilities.can_seek;
        if let Some(session) = self.ensure_session() {
            session.apply_playback(status, timeline, can_seek);
        }
    }

    fn set_capabilities(&mut self, capabilities: MediaCapabilities) {
        self.last_capabilities = capabilities;
        if let Some(session) = self.ensure_session() {
            session.apply_capabilities(capabilities);
        }
    }

    fn set_volume(&mut self, _volume: f64) {}

    fn apply_artwork(&mut self, generation: u64, bytes: Vec<u8>) {
        let is_current = self
            .artwork
            .as_ref()
            .is_some_and(|loader| loader.is_current(generation));
        if !is_current || self.last_metadata.is_none() {
            return;
        }
        if let Some(session) = self.session.as_ref() {
            session.apply_thumbnail(&bytes);
        }
        self.last_artwork_bytes = Some(bytes);
    }

    fn clear(&mut self) {
        if let Some(loader) = self.artwork.as_mut() {
            loader.cancel();
        }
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
        if let Some(loader) = self.artwork.as_mut() {
            loader.cancel();
        }
        self.session = None;
        if self.winrt_initialized {
            // SAFETY: Matches the `RoInitialize` call on this worker thread.
            unsafe { RoUninitialize() };
        }
    }
}
