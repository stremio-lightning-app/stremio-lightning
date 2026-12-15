//! Slint-free OS Media Session plumbing service and platform backend seam.
//!
//! Manages Media Session lifecycle, Stremio Web metadata formatting, spoiler-safe artwork
//! resolution, >2.0s timeline drift throttling, playback rate sync, and capability tracking.
//! Native OS adapters (Linux MPRIS, Windows SMTC, macOS Now Playing) plug into
//! [`MediaControlsBackend`].

pub(crate) mod artwork;
mod format;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_iface;
#[cfg(target_os = "linux")]
mod linux_map;
#[cfg(target_os = "macos")]
mod macos;
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
mod macos_state;
mod smtc_map;
mod state;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_session;

use std::num::NonZeroIsize;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Instant;

pub use format::{format_metadata, resolve_artwork_url};
pub use state::TIMELINE_DRIFT_SECS;

use state::SessionState;

/// Default relative seek interval (in seconds) when user settings omit or zero it.
pub const DEFAULT_SEEK_STEP_SECS: f64 = 10.0;

/// Thread-safe callback invoked by OS backends when an inbound hardware/desktop command arrives.
pub type CommandHandler = Arc<dyn Fn(MediaCommand) + Send + Sync>;

/// Callback invoked by async artwork loaders to deliver fetched image bytes to the worker thread.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) type ArtworkSink = Arc<dyn Fn(u64, Vec<u8>) + Send + Sync>;

/// Metadata published to the OS Media Session surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaMetadata {
    pub title: String,
    pub artist: Option<String>,
    pub artwork_url: Option<String>,
}

/// OS playback transport state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

/// Playback timeline snapshot forwarded to the OS clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimelineState {
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub rate: f64,
    /// True only when this update represents an explicit seek or >2.0s position discontinuity.
    pub is_seek: bool,
}

impl Default for TimelineState {
    fn default() -> Self {
        Self {
            position_secs: 0.0,
            duration_secs: None,
            rate: 1.0,
            is_seek: false,
        }
    }
}

/// Navigation and seeking capabilities exposed to the OS Media Session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaCapabilities {
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_seek: bool,
    pub seek_step_secs: f64,
}

impl Default for MediaCapabilities {
    fn default() -> Self {
        Self {
            can_go_next: false,
            can_go_previous: false,
            can_seek: false,
            seek_step_secs: DEFAULT_SEEK_STEP_SECS,
        }
    }
}

/// Inbound playback and window commands received from the OS Media Session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Seek(f64),
    SeekBy(f64),
    Next,
    Previous,
    SetVolume(f64),
    Raise,
    Quit,
}

/// Snapshot submitted by the shell on stream open, playback tick, or explicit seek.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSessionInput {
    pub metadata: MediaMetadata,
    pub status: PlaybackStatus,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub rate: f64,
    pub capabilities: MediaCapabilities,
    pub volume: Option<f64>,
    pub explicit_seek: bool,
}

/// OS boundary seam implemented by per-platform adapters (MPRIS, SMTC, Now Playing) and test spies.
pub trait MediaControlsBackend: Send + 'static {
    fn attach_window(&mut self, _hwnd: NonZeroIsize) {}
    fn set_metadata(&mut self, metadata: &MediaMetadata);
    fn set_playback(&mut self, status: PlaybackStatus, timeline: TimelineState);
    fn set_capabilities(&mut self, capabilities: MediaCapabilities);
    fn set_volume(&mut self, volume: f64);
    fn apply_artwork(&mut self, _generation: u64, _bytes: Vec<u8>) {}
    fn clear(&mut self);
}

/// No-op backend fallback used on platforms without an active native OS adapter.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopBackend;

impl MediaControlsBackend for NoopBackend {
    fn set_metadata(&mut self, _metadata: &MediaMetadata) {}
    fn set_playback(&mut self, _status: PlaybackStatus, _timeline: TimelineState) {}
    fn set_capabilities(&mut self, _capabilities: MediaCapabilities) {}
    fn set_volume(&mut self, _volume: f64) {}
    fn clear(&mut self) {}
}

enum WorkerMsg {
    AttachWindow(NonZeroIsize),
    Update(MediaSessionInput, Instant),
    ArtworkReady(u64, Vec<u8>),
    Clear,
    #[cfg(test)]
    Flush(Sender<()>),
    Shutdown,
}

/// Background worker owning the active OS [`MediaControlsBackend`] and throttling state machine.
pub struct MediaControlsService {
    tx: Sender<WorkerMsg>,
}

impl MediaControlsService {
    /// Spawns the Media Session service with the platform's native backend.
    pub fn spawn(
        handle: tokio::runtime::Handle,
        on_command: impl Fn(MediaCommand) + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let art_tx = tx.clone();
        let artwork_sink: ArtworkSink = Arc::new(move |generation, bytes| {
            let _ = art_tx.send(WorkerMsg::ArtworkReady(generation, bytes));
        });
        let backend = create_platform_backend(handle, Arc::new(on_command), artwork_sink);
        Self::spawn_worker(tx, rx, backend)
    }

    /// Spawns the Media Session service backed by an explicit [`MediaControlsBackend`].
    pub fn with_backend<B: MediaControlsBackend>(backend: B) -> Self {
        let (tx, rx) = mpsc::channel();
        Self::spawn_worker(tx, rx, Box::new(backend))
    }

    fn spawn_worker(
        tx: Sender<WorkerMsg>,
        rx: mpsc::Receiver<WorkerMsg>,
        backend: Box<dyn MediaControlsBackend>,
    ) -> Self {
        let _ = std::thread::Builder::new()
            .name("stremio-media-controls".into())
            .spawn(move || worker_loop(rx, backend));
        Self { tx }
    }

    /// Binds a native top-level window handle (e.g. Win32 `HWND`) once the shell window exists.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn attach_window_handle(&self, hwnd: NonZeroIsize) {
        let _ = self.tx.send(WorkerMsg::AttachWindow(hwnd));
    }

    /// Submits the latest player snapshot; throttled updates are forwarded to the backend.
    pub fn update(&self, input: MediaSessionInput) {
        let _ = self.tx.send(WorkerMsg::Update(input, Instant::now()));
    }

    /// Clears and deactivates the OS Media Session.
    pub fn clear(&self) {
        let _ = self.tx.send(WorkerMsg::Clear);
    }

    #[cfg(test)]
    pub(crate) fn update_at(&self, input: MediaSessionInput, at: Instant) {
        let _ = self.tx.send(WorkerMsg::Update(input, at));
    }

    #[cfg(test)]
    pub(crate) fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(WorkerMsg::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

impl Drop for MediaControlsService {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerMsg::Shutdown);
    }
}

fn create_platform_backend(
    handle: tokio::runtime::Handle,
    on_command: CommandHandler,
    artwork_sink: ArtworkSink,
) -> Box<dyn MediaControlsBackend> {
    #[cfg(target_os = "linux")]
    {
        let _ = (handle, artwork_sink);
        Box::new(linux::LinuxBackend::new(on_command))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = artwork_sink;
        Box::new(macos::MacOsBackend::new(handle, on_command))
    }
    #[cfg(windows)]
    {
        Box::new(windows::WindowsSmtcBackend::new(
            on_command,
            handle,
            artwork_sink,
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (handle, on_command, artwork_sink);
        Box::new(NoopBackend)
    }
}

fn worker_loop(rx: mpsc::Receiver<WorkerMsg>, mut backend: Box<dyn MediaControlsBackend>) {
    let mut state = SessionState::default();
    while let Ok(msg) = rx.recv() {
        match msg {
            WorkerMsg::AttachWindow(hwnd) => backend.attach_window(hwnd),
            WorkerMsg::Update(input, at) => state.apply(&input, at, backend.as_mut()),
            WorkerMsg::ArtworkReady(generation, bytes) => {
                backend.apply_artwork(generation, bytes);
            }
            WorkerMsg::Clear => state.clear(backend.as_mut()),
            #[cfg(test)]
            WorkerMsg::Flush(done) => drop(done.send(())),
            WorkerMsg::Shutdown => {
                state.clear(backend.as_mut());
                break;
            }
        }
    }
}

#[cfg(test)]
mod macos_tests;
#[cfg(test)]
mod tests;
