//! Pure-Rust Chromecast backend: on-demand mDNS discovery (`_googlecast._tcp.local.`) and
//! Google Cast v2 session lifecycle over `chromecast_session`.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::chromecast_session::{emit_to, run_cast_session, SessionCmd};
use super::subtitles::CastSubtitleStyle;
use super::{CastBackend, CastDevice, CastEvent, CastLoadRequest, CastProtocol, EventSink};

const MDNS_SERVICE_TYPE: &str = "_googlecast._tcp.local.";

struct DiscoveryHandle {
    daemon: ServiceDaemon,
    task: JoinHandle<()>,
}

struct SessionHandle {
    device_id: String,
    cmd_tx: mpsc::UnboundedSender<SessionCmd>,
    task: JoinHandle<()>,
}

/// Pure-Rust Chromecast discovery and Cast v2 control backend.
pub struct ChromecastBackend {
    tokio: tokio::runtime::Handle,
    sink: Arc<Mutex<Option<EventSink>>>,
    discovery: Mutex<Option<DiscoveryHandle>>,
    session: Mutex<Option<SessionHandle>>,
}

impl ChromecastBackend {
    pub fn new(tokio: tokio::runtime::Handle) -> Self {
        Self {
            tokio,
            sink: Arc::new(Mutex::new(None)),
            discovery: Mutex::new(None),
            session: Mutex::new(None),
        }
    }

    fn emit(&self, event: CastEvent) {
        emit_to(&self.sink, event);
    }

    fn send_cmd(&self, cmd: SessionCmd) -> Result<(), String> {
        let guard = self.session.lock().unwrap();
        let Some(handle) = guard.as_ref() else {
            return Err("No active Cast Session.".to_owned());
        };
        handle
            .cmd_tx
            .send(cmd)
            .map_err(|_| "Cast Session closed.".to_owned())
    }
}

impl CastBackend for ChromecastBackend {
    fn set_event_sink(&self, sink: EventSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }

    fn start_discovery(&self) -> Result<(), String> {
        let mut slot = self.discovery.lock().unwrap();
        if slot.is_some() {
            return Ok(());
        }
        let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS discovery failed: {e}"))?;
        let receiver = daemon
            .browse(MDNS_SERVICE_TYPE)
            .map_err(|e| format!("mDNS browse failed: {e}"))?;
        let sink = self.sink.clone();
        let task = self.tokio.spawn(async move {
            let mut full_to_id = std::collections::HashMap::<String, String>::new();
            while let Ok(event) = receiver.recv_async().await {
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        if let Some(dev) = device_from_mdns(&info) {
                            full_to_id.insert(info.get_fullname().to_owned(), dev.id.clone());
                            emit_to(&sink, CastEvent::DeviceFound(dev));
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        if let Some(id) = full_to_id.remove(&fullname) {
                            emit_to(&sink, CastEvent::DeviceLost(id));
                        }
                    }
                    _ => {}
                }
            }
        });
        *slot = Some(DiscoveryHandle { daemon, task });
        Ok(())
    }

    fn stop_discovery(&self) {
        if let Some(handle) = self.discovery.lock().unwrap().take() {
            handle.task.abort();
            let _ = handle.daemon.shutdown();
        }
    }

    fn connect(&self, device: &CastDevice, app_id: &str) -> Result<(), String> {
        let _ = self.disconnect();
        let device = device.clone();
        let app_id = app_id.to_owned();
        let sink = self.sink.clone();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let device_id = device.id.clone();
        let task = self.tokio.spawn(async move {
            run_cast_session(device, app_id, cmd_rx, sink).await;
        });
        *self.session.lock().unwrap() = Some(SessionHandle {
            device_id,
            cmd_tx,
            task,
        });
        Ok(())
    }

    fn disconnect(&self) -> Result<(), String> {
        if let Some(handle) = self.session.lock().unwrap().take() {
            let _ = handle.cmd_tx.send(SessionCmd::Disconnect);
            let device_id = handle.device_id;
            self.tokio.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(2), handle.task).await;
            });
            self.emit(CastEvent::Disconnected {
                device_id,
                reason: None,
            });
        }
        Ok(())
    }

    fn load(&self, req: CastLoadRequest) -> Result<(), String> {
        self.send_cmd(SessionCmd::Load(req))
    }

    fn play(&self) -> Result<(), String> {
        self.send_cmd(SessionCmd::Play)
    }

    fn pause(&self) -> Result<(), String> {
        self.send_cmd(SessionCmd::Pause)
    }

    fn seek(&self, seconds: f64) -> Result<(), String> {
        self.send_cmd(SessionCmd::Seek(seconds))
    }

    fn stop_media(&self) -> Result<(), String> {
        self.send_cmd(SessionCmd::StopMedia)
    }

    fn set_volume(&self, level_0_to_100: f64) -> Result<(), String> {
        self.send_cmd(SessionCmd::SetVolume(level_0_to_100))
    }

    fn set_muted(&self, muted: bool) -> Result<(), String> {
        self.send_cmd(SessionCmd::SetMuted(muted))
    }

    fn set_active_tracks(
        &self,
        active_track_ids: Vec<i64>,
        style: Option<CastSubtitleStyle>,
    ) -> Result<(), String> {
        self.send_cmd(SessionCmd::EditTracksInfo(active_track_ids, style))
    }
}

impl Drop for ChromecastBackend {
    fn drop(&mut self) {
        self.stop_discovery();
        let _ = self.disconnect();
    }
}

fn device_from_mdns(info: &mdns_sd::ServiceInfo) -> Option<CastDevice> {
    let host = info
        .get_addresses_v4()
        .into_iter()
        .next()
        .copied()
        .map(IpAddr::V4)
        .or_else(|| info.get_addresses().iter().copied().next())?;
    let props = info.get_properties();
    let id = props
        .get_property_val_str("id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| info.get_fullname())
        .to_owned();
    let name = props
        .get_property_val_str("fn")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| info.get_fullname())
        .to_owned();
    let model = props
        .get_property_val_str("md")
        .unwrap_or("Chromecast")
        .to_owned();
    Some(CastDevice {
        id,
        name,
        model,
        host,
        port: info.get_port(),
        protocol: CastProtocol::Chromecast,
    })
}
