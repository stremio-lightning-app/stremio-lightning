//! Pure-Rust Chromecast backend: on-demand mDNS discovery (`_googlecast._tcp.local.`) and
//! Google Cast v2 TLS connection management over `tokio-rustls`.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;

use super::wire::{self, CastMessage, MAX_FRAME_LEN};
use super::{CastBackend, CastDevice, CastEvent, CastProtocol, EventSink};

const MDNS_SERVICE_TYPE: &str = "_googlecast._tcp.local.";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

struct DiscoveryHandle {
    daemon: ServiceDaemon,
    task: JoinHandle<()>,
}

struct SessionHandle {
    device_id: String,
    cmd_tx: mpsc::UnboundedSender<SessionCmd>,
    task: JoinHandle<()>,
}

enum SessionCmd {
    Disconnect,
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
        if let Some(sink) = self.sink.lock().unwrap().clone() {
            sink(event);
        }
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
}

impl Drop for ChromecastBackend {
    fn drop(&mut self) {
        self.stop_discovery();
        let _ = self.disconnect();
    }
}

fn emit_to(sink: &Arc<Mutex<Option<EventSink>>>, event: CastEvent) {
    if let Some(cb) = sink.lock().unwrap().clone() {
        cb(event);
    }
}

fn device_from_mdns(info: &mdns_sd::ServiceInfo) -> Option<CastDevice> {
    let host = info
        .get_addresses_v4()
        .into_iter()
        .next()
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

async fn run_cast_session(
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

    let mut session_id: Option<String> = None;
    let mut connected_sent = false;
    let mut ping_tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    ping_tick.tick().await;

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                if matches!(cmd, None | Some(SessionCmd::Disconnect)) {
                    if let Some(sid) = session_id.as_deref() {
                        let _ = send_msg(&mut writer, &wire::stop_app_msg(sid, 2)).await;
                    }
                    let _ = send_msg(&mut writer, &wire::close_msg(wire::RECEIVER_ID)).await;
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
            msg = read_msg(&mut reader) => {
                match msg {
                    Ok(msg) => {
                        if msg.namespace == wire::NS_HEARTBEAT && msg.payload_utf8.contains("\"PING\"") {
                            let _ = send_msg(&mut writer, &wire::pong_msg()).await;
                        } else if msg.namespace == wire::NS_RECEIVER {
                            if let Some(app) = wire::parse_receiver_app(&msg.payload_utf8, &app_id) {
                                session_id = Some(app.session_id);
                                if !connected_sent {
                                    connected_sent = true;
                                    let _ = send_msg(&mut writer, &wire::connect_msg(&app.transport_id)).await;
                                    emit_to(&sink, CastEvent::Connected { device_id: device.id.clone() });
                                }
                            }
                        }
                    }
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

async fn connect_tls(
    device: &CastDevice,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
    let tcp = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((device.host, device.port)),
    )
    .await
    .map_err(|_| format!("Timed out connecting to {}", device.name))?
    .map_err(|e| format!("Could not connect to {}: {e}", device.name))?;
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS config failed: {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(ChromecastCertVerifier))
            .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    let server_name = ServerName::IpAddress(device.host.into());
    tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| format!("TLS handshake timed out for {}", device.name))?
        .map_err(|e| format!("TLS handshake failed for {}: {e}", device.name))
}

async fn send_msg<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    msg: &CastMessage,
) -> Result<(), String> {
    let frame = wire::encode_frame(msg);
    writer
        .write_all(&frame)
        .await
        .map_err(|e| format!("Cast write failed: {e}"))?;
    writer
        .flush()
        .await
        .map_err(|e| format!("Cast flush failed: {e}"))
}

async fn read_msg<R: AsyncReadExt + Unpin>(reader: &mut R) -> Result<CastMessage, String> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("Cast connection closed: {e}"))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(format!("Invalid Cast frame size: {len}"));
    }
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|e| format!("Cast read failed: {e}"))?;
    wire::decode_body(&body)
}

/// Chromecasts present device-signed TLS certificates on LAN port 8009 without a public CA chain.
#[derive(Debug)]
struct ChromecastCertVerifier;

impl ServerCertVerifier for ChromecastCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
