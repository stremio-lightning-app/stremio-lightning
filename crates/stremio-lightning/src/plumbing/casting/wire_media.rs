//! Google Cast v2 media namespace (`urn:x-cast:com.google.cast.media`) and receiver volume
//! message builders and status parsers.

use serde_json::{json, Value};

use super::subtitles::CastSubtitleStyle;
use super::types::{CastLoadRequest, CastMediaStatus, CastPlaybackState};
use super::wire::{CastMessage, DEFAULT_SENDER_ID, NS_RECEIVER, RECEIVER_ID};

pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";

/// Guesses a Chromecast-friendly MIME type from the stream URL path.
pub fn guess_content_type(url: &str) -> &'static str {
    let lower = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if lower.ends_with(".m3u8") {
        "application/x-mpegurl"
    } else if lower.ends_with(".mpd") {
        "application/dash+xml"
    } else if lower.ends_with(".webm") {
        "video/webm"
    } else if lower.ends_with(".mkv") {
        "video/x-matroska"
    } else if lower.ends_with(".ts") {
        "video/mp2t"
    } else {
        "video/mp4"
    }
}

pub fn load_msg(transport_id: &str, request_id: u64, req: &CastLoadRequest) -> CastMessage {
    let mut metadata = json!({ "metadataType": 0, "title": req.title });
    if let Some(poster) = req.poster_url.as_deref().filter(|s| !s.is_empty()) {
        metadata["images"] = json!([{ "url": poster }]);
    }
    let mut media = json!({
        "contentId": req.url,
        "streamType": "BUFFERED",
        "contentType": req.content_type,
        "metadata": metadata,
    });
    let mut payload = json!({
        "type": "LOAD",
        "requestId": request_id,
        "autoplay": true,
        "currentTime": req.start_time.max(0.0),
    });
    if let Some(sub) = req.subtitle.as_ref() {
        media["tracks"] = json!([{
            "trackId": sub.track_id,
            "type": "TEXT",
            "trackContentId": sub.url,
            "trackContentType": "text/vtt",
            "name": sub.name,
            "language": sub.language,
            "subtype": "SUBTITLES",
        }]);
        media["textTrackStyle"] = sub.style.to_cast_json();
        payload["activeTrackIds"] = json!([sub.track_id]);
    }
    payload["media"] = media;
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: transport_id.to_owned(),
        namespace: NS_MEDIA.to_owned(),
        payload_utf8: payload.to_string(),
    }
}

pub fn edit_tracks_info_msg(
    transport_id: &str,
    media_session_id: i64,
    active_track_ids: &[i64],
    style: Option<&CastSubtitleStyle>,
    request_id: u64,
) -> CastMessage {
    let mut payload = json!({
        "type": "EDIT_TRACKS_INFO",
        "mediaSessionId": media_session_id,
        "activeTrackIds": active_track_ids,
        "requestId": request_id,
    });
    if let Some(style) = style {
        payload["textTrackStyle"] = style.to_cast_json();
    }
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: transport_id.to_owned(),
        namespace: NS_MEDIA.to_owned(),
        payload_utf8: payload.to_string(),
    }
}

pub fn play_msg(transport_id: &str, media_session_id: i64, request_id: u64) -> CastMessage {
    media_cmd(transport_id, "PLAY", media_session_id, request_id)
}

pub fn pause_msg(transport_id: &str, media_session_id: i64, request_id: u64) -> CastMessage {
    media_cmd(transport_id, "PAUSE", media_session_id, request_id)
}

pub fn stop_media_msg(transport_id: &str, media_session_id: i64, request_id: u64) -> CastMessage {
    media_cmd(transport_id, "STOP", media_session_id, request_id)
}

fn media_cmd(
    transport_id: &str,
    kind: &str,
    media_session_id: i64,
    request_id: u64,
) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: transport_id.to_owned(),
        namespace: NS_MEDIA.to_owned(),
        payload_utf8: json!({
            "type": kind,
            "mediaSessionId": media_session_id,
            "requestId": request_id,
        })
        .to_string(),
    }
}

pub fn seek_msg(
    transport_id: &str,
    media_session_id: i64,
    seconds: f64,
    request_id: u64,
) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: transport_id.to_owned(),
        namespace: NS_MEDIA.to_owned(),
        payload_utf8: json!({
            "type": "SEEK",
            "mediaSessionId": media_session_id,
            "currentTime": seconds.max(0.0),
            "requestId": request_id,
        })
        .to_string(),
    }
}

pub fn get_status_msg(transport_id: &str, request_id: u64) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: transport_id.to_owned(),
        namespace: NS_MEDIA.to_owned(),
        payload_utf8: json!({ "type": "GET_STATUS", "requestId": request_id }).to_string(),
    }
}

pub fn set_volume_msg(level_0_to_100: f64, request_id: u64) -> CastMessage {
    let level = (level_0_to_100 / 100.0).clamp(0.0, 1.0);
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: RECEIVER_ID.to_owned(),
        namespace: NS_RECEIVER.to_owned(),
        payload_utf8: json!({
            "type": "SET_VOLUME",
            "volume": { "level": level },
            "requestId": request_id,
        })
        .to_string(),
    }
}

pub fn set_muted_msg(muted: bool, request_id: u64) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: RECEIVER_ID.to_owned(),
        namespace: NS_RECEIVER.to_owned(),
        payload_utf8: json!({
            "type": "SET_VOLUME",
            "volume": { "muted": muted },
            "requestId": request_id,
        })
        .to_string(),
    }
}

/// Parsed snapshot from a `MEDIA_STATUS` payload.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedMediaStatus {
    pub media_session_id: i64,
    pub status: CastMediaStatus,
}

/// Detects media load/playback errors (`LOAD_FAILED`, `INVALID_REQUEST`, or `MEDIA_STATUS`
/// with `idleReason: "ERROR"`) on the Cast media namespace.
pub fn parse_media_load_error(payload_utf8: &str) -> Option<String> {
    let val: Value = serde_json::from_str(payload_utf8).ok()?;
    match val.get("type")?.as_str()? {
        "LOAD_FAILED" => {
            if let Some(code) = val.get("detailedErrorCode").and_then(Value::as_i64) {
                Some(format!("Cast Device failed to load media (code {code})."))
            } else {
                Some("Cast Device failed to load media.".to_owned())
            }
        }
        "INVALID_REQUEST" => Some("Cast Device rejected the media load request.".to_owned()),
        "MEDIA_STATUS" => {
            let entry = val.get("status")?.as_array()?.first()?;
            let idle = entry.get("playerState").and_then(Value::as_str) == Some("IDLE");
            let err_reason = entry.get("idleReason").and_then(Value::as_str) == Some("ERROR");
            (idle && err_reason).then(|| "Cast Device reported a media playback error.".to_owned())
        }
        _ => None,
    }
}

/// Parses the first active entry of a `MEDIA_STATUS` JSON payload.
pub fn parse_media_status(
    payload_utf8: &str,
    last_volume: f64,
    last_muted: bool,
    last_duration: f64,
) -> Option<ParsedMediaStatus> {
    let val: Value = serde_json::from_str(payload_utf8).ok()?;
    if val.get("type")?.as_str()? != "MEDIA_STATUS" {
        return None;
    }
    let entry = val.get("status")?.as_array()?.first()?;
    let media_session_id = entry.get("mediaSessionId")?.as_i64()?;
    let state = match entry.get("playerState").and_then(Value::as_str) {
        Some("PLAYING") => CastPlaybackState::Playing,
        Some("PAUSED") => CastPlaybackState::Paused,
        Some("BUFFERING") | Some("LOADING") => CastPlaybackState::Buffering,
        _ => CastPlaybackState::Idle,
    };
    let ended = state == CastPlaybackState::Idle
        && entry.get("idleReason").and_then(Value::as_str) == Some("FINISHED");
    let time = entry
        .get("currentTime")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let duration = entry
        .get("media")
        .and_then(|m| m.get("duration"))
        .and_then(Value::as_f64)
        .filter(|d| *d > 0.0)
        .unwrap_or(last_duration);
    Some(ParsedMediaStatus {
        media_session_id,
        status: CastMediaStatus {
            loaded: state != CastPlaybackState::Idle,
            state,
            time,
            duration,
            volume: last_volume,
            muted: last_muted,
            ended,
        },
    })
}

/// Extracts `(volume_0_to_100, muted)` from a `RECEIVER_STATUS` payload, if present.
pub fn parse_receiver_volume(payload_utf8: &str) -> Option<(f64, bool)> {
    let val: Value = serde_json::from_str(payload_utf8).ok()?;
    if val.get("type")?.as_str()? != "RECEIVER_STATUS" {
        return None;
    }
    let vol = val.get("status")?.get("volume")?;
    let level = vol.get("level").and_then(Value::as_f64)?;
    let muted = vol.get("muted").and_then(Value::as_bool).unwrap_or(false);
    Some(((level * 100.0).clamp(0.0, 100.0), muted))
}
