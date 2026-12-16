//! Wires `CastUi` callbacks, projects [`CastState`] updates onto Slint, and coordinates
//! local-to-Cast and Cast-to-local playback handoffs.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use slint::{ComponentHandle, ModelRc, VecModel};

use super::Wiring;
use crate::plumbing::casting::{
    wire_media, CastLoadRequest, CastMediaStatus, CastPlaybackState, CastState, StreamMetadata,
};
use crate::plumbing::logs;
use crate::screens::player;
use crate::{CastDeviceData, CastUi, MainWindow, PlayerUi};

#[derive(Default)]
pub(crate) struct CastLeases {
    picker: AtomicBool,
    player: AtomicBool,
    was_connected: AtomicBool,
    last_cast_time_ms: AtomicU64,
}

pub(crate) fn apply_state(window: &MainWindow, state: &CastState) {
    let ui = window.global::<CastUi>();
    ui.set_scanning(state.scanning);
    ui.set_connecting(state.connecting_device_id.is_some());
    let connected = state.connected_device.is_some();
    ui.set_connected(connected);
    ui.set_connected_device_id(
        state
            .connected_device
            .as_ref()
            .map_or("", |d| d.id.as_str())
            .into(),
    );
    ui.set_connected_device_name(
        state
            .connected_device
            .as_ref()
            .map_or("", |d| d.name.as_str())
            .into(),
    );
    ui.set_error(state.error.as_deref().unwrap_or("").into());
    ui.set_paused(state.playback.state != CastPlaybackState::Playing);
    let has_media = connected
        && (state.playback.loaded || state.playback.state == CastPlaybackState::Buffering);
    ui.set_has_media(has_media);
    if !connected {
        ui.set_active_title("".into());
    }

    let connected_id = state.connected_device.as_ref().map(|d| d.id.as_str());
    let connecting_id = state.connecting_device_id.as_deref();
    let rows: Vec<CastDeviceData> = state
        .devices
        .iter()
        .map(|d| CastDeviceData {
            id: d.id.clone().into(),
            name: d.name.clone().into(),
            model: d.model.clone().into(),
            protocol: d.protocol.label().into(),
            connected: connected_id == Some(d.id.as_str()),
            connecting: connecting_id == Some(d.id.as_str()),
        })
        .collect();
    ui.set_devices(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn apply_cast_playback_to_player(window: &MainWindow, pb: &CastMediaStatus, error: Option<&str>) {
    let ui = window.global::<PlayerUi>();
    ui.set_loaded(pb.loaded);
    ui.set_buffering(error.is_none() && pb.state == CastPlaybackState::Buffering);
    ui.set_time(pb.time as f32);
    ui.set_duration(pb.duration as f32);
    ui.set_buffered(pb.time as f32);
    ui.set_paused(pb.state != CastPlaybackState::Playing);
    ui.set_seekable(pb.loaded && pb.duration > 0.0);
    ui.set_volume(pb.volume as f32);
    ui.set_muted(pb.muted);
    ui.set_error(error.unwrap_or("").into());
}

impl Wiring {
    pub(crate) fn apply_cast_state(&self, state: CastState) {
        if let Some(err) = state.error.as_deref() {
            self.app
                .logs()
                .record(logs::Source::App, "Casting", logs::Level::Warn, err);
        }
        let now_connected = state.connected_device.is_some();
        let was_connected = self
            .cast_leases
            .was_connected
            .swap(now_connected, Ordering::AcqRel);

        if now_connected && (state.playback.loaded || state.playback.time > 0.0) {
            let ms = (state.playback.time.max(0.0) * 1000.0) as u64;
            self.cast_leases
                .last_cast_time_ms
                .store(ms, Ordering::Release);
        }

        if let Some(window) = self.window.upgrade() {
            apply_state(&window, &state);
            if now_connected && self.app.player().view().open {
                apply_cast_playback_to_player(&window, &state.playback, state.error.as_deref());
            }
        }

        if now_connected {
            if !was_connected {
                self.handoff_local_to_cast();
            }
            self.sync_cast_telemetry(&state);
        } else if was_connected {
            let resume_at =
                self.cast_leases.last_cast_time_ms.swap(0, Ordering::AcqRel) as f64 / 1000.0;
            self.handoff_cast_to_local(resume_at);
        }
    }

    pub(crate) fn load_stream_on_cast(&self, data: &player::Data, url: &str, start_time: f64) {
        let start = start_time.max(0.0);
        self.cast_sync.reset_for_stream();
        self.cast_leases
            .last_cast_time_ms
            .store((start * 1000.0) as u64, Ordering::Release);
        let (metadata, server_base_url) = self.cast_stream_context();
        let req = CastLoadRequest {
            url: url.to_owned(),
            title: data.title.clone(),
            poster_url: data.background.clone(),
            content_type: wire_media::guess_content_type(url).to_owned(),
            start_time: start,
            metadata,
            server_base_url,
            subtitle: None,
        };
        if let Some(window) = self.window.upgrade() {
            let ui = window.global::<PlayerUi>();
            ui.set_error("".into());
            ui.set_buffering(true);
            let cast_ui = window.global::<CastUi>();
            cast_ui.set_active_title(data.title.clone().into());
            cast_ui.set_has_media(true);
        }
        let cast = self.cast.clone();
        std::thread::spawn(move || cast.load_media(req));
    }

    fn cast_stream_context(&self) -> (StreamMetadata, Option<String>) {
        let Ok(model) = self.app.runtime().model() else {
            return (StreamMetadata::default(), None);
        };
        let metadata = model
            .player
            .selected
            .as_ref()
            .map(|selected| StreamMetadata {
                filename: selected.stream.behavior_hints.filename.clone(),
                name: selected.stream.name.clone(),
                description: selected.stream.description.clone(),
            })
            .unwrap_or_default();
        let server_base_url = Some(model.ctx.profile.settings.streaming_server_url.to_string());
        (metadata, server_base_url)
    }

    fn handoff_local_to_cast(&self) {
        let data = self.app.player().view();
        if !data.open {
            return;
        }
        let Some(url) = data.url.clone() else {
            return;
        };
        let resume_at = self.video.status().time.unwrap_or(data.resume_at).max(0.0);
        self.player_exit_pip();
        self.video.stop();
        self.video.show(false);
        self.player_session
            .begin_stream(data.key.clone(), resume_at, data.scale);
        self.load_stream_on_cast(&data, &url, resume_at);
    }

    fn handoff_cast_to_local(&self, resume_at: f64) {
        let on_player_screen = self.window.upgrade().is_some_and(|w| w.get_playing());
        if !on_player_screen {
            self.clear_discord();
            self.clear_media_controls();
            self.player_session.reset_for_close();
            if self.app.player().view().open {
                player::unload(self.app.runtime());
            }
            return;
        }
        let data = self.app.player().view();
        if !data.open {
            return;
        }
        let Some(url) = data.url.clone() else {
            return;
        };
        self.start_local_playback(&data, &url, resume_at);
    }

    fn open_cast_player(&self) {
        if let Some(window) = self.window.upgrade() {
            if self.app.player().view().open {
                window.set_playing(true);
            }
        }
    }

    pub(crate) fn set_player_cast_discovery(&self, active: bool) {
        let was_active = self.cast_leases.player.swap(active, Ordering::AcqRel);
        if active && !was_active {
            self.cast.acquire_discovery();
        } else if !active && was_active {
            self.cast.release_discovery();
        }
    }

    fn open_cast_picker(&self) {
        if let Some(window) = self.window.upgrade() {
            window.global::<CastUi>().set_picker_open(true);
        }
        if !self.cast_leases.picker.swap(true, Ordering::AcqRel) {
            self.cast.acquire_discovery();
        }
    }

    fn close_cast_picker(&self) {
        if let Some(window) = self.window.upgrade() {
            window.global::<CastUi>().set_picker_open(false);
        }
        if self.cast_leases.picker.swap(false, Ordering::AcqRel) {
            self.cast.release_discovery();
        }
    }
}

pub(super) fn wire(window: &MainWindow, wiring: &Wiring) {
    apply_state(window, &wiring.cast.state());
    let ui = window.global::<CastUi>();

    let w = wiring.clone();
    ui.on_open_picker(move || w.open_cast_picker());

    let w = wiring.clone();
    ui.on_close_picker(move || w.close_cast_picker());

    let w = wiring.clone();
    ui.on_refresh(move || w.cast.refresh_discovery());

    let w = wiring.clone();
    ui.on_connect(move |id| w.cast.connect(id.as_str()));

    let w = wiring.clone();
    ui.on_disconnect(move || w.cast.disconnect());

    let w = wiring.clone();
    ui.on_toggle_play_pause(move || w.cast.toggle_play_pause());

    let w = wiring.clone();
    ui.on_open_player(move || w.open_cast_player());
}
