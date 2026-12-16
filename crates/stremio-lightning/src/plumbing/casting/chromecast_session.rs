//! Cast v2 TLS session loop handling receiver launch, heartbeats, media load/transport commands,
//! volume/mute control, and periodic `GET_STATUS` polling.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncWrite, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::client::TlsStream;

use super::chromecast_tls::{connect_tls, read_msg, send_msg};
use super::subtitles::CastSubtitleStyle;
use super::types::{CastDevice, CastEvent, CastLoadRequest, CastPlaybackState, EventSink};
use super::{wire, wire_media};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const STATUS_POLL_INTERVAL: Duration = Duration::from_secs(1);

pub(super) enum SessionCmd {
    Load(CastLoadRequest),
    Play,
    Pause,
    Seek(f64),
    StopMedia,
    SetVolume(f64),
    SetMuted(bool),
    EditTracksInfo(Vec<i64>, Option<CastSubtitleStyle>),
    Disconnect,
}

struct SessionState {
    session_id: Option<String>,
    transport_id: Option<String>,
    media_session_id: Option<i64>,
    pending_load: Option<CastLoadRequest>,
    connected_sent: bool,
    next_req_id: u64,
    last_volume: f64,
    last_muted: bool,
    last_duration: f64,
    playing: bool,
}

impl SessionState {
    fn new() -> Self {
        Self {
            session_id: None,
            transport_id: None,
            media_session_id: None,
            pending_load: None,
            connected_sent: false,
            next_req_id: 2,
            last_volume: 100.0,
            last_muted: false,
            last_duration: 0.0,
            playing: false,
        }
    }

    fn alloc_req_id(&mut self) -> u64 {
        let id = self.next_req_id;
        self.next_req_id += 1;
        id
    }
}

pub(super) async fn run_cast_session(
    device: CastDevice,
    app_id: String,
    mut cmd_rx: mpsc::UnboundedReceiver<SessionCmd>,
    sink: Arc<Mutex<Option<EventSink>>>,
) {
    let stream = match connect_tls(&device).await {
        Ok(s) => s,
        Err(err) => {
            emit_to(&sink, CastEvent::Error(err));
            return;
        }
    };
    let (mut reader, mut writer) = tokio::io::split(stream);
    if let Err(err) = send_msg(&mut writer, &wire::connect_msg(wire::RECEIVER_ID)).await {
        emit_to(&sink, CastEvent::Error(err));
        return;
    }
    if let Err(err) = send_msg(&mut writer, &wire::launch_msg(&app_id, 1)).await {
        emit_to(&sink, CastEvent::Error(err));
        return;
    }

    let mut st = SessionState::new();
    let mut ping_tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    ping_tick.tick().await;
    let mut status_tick = tokio::time::interval(STATUS_POLL_INTERVAL);
    status_tick.tick().await;

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                if handle_cmd(cmd, &mut st, &mut writer).await {
                    break;
                }
            }
            _ = ping_tick.tick() => {
                if let Err(err) = send_msg(&mut writer, &wire::ping_msg()).await {
                    emit_to(&sink, CastEvent::Disconnected {
                        device_id: device.id.clone(),
                        reason: Some(err),
                    });
                    break;
                }
            }
            _ = status_tick.tick() => {
                if st.playing {
                    if let Some(tid) = st.transport_id.clone() {
                        let req_id = st.alloc_req_id();
                        let _ = send_msg(&mut writer, &wire_media::get_status_msg(&tid, req_id)).await;
                    }
                }
            }
            msg = read_msg(&mut reader) => {
                match msg {
                    Ok(msg) => handle_incoming(&device, &app_id, msg, &mut st, &mut writer, &sink).await,
                    Err(err) => {
                        emit_to(&sink, CastEvent::Disconnected {
                            device_id: device.id.clone(),
                            reason: Some(err),
                        });
                        break;
                    }
                }
            }
        }
    }
}

async fn handle_cmd(
    cmd: Option<SessionCmd>,
    st: &mut SessionState,
    writer: &mut WriteHalf<TlsStream<TcpStream>>,
) -> bool {
    match cmd {
        None | Some(SessionCmd::Disconnect) => {
            if let (Some(tid), Some(msid)) = (st.transport_id.clone(), st.media_session_id) {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire_media::stop_media_msg(&tid, msid, req_id)).await;
            }
            if let Some(sid) = st.session_id.clone() {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire::stop_app_msg(&sid, req_id)).await;
            }
            let _ = send_msg(writer, &wire::close_msg(wire::RECEIVER_ID)).await;
            true
        }
        Some(SessionCmd::Load(req)) => {
            if let Some(tid) = st.transport_id.clone() {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire_media::load_msg(&tid, req_id, &req)).await;
            } else {
                st.pending_load = Some(req);
            }
            false
        }
        Some(SessionCmd::Play) => {
            if let (Some(tid), Some(msid)) = (st.transport_id.clone(), st.media_session_id) {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire_media::play_msg(&tid, msid, req_id)).await;
            }
            false
        }
        Some(SessionCmd::Pause) => {
            if let (Some(tid), Some(msid)) = (st.transport_id.clone(), st.media_session_id) {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire_media::pause_msg(&tid, msid, req_id)).await;
            }
            false
        }
        Some(SessionCmd::Seek(seconds)) => {
            if let (Some(tid), Some(msid)) = (st.transport_id.clone(), st.media_session_id) {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire_media::seek_msg(&tid, msid, seconds, req_id)).await;
            }
            false
        }
        Some(SessionCmd::StopMedia) => {
            if let (Some(tid), Some(msid)) = (st.transport_id.clone(), st.media_session_id) {
                let req_id = st.alloc_req_id();
                let _ = send_msg(writer, &wire_media::stop_media_msg(&tid, msid, req_id)).await;
                st.media_session_id = None;
                st.playing = false;
            }
            false
        }
        Some(SessionCmd::SetVolume(level)) => {
            let req_id = st.alloc_req_id();
            let _ = send_msg(writer, &wire_media::set_volume_msg(level, req_id)).await;
            false
        }
        Some(SessionCmd::SetMuted(muted)) => {
            let req_id = st.alloc_req_id();
            let _ = send_msg(writer, &wire_media::set_muted_msg(muted, req_id)).await;
            false
        }
        Some(SessionCmd::EditTracksInfo(ids, style)) => {
            if let (Some(tid), Some(msid)) = (st.transport_id.clone(), st.media_session_id) {
                let req_id = st.alloc_req_id();
                let msg =
                    wire_media::edit_tracks_info_msg(&tid, msid, &ids, style.as_ref(), req_id);
                let _ = send_msg(writer, &msg).await;
            }
            false
        }
    }
}

async fn handle_incoming<W: AsyncWrite + Unpin>(
    device: &CastDevice,
    app_id: &str,
    msg: wire::CastMessage,
    st: &mut SessionState,
    writer: &mut W,
    sink: &Arc<Mutex<Option<EventSink>>>,
) {
    if msg.namespace == wire::NS_HEARTBEAT && msg.payload_utf8.contains("\"PING\"") {
        let _ = send_msg(writer, &wire::pong_msg()).await;
    } else if msg.namespace == wire::NS_RECEIVER {
        if let Some((vol, muted)) = wire_media::parse_receiver_volume(&msg.payload_utf8) {
            st.last_volume = vol;
            st.last_muted = muted;
            emit_to(sink, CastEvent::VolumeChanged { volume: vol, muted });
        }
        if let Some(app) = wire::parse_receiver_app(&msg.payload_utf8, app_id) {
            st.session_id = Some(app.session_id);
            st.transport_id = Some(app.transport_id.clone());
            if !st.connected_sent {
                st.connected_sent = true;
                let _ = send_msg(writer, &wire::connect_msg(&app.transport_id)).await;
                emit_to(
                    sink,
                    CastEvent::Connected {
                        device_id: device.id.clone(),
                    },
                );
            }
            if let Some(req) = st.pending_load.take() {
                let req_id = st.alloc_req_id();
                let _ = send_msg(
                    writer,
                    &wire_media::load_msg(&app.transport_id, req_id, &req),
                )
                .await;
            }
        }
    } else if msg.namespace == wire_media::NS_MEDIA {
        if let Some(reason) = wire_media::parse_media_load_error(&msg.payload_utf8) {
            st.media_session_id = None;
            st.playing = false;
            emit_to(sink, CastEvent::LoadFailed { reason });
        } else if let Some(parsed) = wire_media::parse_media_status(
            &msg.payload_utf8,
            st.last_volume,
            st.last_muted,
            st.last_duration,
        ) {
            st.media_session_id = Some(parsed.media_session_id);
            st.last_duration = parsed.status.duration;
            st.playing = parsed.status.state == CastPlaybackState::Playing;
            emit_to(sink, CastEvent::MediaStatus(parsed.status));
        }
    }
}

pub(super) fn emit_to(sink: &Arc<Mutex<Option<EventSink>>>, event: CastEvent) {
    if let Some(cb) = sink.lock().unwrap().clone() {
        cb(event);
    }
}
