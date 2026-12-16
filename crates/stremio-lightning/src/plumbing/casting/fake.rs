//! In-memory fake [`CastBackend`] for unit and headless Slint integration tests.

use std::sync::{Arc, Mutex};

use super::{CastBackend, CastDevice, CastEvent, EventSink};

#[derive(Default)]
struct FakeState {
    sink: Option<EventSink>,
    discovery_starts: usize,
    discovery_stops: usize,
    connected_calls: Vec<(String, String)>,
    disconnect_calls: usize,
    fail_discovery: Option<String>,
    fail_connect: Option<String>,
    auto_connect: bool,
}

/// Deterministic in-memory `CastBackend` recording calls and injecting synthetic events.
pub struct FakeCastBackend {
    state: Mutex<FakeState>,
}

impl FakeCastBackend {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeState {
                auto_connect: true,
                ..Default::default()
            }),
        })
    }

    pub fn set_auto_connect(&self, auto: bool) {
        self.state.lock().unwrap().auto_connect = auto;
    }

    pub fn set_fail_discovery(&self, err: Option<String>) {
        self.state.lock().unwrap().fail_discovery = err;
    }

    pub fn set_fail_connect(&self, err: Option<String>) {
        self.state.lock().unwrap().fail_connect = err;
    }

    pub fn emit(&self, event: CastEvent) {
        if let Some(sink) = self.state.lock().unwrap().sink.clone() {
            sink(event);
        }
    }

    pub fn discovery_starts(&self) -> usize {
        self.state.lock().unwrap().discovery_starts
    }

    pub fn discovery_stops(&self) -> usize {
        self.state.lock().unwrap().discovery_stops
    }

    pub fn connected_calls(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().connected_calls.clone()
    }

    pub fn disconnect_calls(&self) -> usize {
        self.state.lock().unwrap().disconnect_calls
    }
}

impl CastBackend for FakeCastBackend {
    fn set_event_sink(&self, sink: EventSink) {
        self.state.lock().unwrap().sink = Some(sink);
    }

    fn start_discovery(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.discovery_starts += 1;
        if let Some(err) = st.fail_discovery.clone() {
            return Err(err);
        }
        Ok(())
    }

    fn stop_discovery(&self) {
        self.state.lock().unwrap().discovery_stops += 1;
    }

    fn connect(&self, device: &CastDevice, app_id: &str) -> Result<(), String> {
        let (sink, auto) = {
            let mut st = self.state.lock().unwrap();
            st.connected_calls
                .push((device.id.clone(), app_id.to_owned()));
            if let Some(err) = st.fail_connect.clone() {
                return Err(err);
            }
            (st.sink.clone(), st.auto_connect)
        };
        if auto {
            if let Some(cb) = sink {
                cb(CastEvent::Connected {
                    device_id: device.id.clone(),
                });
            }
        }
        Ok(())
    }

    fn disconnect(&self) -> Result<(), String> {
        self.state.lock().unwrap().disconnect_calls += 1;
        Ok(())
    }
}
