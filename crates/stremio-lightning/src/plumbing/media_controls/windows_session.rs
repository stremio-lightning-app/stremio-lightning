//! Low-level WinRT `SystemMediaTransportControls` session wrapper for Windows.
//!
//! Owns the WinRT `SystemMediaTransportControls` COM handle, event registration tokens,
//! `DisplayUpdater` / timeline mutations, in-memory thumbnail stream creation, and optional
//! fallback top-level `HWND`.

use std::ffi::c_void;
use std::sync::Arc;

use windows::core::{w, Ref, HSTRING};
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
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};

use super::smtc_map::{
    clamp_playback_rate, map_button_code, map_display_fields, map_timeline, ticks_to_secs,
};
use super::{CommandHandler, MediaCapabilities, MediaCommand, MediaMetadata, PlaybackStatus, TimelineState};

pub(super) struct SmtcSession {
    controls: SystemMediaTransportControls,
    button_token: i64,
    seek_token: i64,
    pub(super) hwnd: isize,
    pub(super) owns_hwnd: bool,
}

impl SmtcSession {
    pub(super) fn open(
        hwnd: isize,
        owns_hwnd: bool,
        on_command: &CommandHandler,
    ) -> windows::core::Result<Self> {
        let interop: ISystemMediaTransportControlsInterop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()?;
        let win_hwnd = HWND(hwnd as *mut c_void);
        // SAFETY: `win_hwnd` is a live top-level Win32 window handle and WinRT is initialized.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(win_hwnd)? };

        let btn_handler = Arc::clone(on_command);
        let button_token = controls.ButtonPressed(&TypedEventHandler::new(
            move |_sender: Ref<SystemMediaTransportControls>,
                  args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    if let Ok(button) = args.Button() {
                        if let Some(cmd) = map_button_code(button.0) {
                            btn_handler(cmd);
                        }
                    }
                }
                Ok(())
            },
        ))?;

        let seek_handler = Arc::clone(on_command);
        let seek_token = controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            move |_sender: Ref<SystemMediaTransportControls>,
                  args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    if let Ok(pos) = args.RequestedPlaybackPosition() {
                        seek_handler(MediaCommand::Seek(ticks_to_secs(pos.Duration)));
                    }
                }
                Ok(())
            },
        ))?;

        Ok(Self {
            controls,
            button_token,
            seek_token,
            hwnd,
            owns_hwnd,
        })
    }

    pub(super) fn apply_metadata(&self, metadata: &MediaMetadata, clear_thumbnail: bool) {
        let _ = self.controls.SetIsEnabled(true);
        let _ = self.controls.SetIsPlayEnabled(true);
        let _ = self.controls.SetIsPauseEnabled(true);
        let _ = self.controls.SetIsStopEnabled(true);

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
        let _ = self.controls.SetIsPlayEnabled(true);
        let _ = self.controls.SetIsPauseEnabled(true);
        let _ = self.controls.SetIsStopEnabled(true);
        let _ = self.controls.SetIsNextEnabled(capabilities.can_go_next);
        let _ = self.controls.SetIsPreviousEnabled(capabilities.can_go_previous);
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
        let _ = self.controls.SetPlaybackRate(clamp_playback_rate(timeline.rate));

        if let Ok(props) = SystemMediaTransportControlsTimelineProperties::new() {
            let mapped = map_timeline(timeline, can_seek);
            let _ = props.SetStartTime(TimeSpan { Duration: mapped.start_ticks });
            let _ = props.SetEndTime(TimeSpan { Duration: mapped.end_ticks });
            let _ = props.SetPosition(TimeSpan { Duration: mapped.position_ticks });
            let _ = props.SetMinSeekTime(TimeSpan { Duration: mapped.min_seek_ticks });
            let _ = props.SetMaxSeekTime(TimeSpan { Duration: mapped.max_seek_ticks });
            let _ = self.controls.UpdateTimelineProperties(&props);
        }
    }

    pub(super) fn clear(&self) {
        let _ = self.controls.SetPlaybackStatus(MediaPlaybackStatus::Stopped);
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
        let _ = self.controls.RemovePlaybackPositionChangeRequested(self.seek_token);
        if self.owns_hwnd && self.hwnd != 0 {
            // SAFETY: `self.hwnd` was created by `create_fallback_hwnd` and is owned by us.
            let _ = unsafe { DestroyWindow(HWND(self.hwnd as *mut c_void)) };
        }
    }
}

pub(super) fn create_fallback_hwnd() -> Option<isize> {
    // SAFETY: Built-in `"STATIC"` class; omitting `WS_VISIBLE` keeps the window hidden.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("stremio-lightning-smtc"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
    }
    .ok()
    .map(|hwnd| hwnd.0 as isize)
}

pub(super) fn destroy_hwnd(raw_hwnd: isize) {
    if raw_hwnd != 0 {
        // SAFETY: Caller owns this fallback `HWND` created by `create_fallback_hwnd`.
        let _ = unsafe { DestroyWindow(HWND(raw_hwnd as *mut c_void)) };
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
