//! Composite [`CastBackend`] combining Chromecast (mDNS / Cast v2) and DLNA (SSDP / UPnP)
//! behind a single protocol-agnostic backend seam.

use std::sync::Mutex;

use super::chromecast::ChromecastBackend;
use super::dlna::DlnaBackend;
use super::subtitles::CastSubtitleStyle;
use super::{CastBackend, CastDevice, CastLoadRequest, CastProtocol, EventSink};

/// Runs Chromecast and DLNA discovery side by side and routes session commands by protocol.
pub struct CompositeCastBackend {
    chromecast: ChromecastBackend,
    dlna: DlnaBackend,
    active_protocol: Mutex<Option<CastProtocol>>,
}

impl CompositeCastBackend {
    pub fn new(tokio: tokio::runtime::Handle) -> Self {
        Self {
            chromecast: ChromecastBackend::new(tokio.clone()),
            dlna: DlnaBackend::new(tokio),
            active_protocol: Mutex::new(None),
        }
    }

    fn active(&self) -> Result<&dyn CastBackend, String> {
        match *self.active_protocol.lock().unwrap() {
            Some(CastProtocol::Chromecast) => Ok(&self.chromecast),
            Some(CastProtocol::Dlna) => Ok(&self.dlna),
            None => Err("No active Cast Session.".to_owned()),
        }
    }
}

impl CastBackend for CompositeCastBackend {
    fn set_event_sink(&self, sink: EventSink) {
        self.chromecast.set_event_sink(sink.clone());
        self.dlna.set_event_sink(sink);
    }

    fn start_discovery(&self) -> Result<(), String> {
        let cc = self.chromecast.start_discovery();
        let dlna = self.dlna.start_discovery();
        match (cc, dlna) {
            (Ok(()), _) | (_, Ok(())) => Ok(()),
            (Err(e), Err(_)) => Err(e),
        }
    }

    fn stop_discovery(&self) {
        self.chromecast.stop_discovery();
        self.dlna.stop_discovery();
    }

    fn connect(&self, device: &CastDevice, app_id: &str) -> Result<(), String> {
        let _ = self.disconnect();
        *self.active_protocol.lock().unwrap() = Some(device.protocol);
        let res = match device.protocol {
            CastProtocol::Chromecast => self.chromecast.connect(device, app_id),
            CastProtocol::Dlna => self.dlna.connect(device, app_id),
        };
        if res.is_err() {
            *self.active_protocol.lock().unwrap() = None;
        }
        res
    }

    fn disconnect(&self) -> Result<(), String> {
        let prev = self.active_protocol.lock().unwrap().take();
        match prev {
            Some(CastProtocol::Chromecast) => self.chromecast.disconnect(),
            Some(CastProtocol::Dlna) => self.dlna.disconnect(),
            None => Ok(()),
        }
    }

    fn load(&self, req: CastLoadRequest) -> Result<(), String> {
        self.active()?.load(req)
    }

    fn play(&self) -> Result<(), String> {
        self.active()?.play()
    }

    fn pause(&self) -> Result<(), String> {
        self.active()?.pause()
    }

    fn seek(&self, seconds: f64) -> Result<(), String> {
        self.active()?.seek(seconds)
    }

    fn stop_media(&self) -> Result<(), String> {
        self.active()?.stop_media()
    }

    fn set_volume(&self, level_0_to_100: f64) -> Result<(), String> {
        self.active()?.set_volume(level_0_to_100)
    }

    fn set_muted(&self, muted: bool) -> Result<(), String> {
        self.active()?.set_muted(muted)
    }

    fn set_active_tracks(
        &self,
        active_track_ids: Vec<i64>,
        style: Option<CastSubtitleStyle>,
    ) -> Result<(), String> {
        self.active()?.set_active_tracks(active_track_ids, style)
    }
}
