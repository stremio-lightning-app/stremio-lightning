//! Pure-Rust DLNA / UPnP MediaRenderer backend behind [`CastBackend`]: on-demand SSDP
//! discovery, SOAP `AVTransport` / `RenderingControl` commands, and position polling.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;

use super::dlna_session::{run_dlna_load, run_poll_loop, run_ssdp_discovery, send_soap};
use super::dlna_xml::{self, DlnaDeviceDesc, AV_TRANSPORT_SERVICE, RENDERING_CONTROL_SERVICE};
use super::subtitles::CastSubtitleStyle;
use super::types::{CastBackend, CastDevice, CastEvent, CastLoadRequest, EventSink};

struct ActiveDlna {
    device: CastDevice,
    desc: DlnaDeviceDesc,
    last_req: Option<CastLoadRequest>,
    poll_task: JoinHandle<()>,
}

/// Pure-Rust DLNA / UPnP renderer backend.
pub struct DlnaBackend {
    tokio: tokio::runtime::Handle,
    http: reqwest::Client,
    sink: Arc<Mutex<Option<EventSink>>>,
    discovered: Arc<Mutex<HashMap<String, DlnaDeviceDesc>>>,
    discovery_task: Mutex<Option<JoinHandle<()>>>,
    active: Arc<Mutex<Option<ActiveDlna>>>,
}

impl DlnaBackend {
    pub fn new(tokio: tokio::runtime::Handle) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap_or_default();
        Self {
            tokio,
            http,
            sink: Arc::new(Mutex::new(None)),
            discovered: Arc::new(Mutex::new(HashMap::new())),
            discovery_task: Mutex::new(None),
            active: Arc::new(Mutex::new(None)),
        }
    }

    fn emit(&self, event: CastEvent) {
        if let Some(cb) = self.sink.lock().unwrap().clone() {
            cb(event);
        }
    }

    fn soap_async(&self, url: String, service: &'static str, action: &'static str, body: String) {
        let http = self.http.clone();
        let sink = self.sink.clone();
        self.tokio.spawn(async move {
            if let Err(err) = send_soap(&http, &url, service, action, body).await {
                if let Some(cb) = sink.lock().unwrap().clone() {
                    cb(CastEvent::Error(err));
                }
            }
        });
    }

    fn active_desc(&self) -> Result<(CastDevice, DlnaDeviceDesc), String> {
        let guard = self.active.lock().unwrap();
        let Some(act) = guard.as_ref() else {
            return Err("No active DLNA Cast Session.".to_owned());
        };
        Ok((act.device.clone(), act.desc.clone()))
    }
}

impl CastBackend for DlnaBackend {
    fn set_event_sink(&self, sink: EventSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }

    fn start_discovery(&self) -> Result<(), String> {
        let mut slot = self.discovery_task.lock().unwrap();
        if slot.is_some() {
            return Ok(());
        }
        let http = self.http.clone();
        let sink = self.sink.clone();
        let discovered = self.discovered.clone();
        *slot = Some(self.tokio.spawn(async move {
            run_ssdp_discovery(http, sink, discovered).await;
        }));
        Ok(())
    }

    fn stop_discovery(&self) {
        if let Some(task) = self.discovery_task.lock().unwrap().take() {
            task.abort();
        }
    }

    fn connect(&self, device: &CastDevice, _app_id: &str) -> Result<(), String> {
        let _ = self.disconnect();
        let desc = self
            .discovered
            .lock()
            .unwrap()
            .get(&device.id)
            .cloned()
            .ok_or_else(|| "Selected DLNA Cast Device is no longer available.".to_owned())?;
        let av_url = desc.av_transport_url.clone();
        let http = self.http.clone();
        let sink = self.sink.clone();
        let poll_task = self.tokio.spawn(async move {
            run_poll_loop(http, av_url, sink).await;
        });
        *self.active.lock().unwrap() = Some(ActiveDlna {
            device: device.clone(),
            desc,
            last_req: None,
            poll_task,
        });
        self.emit(CastEvent::Connected {
            device_id: device.id.clone(),
        });
        Ok(())
    }

    fn disconnect(&self) -> Result<(), String> {
        if let Some(act) = self.active.lock().unwrap().take() {
            act.poll_task.abort();
            let http = self.http.clone();
            let url = act.desc.av_transport_url;
            self.tokio.spawn(async move {
                let _ = send_soap(
                    &http,
                    &url,
                    AV_TRANSPORT_SERVICE,
                    "Stop",
                    dlna_xml::soap_stop(),
                )
                .await;
            });
            self.emit(CastEvent::Disconnected {
                device_id: act.device.id,
                reason: None,
            });
        }
        Ok(())
    }

    fn load(&self, req: CastLoadRequest) -> Result<(), String> {
        let (device, desc) = self.active_desc()?;
        if let Some(act) = self.active.lock().unwrap().as_mut() {
            act.last_req = Some(req.clone());
        }
        let http = self.http.clone();
        let sink = self.sink.clone();
        self.tokio.spawn(async move {
            run_dlna_load(http, device, desc, req, sink).await;
        });
        Ok(())
    }

    fn play(&self) -> Result<(), String> {
        let (_, desc) = self.active_desc()?;
        self.soap_async(
            desc.av_transport_url,
            AV_TRANSPORT_SERVICE,
            "Play",
            dlna_xml::soap_play(),
        );
        Ok(())
    }

    fn pause(&self) -> Result<(), String> {
        let (_, desc) = self.active_desc()?;
        self.soap_async(
            desc.av_transport_url,
            AV_TRANSPORT_SERVICE,
            "Pause",
            dlna_xml::soap_pause(),
        );
        Ok(())
    }

    fn seek(&self, seconds: f64) -> Result<(), String> {
        let (_, desc) = self.active_desc()?;
        self.soap_async(
            desc.av_transport_url,
            AV_TRANSPORT_SERVICE,
            "Seek",
            dlna_xml::soap_seek(seconds),
        );
        Ok(())
    }

    fn stop_media(&self) -> Result<(), String> {
        let (_, desc) = self.active_desc()?;
        self.soap_async(
            desc.av_transport_url,
            AV_TRANSPORT_SERVICE,
            "Stop",
            dlna_xml::soap_stop(),
        );
        Ok(())
    }

    fn set_volume(&self, level_0_to_100: f64) -> Result<(), String> {
        let (_, desc) = self.active_desc()?;
        let Some(url) = desc.rendering_control_url else {
            return Ok(());
        };
        self.soap_async(
            url,
            RENDERING_CONTROL_SERVICE,
            "SetVolume",
            dlna_xml::soap_set_volume(level_0_to_100),
        );
        Ok(())
    }

    fn set_muted(&self, muted: bool) -> Result<(), String> {
        let (_, desc) = self.active_desc()?;
        let Some(url) = desc.rendering_control_url else {
            return Ok(());
        };
        self.soap_async(
            url,
            RENDERING_CONTROL_SERVICE,
            "SetMute",
            dlna_xml::soap_set_mute(muted),
        );
        Ok(())
    }

    fn set_active_tracks(
        &self,
        active_track_ids: Vec<i64>,
        _style: Option<CastSubtitleStyle>,
    ) -> Result<(), String> {
        if active_track_ids.is_empty() {
            let last = self
                .active
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|a| a.last_req.clone());
            if let Some(mut req) = last {
                req.subtitle = None;
                return self.load(req);
            }
        }
        Ok(())
    }
}

impl Drop for DlnaBackend {
    fn drop(&mut self) {
        self.stop_discovery();
        let _ = self.disconnect();
    }
}
