//! Direct-play vs. `stream-server` `/hlsv2` transcode routing, `/probe` classification,
//! and `/hlsv2` LAN URL construction for Chromecast playback.

use std::net::IpAddr;

use serde_json::Value;
use sha1::{Digest, Sha1};
use url::Url;

use super::lan;
pub use super::probe::{HttpStreamProber, ProbeOutcome, StreamProber};

/// MIME type sent to Chromecast when loading an `/hlsv2` master playlist.
pub const HLS_CONTENT_TYPE: &str = "application/x-mpegurl";

/// Optional stream metadata from Stremio addon hints used before falling back to `/probe`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamMetadata {
    pub filename: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
}

/// Container and codec summary extracted from `stream-server`'s `/probe` or `/hlsv2/probe`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeInfo {
    pub container: Option<String>,
    pub video_codecs: Vec<String>,
    pub audio_codecs: Vec<String>,
}

/// Final playback route chosen for a Cast load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackRoute {
    DirectPlay,
    Transcode,
}

/// Result of fast metadata inspection before any network `/probe` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataDecision {
    DirectPlay,
    Transcode,
    Unknown,
}

/// Actionable user-facing error when transcoding is needed but `stream-server` is unreachable.
pub fn offline_server_error() -> String {
    "This stream requires transcoding, but stream-server is offline. Start stream-server or check Settings > Streaming and try again.".to_owned()
}

/// Classifies a stream from its URL and addon metadata without network I/O.
pub fn classify_metadata(url: &str, meta: &StreamMetadata) -> MetadataDecision {
    let url_ext = extract_extension(url);
    let file_ext = meta.filename.as_deref().and_then(extract_extension);
    let ext = file_ext.or(url_ext);

    if matches!(ext.as_deref(), Some("m3u8")) {
        return MetadataDecision::DirectPlay;
    }
    if ext.as_deref().is_some_and(is_incompatible_extension) {
        return MetadataDecision::Transcode;
    }
    if has_incompatible_codec_hint(url, meta) {
        return MetadataDecision::Transcode;
    }
    if ext.as_deref().is_some_and(is_compatible_extension) {
        return MetadataDecision::DirectPlay;
    }
    MetadataDecision::Unknown
}

fn extract_extension(input: &str) -> Option<String> {
    let trimmed = input.split(['?', '#']).next().unwrap_or(input);
    let last_segment = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let (_, ext) = last_segment.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 8 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn is_compatible_extension(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v" | "webm" | "m3u8")
}

fn is_incompatible_extension(ext: &str) -> bool {
    matches!(
        ext,
        "mkv" | "avi" | "flv" | "wmv" | "ts" | "m2ts" | "mov" | "vob" | "mpg" | "mpeg" | "ogv"
    )
}

fn has_incompatible_codec_hint(url: &str, meta: &StreamMetadata) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let fields = [
        Some(path),
        meta.filename.as_deref(),
        meta.name.as_deref(),
        meta.description.as_deref(),
    ];
    for text in fields.into_iter().flatten() {
        let lower = text.to_ascii_lowercase();
        if lower.contains("dd+")
            || lower.contains("e-ac-3")
            || lower.contains("ac-3")
            || lower.contains("dts-hd")
            || lower.contains("h.265")
            || lower.contains("h-265")
        {
            return true;
        }
        for token in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
            if matches!(
                token,
                "ac3"
                    | "eac3"
                    | "ec3"
                    | "ddp"
                    | "ddp5"
                    | "ddp51"
                    | "dd5"
                    | "dd51"
                    | "dts"
                    | "dtshd"
                    | "dtsma"
                    | "truehd"
                    | "atmos"
                    | "hevc"
                    | "h265"
                    | "x265"
                    | "av1"
                    | "flac"
            ) {
                return true;
            }
        }
    }
    false
}

/// Parses JSON from `stream-server`'s `/hlsv2/probe` or `/probe` (`ffprobe` shape).
pub fn parse_probe_json(body: &str) -> Option<ProbeInfo> {
    let val: Value = serde_json::from_str(body).ok()?;
    let container = val
        .get("format")
        .and_then(|f| f.get("name").or_else(|| f.get("format_name")))
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    let mut video_codecs = Vec::new();
    let mut audio_codecs = Vec::new();
    if let Some(streams) = val.get("streams").and_then(Value::as_array) {
        for s in streams {
            let kind = s
                .get("track")
                .or_else(|| s.get("codec_type"))
                .and_then(Value::as_str);
            let codec = s
                .get("codec")
                .or_else(|| s.get("codec_name"))
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase);
            match (kind, codec) {
                (Some("video"), Some(c)) => video_codecs.push(c),
                (Some("audio"), Some(c)) => audio_codecs.push(c),
                _ => {}
            }
        }
    }
    if container.is_none() && video_codecs.is_empty() && audio_codecs.is_empty() {
        return None;
    }
    Some(ProbeInfo {
        container,
        video_codecs,
        audio_codecs,
    })
}

/// Classifies a probed stream into `DirectPlay` or `Transcode`.
pub fn classify_probe(info: &ProbeInfo) -> PlaybackRoute {
    let video_ok = info
        .video_codecs
        .iter()
        .all(|c| matches!(c.as_str(), "h264" | "avc1" | "vp9"));
    let audio_ok = info
        .audio_codecs
        .iter()
        .all(|c| matches!(c.as_str(), "aac" | "mp3" | "mp4a"));
    if !video_ok || !audio_ok {
        return PlaybackRoute::Transcode;
    }
    let Some(container) = info.container.as_deref() else {
        return PlaybackRoute::Transcode;
    };
    let formats: Vec<&str> = container.split(',').map(str::trim).collect();
    if formats
        .iter()
        .any(|f| matches!(*f, "mp4" | "hls" | "applehttp"))
    {
        return PlaybackRoute::DirectPlay;
    }
    if formats.contains(&"webm") {
        // ffprobe reports "matroska,webm" for both MKV and WebM; treat as WebM only when VP9.
        let is_webm_video =
            !info.video_codecs.is_empty() && info.video_codecs.iter().all(|c| c == "vp9");
        if is_webm_video || !formats.contains(&"matroska") {
            return PlaybackRoute::DirectPlay;
        }
    }
    PlaybackRoute::Transcode
}

/// Combines metadata inspection with an optional `/probe` fallback when format/codecs are unknown.
pub fn decide_route(
    url: &str,
    meta: &StreamMetadata,
    server_base_url: Option<&str>,
    prober: &dyn StreamProber,
) -> PlaybackRoute {
    match classify_metadata(url, meta) {
        MetadataDecision::DirectPlay => PlaybackRoute::DirectPlay,
        MetadataDecision::Transcode => PlaybackRoute::Transcode,
        MetadataDecision::Unknown => {
            let Some(base) = server_base_url.filter(|s| !s.trim().is_empty()) else {
                return PlaybackRoute::DirectPlay;
            };
            match prober.probe(base, url) {
                ProbeOutcome::Probed(info) => classify_probe(&info),
                ProbeOutcome::ServerOffline(_) | ProbeOutcome::Unavailable => {
                    PlaybackRoute::DirectPlay
                }
            }
        }
    }
}

/// Pure helper building the `/hlsv2/<id>/master.m3u8?mediaURL=...` URL rewritten onto `lan_ip`.
pub fn build_hlsv2_url_with(
    server_base_url: &str,
    media_url: &str,
    lan_ip: Option<IpAddr>,
) -> Option<String> {
    let rewritten_base = lan::rewrite_stream_url_with(server_base_url, lan_ip);
    let mut base = Url::parse(&rewritten_base).ok()?;
    let id = stream_session_id(media_url);
    base.set_path(&format!("/hlsv2/{id}/master.m3u8"));
    base.set_query(None);
    base.query_pairs_mut().append_pair("mediaURL", media_url);
    Some(base.to_string())
}

/// Builds the `/hlsv2` playlist URL on the host LAN IP reachable by `device_host`.
pub fn build_hlsv2_url(
    server_base_url: &str,
    media_url: &str,
    device_host: IpAddr,
) -> Option<String> {
    let resolved_base = lan::resolve_cast_url(server_base_url, device_host);
    build_hlsv2_url_with(&resolved_base, media_url, None)
}

pub(super) fn stream_session_id(media_url: &str) -> String {
    let digest = Sha1::digest(media_url.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
