//! Pure-Rust SSDP response parsing, UPnP MediaRenderer device XML parsing, and
//! SOAP `AVTransport:1` / `RenderingControl:1` envelope builders and parsers.

use url::Url;

use super::types::CastPlaybackState;

pub const SSDP_MULTICAST_ADDR: &str = "239.255.255.250:1900";
pub const MEDIA_RENDERER_ST: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";
pub const AV_TRANSPORT_SERVICE: &str = "urn:schemas-upnp-org:service:AVTransport:1";
pub const RENDERING_CONTROL_SERVICE: &str = "urn:schemas-upnp-org:service:RenderingControl:1";

/// Returns the SSDP `M-SEARCH` UDP packet targeting UPnP `MediaRenderer:1` devices.
pub fn ssdp_msearch_packet() -> &'static str {
    "M-SEARCH * HTTP/1.1\r\n\
     HOST: 239.255.255.250:1900\r\n\
     MAN: \"ssdp:discover\"\r\n\
     MX: 2\r\n\
     ST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\
     \r\n"
}

/// Parsed fields from an SSDP `M-SEARCH` response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsdpHit {
    pub location: String,
    pub usn: String,
}

/// Parses an SSDP HTTP-over-UDP response for a `MediaRenderer` device.
pub fn parse_ssdp_response(raw: &str) -> Option<SsdpHit> {
    let mut location = None;
    let mut usn = None;
    let mut st_matches = false;
    for line in raw.lines() {
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        let key = name.trim().to_ascii_lowercase();
        let value = val.trim();
        match key.as_str() {
            "location" if !value.is_empty() => location = Some(value.to_owned()),
            "usn" if !value.is_empty() => usn = Some(value.to_owned()),
            "st" | "nt" => {
                if value.contains("MediaRenderer") {
                    st_matches = true;
                }
            }
            _ => {}
        }
    }
    if !st_matches {
        return None;
    }
    Some(SsdpHit {
        location: location?,
        usn: usn.unwrap_or_default(),
    })
}

/// Parsed UPnP MediaRenderer description and resolved SOAP control endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DlnaDeviceDesc {
    pub udn: String,
    pub friendly_name: String,
    pub model_name: String,
    pub av_transport_url: String,
    pub rendering_control_url: Option<String>,
    pub supports_caption_info_ex: bool,
}

/// Parses a UPnP device description XML document and resolves service `controlURL`s against
/// `location_url`.
pub fn parse_device_xml(xml: &str, location_url: &str) -> Option<DlnaDeviceDesc> {
    let base = Url::parse(location_url).ok()?;
    let udn = xml_tag_text(xml, "UDN").unwrap_or_else(|| location_url.to_owned());
    let friendly_name = xml_tag_text(xml, "friendlyName").unwrap_or_else(|| "DLNA TV".to_owned());
    let model_name = xml_tag_text(xml, "modelName").unwrap_or_else(|| "DLNA Renderer".to_owned());
    let av_transport_url = find_service_control_url(xml, AV_TRANSPORT_SERVICE, &base)?;
    let rendering_control_url = find_service_control_url(xml, RENDERING_CONTROL_SERVICE, &base);
    let lower = xml.to_ascii_lowercase();
    let supports_caption_info_ex = lower.contains("captioninfo")
        || lower.contains("sec:productcap")
        || lower.contains("samsung")
        || lower.contains("lge");
    Some(DlnaDeviceDesc {
        udn,
        friendly_name,
        model_name,
        av_transport_url,
        rendering_control_url,
        supports_caption_info_ex,
    })
}

fn find_service_control_url(xml: &str, service_type: &str, base: &Url) -> Option<String> {
    let mut rest = xml;
    while let Some(start) = rest.find("<service>") {
        let after = &rest[start + "<service>".len()..];
        let Some(end) = after.find("</service>") else {
            break;
        };
        let block = &after[..end];
        if xml_tag_text(block, "serviceType").as_deref() == Some(service_type) {
            if let Some(ctrl) = xml_tag_text(block, "controlURL") {
                return base.join(ctrl.trim()).ok().map(|u| u.to_string());
            }
        }
        rest = &after[end + "</service>".len()..];
    }
    None
}

/// Extracts the inner text of the first `<tag>...</tag>` element (ignoring XML namespaces).
pub fn xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    if let Some(s) = xml.find(&open) {
        let rest = &xml[s + open.len()..];
        let e = rest.find(&close)?;
        return Some(rest[..e].trim().to_owned());
    }
    let open_prefix = format!("<{tag} ");
    let s = xml.find(&open_prefix)?;
    let after_open = &xml[s + open_prefix.len()..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let e = body.find(&close)?;
    Some(body[..e].trim().to_owned())
}

pub fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn soap_envelope(service: &str, action: &str, inner_xml: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body><u:{action} xmlns:u=\"{service}\">{inner_xml}</u:{action}></s:Body></s:Envelope>"
    )
}

/// Builds a `SetAVTransportURI` SOAP envelope with DIDL-Lite metadata and optional `CaptionInfoEx`.
pub fn soap_set_av_transport_uri(
    media_url: &str,
    title: &str,
    content_type: &str,
    subtitle_vtt_url: Option<&str>,
) -> String {
    let esc_url = xml_escape(media_url);
    let esc_title = xml_escape(title);
    let esc_mime = xml_escape(content_type);
    let caption = subtitle_vtt_url
        .map(|u| {
            format!(
                "<sec:CaptionInfoEx sec:type=\"vtt\">{}</sec:CaptionInfoEx>",
                xml_escape(u)
            )
        })
        .unwrap_or_default();
    let didl = format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" \
         xmlns:sec=\"http://www.sec.co.kr/\">\
         <item id=\"0\" parentID=\"-1\" restricted=\"1\">\
         <dc:title>{esc_title}</dc:title>\
         <upnp:class>object.item.videoItem</upnp:class>\
         <res protocolInfo=\"http-get:*:{esc_mime}:DLNA.ORG_OP=01;DLNA.ORG_FLAGS=01700000000000000000000000000000\">{esc_url}</res>\
         {caption}\
         </item></DIDL-Lite>"
    );
    let body = format!(
        "<InstanceID>0</InstanceID>\
         <CurrentURI>{esc_url}</CurrentURI>\
         <CurrentURIMetaData>{}</CurrentURIMetaData>",
        xml_escape(&didl)
    );
    soap_envelope(AV_TRANSPORT_SERVICE, "SetAVTransportURI", &body)
}

pub fn soap_play() -> String {
    soap_envelope(
        AV_TRANSPORT_SERVICE,
        "Play",
        "<InstanceID>0</InstanceID><Speed>1</Speed>",
    )
}

pub fn soap_pause() -> String {
    soap_envelope(AV_TRANSPORT_SERVICE, "Pause", "<InstanceID>0</InstanceID>")
}

pub fn soap_stop() -> String {
    soap_envelope(AV_TRANSPORT_SERVICE, "Stop", "<InstanceID>0</InstanceID>")
}

pub fn soap_seek(seconds: f64) -> String {
    let target = format_hms(seconds);
    soap_envelope(
        AV_TRANSPORT_SERVICE,
        "Seek",
        &format!("<InstanceID>0</InstanceID><Unit>REL_TIME</Unit><Target>{target}</Target>"),
    )
}

pub fn soap_get_position_info() -> String {
    soap_envelope(
        AV_TRANSPORT_SERVICE,
        "GetPositionInfo",
        "<InstanceID>0</InstanceID>",
    )
}

pub fn soap_get_transport_info() -> String {
    soap_envelope(
        AV_TRANSPORT_SERVICE,
        "GetTransportInfo",
        "<InstanceID>0</InstanceID>",
    )
}

pub fn soap_set_volume(level_0_to_100: f64) -> String {
    let vol = level_0_to_100.clamp(0.0, 100.0).round() as u32;
    soap_envelope(
        RENDERING_CONTROL_SERVICE,
        "SetVolume",
        &format!(
            "<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>{vol}</DesiredVolume>"
        ),
    )
}

pub fn soap_set_mute(muted: bool) -> String {
    let flag = if muted { "1" } else { "0" };
    soap_envelope(
        RENDERING_CONTROL_SERVICE,
        "SetMute",
        &format!(
            "<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredMute>{flag}</DesiredMute>"
        ),
    )
}

/// Formats seconds as UPnP `HH:MM:SS`.
pub fn format_hms(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Parses UPnP `HH:MM:SS` (or `HH:MM:SS.fff`) into seconds.
pub fn parse_hms(input: &str) -> Option<f64> {
    let mut parts = input.trim().split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some((h * 3600.0 + m * 60.0 + s).max(0.0))
}

/// Parses `(rel_time_secs, duration_secs)` from a `GetPositionInfoResponse` SOAP XML body.
pub fn parse_position_info(xml: &str) -> Option<(f64, f64)> {
    let rel = xml_tag_text(xml, "RelTime").and_then(|s| parse_hms(&s))?;
    let dur = xml_tag_text(xml, "TrackDuration")
        .and_then(|s| parse_hms(&s))
        .unwrap_or(0.0);
    Some((rel, dur))
}

/// Parses `CurrentTransportState` from a `GetTransportInfoResponse` SOAP XML body.
pub fn parse_transport_state(xml: &str) -> Option<CastPlaybackState> {
    let state = xml_tag_text(xml, "CurrentTransportState")?;
    Some(match state.as_str() {
        "PLAYING" => CastPlaybackState::Playing,
        "PAUSED_PLAYBACK" => CastPlaybackState::Paused,
        "TRANSITIONING" => CastPlaybackState::Buffering,
        _ => CastPlaybackState::Idle,
    })
}
