//! Wires `CastUi` callbacks and projects [`CastState`] updates onto the Slint `CastUi` global.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(crate) struct CastLeases {
    picker: AtomicBool,
    player: AtomicBool,
}

use slint::{ComponentHandle, ModelRc, VecModel};

use super::Wiring;
use crate::plumbing::casting::CastState;
use crate::plumbing::logs;
use crate::{CastDeviceData, CastUi, MainWindow};

pub(crate) fn apply_state(window: &MainWindow, state: &CastState) {
    let ui = window.global::<CastUi>();
    ui.set_scanning(state.scanning);
    ui.set_connecting(state.connecting_device_id.is_some());
    ui.set_connected(state.connected_device.is_some());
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

impl Wiring {
    pub(crate) fn apply_cast_state(&self, state: CastState) {
        if let Some(err) = state.error.as_deref() {
            self.app
                .logs()
                .record(logs::Source::App, "Casting", logs::Level::Warn, err);
        }
        if let Some(window) = self.window.upgrade() {
            apply_state(&window, &state);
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
}
