//! Subtitle WebVTT sidecar URL construction, Chromecast `TextTrackStyle` mapping,
//! image-subtitle detection, and `/hlsv2/{id}/burn` + audio-track URL helpers.

use std::net::IpAddr;

use serde_json::{json, Value};
use url::Url;

use super::lan;
use super::transcode::stream_session_id;

/// Chromecast `TextTrackStyle` mapped from user subtitle appearance settings.
#[derive(Clone, Debug, PartialEq)]
pub struct CastSubtitleStyle {
    pub font_scale: f64,
    pub foreground_color: String,
    pub background_color: String,
    pub edge_color: String,
    pub edge_type: &'static str,
}

impl Default for CastSubtitleStyle {
    fn default() -> Self {
        Self {
            font_scale: 1.0,
            foreground_color: "#FFFFFFFF".to_owned(),
            background_color: "#00000000".to_owned(),
            edge_color: "#000000FF".to_owned(),
            edge_type: "OUTLINE",
        }
    }
}

impl CastSubtitleStyle {
    /// Maps Stremio Lightning subtitle settings (`subtitles_size` percent and `#AARRGGBB` /
    /// `#RRGGBB` colors) to Chromecast `#RRGGBBAA` `TextTrackStyle`.
    pub fn from_settings(
        size_percent: u32,
        text_color: &str,
        background_color: &str,
        outline_color: &str,
    ) -> Self {
        let font_scale = (f64::from(size_percent) / 100.0).clamp(0.5, 3.0);
        let foreground = argb_to_rgba(text_color, "#FFFFFFFF");
        let background = argb_to_rgba(background_color, "#00000000");
        let edge = argb_to_rgba(outline_color, "#000000FF");
        let edge_type = if edge.ends_with("00") {
            "NONE"
        } else {
            "OUTLINE"
        };
        Self {
            font_scale,
            foreground_color: foreground,
            background_color: background,
            edge_color: edge,
            edge_type,
        }
    }

    pub fn to_cast_json(&self) -> Value {
        json!({
            "fontScale": self.font_scale,
            "foregroundColor": self.foreground_color,
            "backgroundColor": self.background_color,
            "edgeType": self.edge_type,
            "edgeColor": self.edge_color,
        })
    }
}

/// Converts Stremio/mpv `#AARRGGBB` (or `#RRGGBB`) hex colors to Chromecast `#RRGGBBAA`.
pub fn argb_to_rgba(input: &str, fallback: &str) -> String {
    let raw = input.trim().trim_start_matches('#');
    if raw.len() == 8 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
        let alpha = &raw[0..2];
        let rgb = &raw[2..8];
        return format!("#{rgb}{alpha}").to_ascii_uppercase();
    }
    if raw.len() == 6 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
        return format!("#{raw}FF").to_ascii_uppercase();
    }
    fallback.to_owned()
}

/// Sidecar WebVTT subtitle track attached to a Chromecast `LOAD` or DLNA `CaptionInfoEx`.
#[derive(Clone, Debug, PartialEq)]
pub struct CastSubtitleTrack {
    pub track_id: i64,
    pub url: String,
    pub name: String,
    pub language: String,
    pub style: CastSubtitleStyle,
}

/// User subtitle selection handed to [`super::CastService::select_subtitle`].
#[derive(Clone, Debug, PartialEq)]
pub struct CastSubtitleChoice {
    pub url: Option<String>,
    pub embedded_index: Option<usize>,
    pub codec: Option<String>,
    pub name: String,
    pub language: String,
    pub style: CastSubtitleStyle,
}

impl CastSubtitleChoice {
    /// Returns `true` for image-based subtitle codecs (PGS, VobSub, DVD/DVB) that require burn-in.
    pub fn is_image_based(&self) -> bool {
        if let Some(codec) = self.codec.as_deref() {
            let c = codec.to_ascii_lowercase();
            if c.contains("pgs")
                || c.contains("vobsub")
                || c.contains("dvd_subtitle")
                || c.contains("dvdsub")
                || c.contains("dvb_subtitle")
                || c.contains("xsub")
            {
                return true;
            }
        }
        if let Some(url) = self.url.as_deref() {
            let lower = url
                .split(['?', '#'])
                .next()
                .unwrap_or(url)
                .to_ascii_lowercase();
            if lower.ends_with(".sup") || lower.ends_with(".idx") || lower.ends_with(".sub") {
                return true;
            }
        }
        false
    }
}

/// Pure helper building `http://<lan_ip>:<port>/subtitles.vtt?from=<encoded_sub_url>`.
pub fn build_webvtt_url_with(
    server_base_url: &str,
    subtitle_url: &str,
    lan_ip: Option<IpAddr>,
) -> Option<String> {
    let rewritten_base = lan::rewrite_stream_url_with(server_base_url, lan_ip);
    let mut base = Url::parse(&rewritten_base).ok()?;
    base.set_path("/subtitles.vtt");
    base.set_query(None);
    base.query_pairs_mut().append_pair("from", subtitle_url);
    Some(base.to_string())
}

/// Builds the `/subtitles.vtt?from=...` URL on the host LAN IP reachable by `device_host`.
pub fn build_webvtt_url(
    server_base_url: &str,
    subtitle_url: &str,
    device_host: IpAddr,
) -> Option<String> {
    let resolved_base = lan::resolve_cast_url(server_base_url, device_host);
    build_webvtt_url_with(&resolved_base, subtitle_url, None)
}

/// Pure helper building `/hlsv2/<id>/burn` (for burned-in subtitles) or `/hlsv2/<id>/master.m3u8`
/// (for audio-track selection) rewritten onto `lan_ip`.
pub fn build_hlsv2_track_url_with(
    server_base_url: &str,
    media_url: &str,
    burn_subtitle: Option<&CastSubtitleChoice>,
    audio_track: Option<&str>,
    lan_ip: Option<IpAddr>,
) -> Option<String> {
    let rewritten_base = lan::rewrite_stream_url_with(server_base_url, lan_ip);
    let mut base = Url::parse(&rewritten_base).ok()?;
    let id = stream_session_id(media_url);
    if burn_subtitle.is_some() {
        base.set_path(&format!("/hlsv2/{id}/burn"));
    } else {
        base.set_path(&format!("/hlsv2/{id}/master.m3u8"));
    }
    base.set_query(None);
    {
        let mut pairs = base.query_pairs_mut();
        pairs.append_pair("mediaURL", media_url);
        if let Some(sub) = burn_subtitle {
            if let Some(sub_url) = sub.url.as_deref().filter(|s| !s.is_empty()) {
                pairs.append_pair("subtitlesURL", sub_url);
            } else if let Some(idx) = sub.embedded_index {
                pairs.append_pair("subtitleTrack", &idx.to_string());
            }
        }
        if let Some(audio) = audio_track.filter(|s| !s.is_empty()) {
            pairs.append_pair("audioTrack", audio);
        }
    }
    Some(base.to_string())
}

/// Builds the `/hlsv2/{id}/burn` or `/hlsv2/{id}/master.m3u8` track URL on the host LAN IP.
pub fn build_hlsv2_track_url(
    server_base_url: &str,
    media_url: &str,
    burn_subtitle: Option<&CastSubtitleChoice>,
    audio_track: Option<&str>,
    device_host: IpAddr,
) -> Option<String> {
    let resolved_base = lan::resolve_cast_url(server_base_url, device_host);
    build_hlsv2_track_url_with(&resolved_base, media_url, burn_subtitle, audio_track, None)
}
