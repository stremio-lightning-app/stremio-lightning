//! TLS transport and length-prefixed frame I/O for Google Cast v2 over `tokio-rustls`.

use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use super::wire::{self, CastMessage, MAX_FRAME_LEN};
use super::CastDevice;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) async fn connect_tls(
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

pub(super) async fn send_msg<W: AsyncWriteExt + Unpin>(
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

pub(super) async fn read_msg<R: AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<CastMessage, String> {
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
