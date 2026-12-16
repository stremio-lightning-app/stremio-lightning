//! Pure-Rust Google Cast v2 wire framing (`CastMessage` protobuf) and control JSON helpers.
//!
//! `CastMessage` has 7 fixed protobuf fields (wire spec: cast_channel.proto). Encoding and
//! decoding directly avoids pulling an external protobuf codegen step or OpenSSL-backed crate.

use serde_json::{json, Value};

pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";

pub const DEFAULT_SENDER_ID: &str = "sender-0";
pub const RECEIVER_ID: &str = "receiver-0";

/// Maximum Cast v2 frame payload size (256 KiB, matching Cast channel limits).
pub const MAX_FRAME_LEN: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastMessage {
    pub source_id: String,
    pub destination_id: String,
    pub namespace: String,
    pub payload_utf8: String,
}

/// Encodes a `CastMessage` prefixed by its 4-byte big-endian length.
pub fn encode_frame(msg: &CastMessage) -> Vec<u8> {
    let mut body = Vec::with_capacity(
        16 + msg.source_id.len()
            + msg.destination_id.len()
            + msg.namespace.len()
            + msg.payload_utf8.len(),
    );
    // field 1: protocol_version = CASTV2_1_0 (0)
    write_varint(&mut body, 1 << 3);
    write_varint(&mut body, 0);
    // field 2: source_id (string)
    write_string(&mut body, 2, &msg.source_id);
    // field 3: destination_id (string)
    write_string(&mut body, 3, &msg.destination_id);
    // field 4: namespace (string)
    write_string(&mut body, 4, &msg.namespace);
    // field 5: payload_type = STRING (0)
    write_varint(&mut body, 5 << 3);
    write_varint(&mut body, 0);
    // field 6: payload_utf8 (string)
    write_string(&mut body, 6, &msg.payload_utf8);

    let len = body.len() as u32;
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&body);
    frame
}

/// Decodes a single protobuf `CastMessage` body (without the 4-byte length prefix).
pub fn decode_body(bytes: &[u8]) -> Result<CastMessage, String> {
    let mut idx = 0;
    let mut source_id = String::new();
    let mut destination_id = String::new();
    let mut namespace = String::new();
    let mut payload_utf8 = String::new();

    while idx < bytes.len() {
        let tag = read_varint(bytes, &mut idx)?;
        let field = tag >> 3;
        let wire_type = tag & 0x07;
        match (field, wire_type) {
            (1, 0) | (5, 0) => {
                let _ = read_varint(bytes, &mut idx)?;
            }
            (2, 2) => source_id = read_string(bytes, &mut idx)?,
            (3, 2) => destination_id = read_string(bytes, &mut idx)?,
            (4, 2) => namespace = read_string(bytes, &mut idx)?,
            (6, 2) => payload_utf8 = read_string(bytes, &mut idx)?,
            (_, 0) => {
                let _ = read_varint(bytes, &mut idx)?;
            }
            (_, 2) => {
                let len = read_varint(bytes, &mut idx)? as usize;
                if idx + len > bytes.len() {
                    return Err("truncated CastMessage length-delimited field".to_owned());
                }
                idx += len;
            }
            _ => return Err(format!("unsupported CastMessage wire type {wire_type}")),
        }
    }

    Ok(CastMessage {
        source_id,
        destination_id,
        namespace,
        payload_utf8,
    })
}

pub fn connect_msg(destination_id: &str) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: destination_id.to_owned(),
        namespace: NS_CONNECTION.to_owned(),
        payload_utf8: json!({ "type": "CONNECT" }).to_string(),
    }
}

pub fn close_msg(destination_id: &str) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: destination_id.to_owned(),
        namespace: NS_CONNECTION.to_owned(),
        payload_utf8: json!({ "type": "CLOSE" }).to_string(),
    }
}

pub fn ping_msg() -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: RECEIVER_ID.to_owned(),
        namespace: NS_HEARTBEAT.to_owned(),
        payload_utf8: json!({ "type": "PING" }).to_string(),
    }
}

pub fn pong_msg() -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: RECEIVER_ID.to_owned(),
        namespace: NS_HEARTBEAT.to_owned(),
        payload_utf8: json!({ "type": "PONG" }).to_string(),
    }
}

pub fn launch_msg(app_id: &str, request_id: u64) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: RECEIVER_ID.to_owned(),
        namespace: NS_RECEIVER.to_owned(),
        payload_utf8: json!({
            "type": "LAUNCH",
            "appId": app_id,
            "requestId": request_id,
        })
        .to_string(),
    }
}

pub fn stop_app_msg(session_id: &str, request_id: u64) -> CastMessage {
    CastMessage {
        source_id: DEFAULT_SENDER_ID.to_owned(),
        destination_id: RECEIVER_ID.to_owned(),
        namespace: NS_RECEIVER.to_owned(),
        payload_utf8: json!({
            "type": "STOP",
            "sessionId": session_id,
            "requestId": request_id,
        })
        .to_string(),
    }
}

/// Active receiver application session extracted from `RECEIVER_STATUS`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverApp {
    pub app_id: String,
    pub session_id: String,
    pub transport_id: String,
}

/// Parses a `RECEIVER_STATUS` JSON payload and returns the matching running app, if any.
pub fn parse_receiver_app(payload_utf8: &str, expected_app_id: &str) -> Option<ReceiverApp> {
    let val: Value = serde_json::from_str(payload_utf8).ok()?;
    if val.get("type")?.as_str()? != "RECEIVER_STATUS" {
        return None;
    }
    let apps = val.get("status")?.get("applications")?.as_array()?;
    for app in apps {
        let app_id = app.get("appId").and_then(Value::as_str)?;
        if app_id == expected_app_id {
            let session_id = app.get("sessionId").and_then(Value::as_str)?.to_owned();
            let transport_id = app.get("transportId").and_then(Value::as_str)?.to_owned();
            return Some(ReceiverApp {
                app_id: app_id.to_owned(),
                session_id,
                transport_id,
            });
        }
    }
    None
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn write_string(out: &mut Vec<u8>, field: u64, value: &str) {
    write_varint(out, (field << 3) | 2);
    write_varint(out, value.len() as u64);
    out.extend_from_slice(value.as_bytes());
}

fn read_varint(bytes: &[u8], idx: &mut usize) -> Result<u64, String> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *bytes
            .get(*idx)
            .ok_or_else(|| "truncated CastMessage varint".to_owned())?;
        *idx += 1;
        result |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err("CastMessage varint overflow".to_owned());
        }
    }
}

fn read_string(bytes: &[u8], idx: &mut usize) -> Result<String, String> {
    let len = read_varint(bytes, idx)? as usize;
    let end = idx
        .checked_add(len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "truncated CastMessage string".to_owned())?;
    let s = std::str::from_utf8(&bytes[*idx..end])
        .map_err(|_| "invalid UTF-8 in CastMessage".to_owned())?
        .to_owned();
    *idx = end;
    Ok(s)
}
