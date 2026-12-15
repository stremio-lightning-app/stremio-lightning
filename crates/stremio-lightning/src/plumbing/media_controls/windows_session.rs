//! Low-level WinRT `SystemMediaTransportControls` session wrapper for Windows.
//!
//! Owns the WinRT `SystemMediaTransportControls` COM handle, event registration tokens,
//! `DisplayUpdater` / timeline mutations, and in-memory thumbnail stream creation bound to the
//! main application `HWND`.

use std::ffi::c_void;
use std::num::NonZeroIsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use windows::core::{Ref, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

use super::smtc_map::{
    clamp_playback_rate, map_button_code, map_display_fields, map_timeline, normalized_seek_step,
    ticks_to_secs,
};
use super::{
    CommandHandler, MediaCapabilities, MediaCommand, MediaMetadata, PlaybackStatus, TimelineState,
    DEFAULT_SEEK_STEP_SECS,
};

pub(super) struct SmtcSession {
    controls: SystemMediaTransportControls,
    button_token: i64,
    seek_token: i64,
    seek_step_bits: Arc<AtomicU64>,
    pub(super) hwnd: NonZeroIsize,
}

impl SmtcSession {
    pub(super) fn open(
        hwnd: NonZeroIsize,
        on_command: &CommandHandler,
    ) -> windows::core::Result<Self> {
        let interop: ISystemMediaTransportControlsInterop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()?;
        let win_hwnd = HWND(hwnd.get() as *mut c_void);
        // SAFETY: `win_hwnd` is the live top-level main window handle and WinRT is initialized.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(win_hwnd)? };

        // Keep SMTC disabled on startup until a Video actually activates (#149 US #5).
        let _ = controls.SetIsEnabled(false);
        let _ = controls.SetIsPlayEnabled(true);
        let _ = controls.SetIsPauseEnabled(true);
        let _ = controls.SetIsStopEnabled(true);

        let seek_step_bits = Arc::new(AtomicU64::new(DEFAULT_SEEK_STEP_SECS.to_bits()));
        let btn_handler = Arc::clone(on_command);
        let btn_step = Arc::clone(&seek_step_bits);
        let button_token = controls.ButtonPressed(&TypedEventHandler::new(
            move |_sender: Ref<SystemMediaTransportControls>,
                  args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    if let Ok(button) = args.Button() {
                        let step = f64::from_bits(btn_step.load(Ordering::Relaxed));
                        if let Some(cmd) = map_button_code(button.0, step) {
                            btn_handler(cmd);
                        }
                    }
                }
                Ok(())
            },
        ))?;

        let seek_handler = Arc::clone(on_command);
        let seek_token = match controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            move |_sender: Ref<SystemMediaTransportControls>,
                  args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    if let Ok(pos) = args.RequestedPlaybackPosition() {
                        seek_handler(MediaCommand::Seek(ticks_to_secs(pos.Duration)));
                    }
                }
                Ok(())
            },
        )) {
            Ok(token) => token,
            Err(err) => {
                let _ = controls.RemoveButtonPressed(button_token);
                return Err(err);
            }
        };

        Ok(Self {
            controls,
            button_token,
            seek_token,
            seek_step_bits,
            hwnd,
        })
    }

    pub(super) fn apply_metadata(&self, metadata: &MediaMetadata, clear_thumbnail: bool) {
        let _ = self.controls.SetIsEnabled(true);

        let Ok(updater) = self.controls.DisplayUpdater() else {
            return;
        };
        let _ = updater.SetType(MediaPlaybackType::Video);
        if let Ok(video) = updater.VideoProperties() {
            let fields = map_display_fields(metadata);
            let _ = video.SetTitle(&HSTRING::from(&fields.title));
            let _ = video.SetSubtitle(&HSTRING::from(&fields.subtitle));
        }
        if clear_thumbnail {
            let _ = updater.SetThumbnail(None::<&RandomAccessStreamReference>);
        }
        let _ = updater.Update();
    }

    pub(super) fn apply_thumbnail(&self, bytes: &[u8]) {
        let Ok(thumb) = build_thumbnail_reference(bytes) else {
            return;
        };
        if let Ok(updater) = self.controls.DisplayUpdater() {
            let _ = updater.SetThumbnail(&thumb);
            let _ = updater.Update();
        }
    }

    pub(super) fn apply_capabilities(&self, capabilities: MediaCapabilities) {
        let step = normalized_seek_step(capabilities.seek_step_secs);
        self.seek_step_bits.store(step.to_bits(), Ordering::Relaxed);
        let _ = self.controls.SetIsNextEnabled(capabilities.can_go_next);
        let _ = self
            .controls
            .SetIsPreviousEnabled(capabilities.can_go_previous);
        let _ = self.controls.SetIsFastForwardEnabled(capabilities.can_seek);
        let _ = self.controls.SetIsRewindEnabled(capabilities.can_seek);
    }

    pub(super) fn apply_playback(
        &self,
        status: PlaybackStatus,
        timeline: TimelineState,
        can_seek: bool,
    ) {
        let _ = self.controls.SetIsEnabled(true);
        let smtc_status = match status {
            PlaybackStatus::Playing => MediaPlaybackStatus::Playing,
            PlaybackStatus::Paused => MediaPlaybackStatus::Paused,
            PlaybackStatus::Stopped => MediaPlaybackStatus::Stopped,
        };
        let _ = self.controls.SetPlaybackStatus(smtc_status);
        let _ = self
            .controls
            .SetPlaybackRate(clamp_playback_rate(timeline.rate));

        if let Ok(props) = SystemMediaTransportControlsTimelineProperties::new() {
            let mapped = map_timeline(timeline, can_seek);
            let _ = props.SetStartTime(TimeSpan {
                Duration: mapped.start_ticks,
            });
            let _ = props.SetEndTime(TimeSpan {
                Duration: mapped.end_ticks,
            });
            let _ = props.SetPosition(TimeSpan {
                Duration: mapped.position_ticks,
            });
            let _ = props.SetMinSeekTime(TimeSpan {
                Duration: mapped.min_seek_ticks,
            });
            let _ = props.SetMaxSeekTime(TimeSpan {
                Duration: mapped.max_seek_ticks,
            });
            let _ = self.controls.UpdateTimelineProperties(&props);
        }
    }

    pub(super) fn clear(&self) {
        let _ = self
            .controls
            .SetPlaybackStatus(MediaPlaybackStatus::Stopped);
        let _ = self.controls.SetIsEnabled(false);
        if let Ok(updater) = self.controls.DisplayUpdater() {
            let _ = updater.ClearAll();
            let _ = updater.Update();
        }
    }
}

impl Drop for SmtcSession {
    fn drop(&mut self) {
        self.clear();
        let _ = self.controls.RemoveButtonPressed(self.button_token);
        let _ = self
            .controls
            .RemovePlaybackPositionChangeRequested(self.seek_token);
    }
}

fn build_thumbnail_reference(bytes: &[u8]) -> windows::core::Result<RandomAccessStreamReference> {
    let stream = InMemoryRandomAccessStream::new()?;
    let output = stream.GetOutputStreamAt(0)?;
    let writer = DataWriter::CreateDataWriter(&output)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    let _ = writer.DetachStream()?;
    stream.Seek(0)?;
    RandomAccessStreamReference::CreateFromStream(&stream)
}
