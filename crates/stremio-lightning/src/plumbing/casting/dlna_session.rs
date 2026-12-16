//! Async network tasks for [`super::dlna::DlnaBackend`]: SSDP UDP discovery,
//! `AVTransport` load/position polling, and SOAP HTTP POST transport.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::UdpSocket;
use url::Url;

use super::dlna_xml::{self, DlnaDeviceDesc, AV_TRANSPORT_SERVICE, SSDP_MULTICAST_ADDR};
use super::subtitles::{self, CastSubtitleChoice};
use super::types::{
    CastDevice, CastEvent, CastLoadRequest, CastMediaStatus, CastPlaybackState, CastProtocol,
    EventSink,
};

const POLL_INTERVAL: Duration = Duration::from_secs(1);

pub(super) async fn run_dlna_load(
    http: reqwest::Client,
    device: CastDevice,
    desc: DlnaDeviceDesc,
    req: CastLoadRequest,
    sink: Arc<Mutex<Option<EventSink>>>,
) {
    let mut media_url = req.url.clone();
    let mut caption_vtt = None;
    if let Some(sub) = req.subtitle.as_ref() {
        if desc.supports_caption_info_ex {
            caption_vtt = Some(sub.url.clone());
        } else if let Some(base) = req.server_base_url.as_deref() {
            let choice = CastSubtitleChoice {
                url: Some(sub.url.clone()),
                embedded_index: None,
                codec: None,
                name: sub.name.clone(),
                language: sub.language.clone(),
                style: sub.style.clone(),
            };
            if let Some(burn) =
                subtitles::build_hlsv2_track_url(base, &req.url, Some(&choice), None, device.host)
            {
                media_url = burn;
            }
        }
    }
    let set_uri = dlna_xml::soap_set_av_transport_uri(
        &media_url,
        &req.title,
        &req.content_type,
        caption_vtt.as_deref(),
    );
    let url = &desc.av_transport_url;
    if let Err(err) = send_soap(
        &http,
        url,
        AV_TRANSPORT_SERVICE,
        "SetAVTransportURI",
        set_uri,
    )
    .await
    {
        if let Some(cb) = sink.lock().unwrap().clone() {
            cb(CastEvent::LoadFailed { reason: err });
        }
        return;
    }
    if let Err(err) = send_soap(
        &http,
        url,
        AV_TRANSPORT_SERVICE,
        "Play",
        dlna_xml::soap_play(),
    )
    .await
    {
        if let Some(cb) = sink.lock().unwrap().clone() {
            cb(CastEvent::LoadFailed { reason: err });
        }
        return;
    }
    if req.start_time > 1.0 {
        let _ = send_soap(
            &http,
            url,
            AV_TRANSPORT_SERVICE,
            "Seek",
            dlna_xml::soap_seek(req.start_time),
        )
        .await;
    }
}

pub(super) async fn run_ssdp_discovery(
    http: reqwest::Client,
    sink: Arc<Mutex<Option<EventSink>>>,
    discovered: Arc<Mutex<HashMap<String, DlnaDeviceDesc>>>,
) {
    let Ok(sock) = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)).await
    else {
        return;
    };
    let Ok(target) = SSDP_MULTICAST_ADDR.parse::<SocketAddr>() else {
        return;
    };
    let packet = dlna_xml::ssdp_msearch_packet().as_bytes();
    let _ = sock.send_to(packet, target).await;
    let mut buf = [0u8; 4096];
    let mut seen_locations = HashSet::new();
    while let Ok((len, peer)) = sock.recv_from(&mut buf).await {
        let Ok(raw) = std::str::from_utf8(&buf[..len]) else {
            continue;
        };
        let Some(hit) = dlna_xml::parse_ssdp_response(raw) else {
            continue;
        };
        if !seen_locations.insert(hit.location.clone()) {
            continue;
        }
        let Ok(resp) = http.get(&hit.location).send().await else {
            continue;
        };
        let Ok(xml) = resp.text().await else {
            continue;
        };
        let Some(desc) = dlna_xml::parse_device_xml(&xml, &hit.location) else {
            continue;
        };
        let port = Url::parse(&hit.location)
            .ok()
            .and_then(|u| u.port_or_known_default())
            .unwrap_or(80);
        let id = format!("dlna:{}", desc.udn);
        let dev = CastDevice {
            id: id.clone(),
            name: desc.friendly_name.clone(),
            model: desc.model_name.clone(),
            host: peer.ip(),
            port,
            protocol: CastProtocol::Dlna,
        };
        discovered.lock().unwrap().insert(id, desc);
        if let Some(cb) = sink.lock().unwrap().clone() {
            cb(CastEvent::DeviceFound(dev));
        }
    }
}

pub(super) async fn run_poll_loop(
    http: reqwest::Client,
    av_url: String,
    sink: Arc<Mutex<Option<EventSink>>>,
) {
    let mut tick = tokio::time::interval(POLL_INTERVAL);
    let mut was_playing = false;
    loop {
        tick.tick().await;
        let Ok(transport_xml) = send_soap(
            &http,
            &av_url,
            AV_TRANSPORT_SERVICE,
            "GetTransportInfo",
            dlna_xml::soap_get_transport_info(),
        )
        .await
        else {
            continue;
        };
        let state =
            dlna_xml::parse_transport_state(&transport_xml).unwrap_or(CastPlaybackState::Idle);
        let (time, duration) = send_soap(
            &http,
            &av_url,
            AV_TRANSPORT_SERVICE,
            "GetPositionInfo",
            dlna_xml::soap_get_position_info(),
        )
        .await
        .ok()
        .and_then(|xml| dlna_xml::parse_position_info(&xml))
        .unwrap_or((0.0, 0.0));
        let ended = was_playing && state == CastPlaybackState::Idle && duration > 0.0;
        was_playing = state == CastPlaybackState::Playing;
        let status = CastMediaStatus {
            loaded: state != CastPlaybackState::Idle,
            state,
            time,
            duration,
            volume: 100.0,
            muted: false,
            ended,
        };
        if let Some(cb) = sink.lock().unwrap().clone() {
            cb(CastEvent::MediaStatus(status));
        }
    }
}

pub(super) async fn send_soap(
    http: &reqwest::Client,
    url: &str,
    service: &str,
    action: &str,
    body: String,
) -> Result<String, String> {
    let resp = http
        .post(url)
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPAction", format!("\"{service}#{action}\""))
        .body(body)
        .send()
        .await
        .map_err(|e| format!("DLNA {action} failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("DLNA {action} returned HTTP {}", resp.status()));
    }
    resp.text()
        .await
        .map_err(|e| format!("DLNA {action} read failed: {e}"))
}
