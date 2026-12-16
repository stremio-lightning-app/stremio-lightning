//! HTTP/1.1 `stream-server` `/hlsv2/probe` + `/probe` client and reachability seam.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use url::Url;

use super::transcode::{parse_probe_json, ProbeInfo};

const PROBE_TIMEOUT: Duration = Duration::from_millis(2500);
const REACHABILITY_TIMEOUT: Duration = Duration::from_millis(800);
const MAX_PROBE_BODY_BYTES: usize = 256 * 1024;

/// Outcome of querying `stream-server` for stream probe metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    Probed(ProbeInfo),
    ServerOffline(String),
    Unavailable,
}

/// Testing seam for `stream-server` `/probe` queries and reachability checks.
pub trait StreamProber: Send + Sync + 'static {
    fn probe(&self, server_base_url: &str, media_url: &str) -> ProbeOutcome;
    fn is_server_reachable(&self, server_base_url: &str) -> bool;
}

/// Production HTTP/1.0 prober talking directly to `stream-server`.
#[derive(Default)]
pub struct HttpStreamProber;

impl StreamProber for HttpStreamProber {
    fn probe(&self, server_base_url: &str, media_url: &str) -> ProbeOutcome {
        match http_get_probe(server_base_url, "/hlsv2/probe", media_url) {
            HttpProbeResp::Ok(body) => parse_probe_json(&body)
                .map(ProbeOutcome::Probed)
                .unwrap_or(ProbeOutcome::Unavailable),
            HttpProbeResp::NotFound => match http_get_probe(server_base_url, "/probe", media_url) {
                HttpProbeResp::Ok(body) => parse_probe_json(&body)
                    .map(ProbeOutcome::Probed)
                    .unwrap_or(ProbeOutcome::Unavailable),
                HttpProbeResp::Offline(err) => ProbeOutcome::ServerOffline(err),
                HttpProbeResp::NotFound | HttpProbeResp::OtherError => ProbeOutcome::Unavailable,
            },
            HttpProbeResp::Offline(err) => ProbeOutcome::ServerOffline(err),
            HttpProbeResp::OtherError => ProbeOutcome::Unavailable,
        }
    }

    fn is_server_reachable(&self, server_base_url: &str) -> bool {
        let Some(addr) = resolve_socket_addr(server_base_url) else {
            return false;
        };
        TcpStream::connect_timeout(&addr, REACHABILITY_TIMEOUT).is_ok()
    }
}

enum HttpProbeResp {
    Ok(String),
    NotFound,
    Offline(String),
    OtherError,
}

fn resolve_socket_addr(server_base_url: &str) -> Option<SocketAddr> {
    let parsed = Url::parse(server_base_url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    (host, port).to_socket_addrs().ok()?.next()
}

fn http_get_probe(server_base_url: &str, path: &str, media_url: &str) -> HttpProbeResp {
    let Ok(mut url) = Url::parse(server_base_url) else {
        return HttpProbeResp::OtherError;
    };
    url.set_path(path);
    url.set_query(None);
    url.query_pairs_mut().append_pair("mediaURL", media_url);
    let Some(host) = url.host_str() else {
        return HttpProbeResp::OtherError;
    };
    let Some(port) = url.port_or_known_default() else {
        return HttpProbeResp::OtherError;
    };
    let Some(addr) = (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
    else {
        return HttpProbeResp::Offline("unable to resolve stream-server address".to_owned());
    };
    let mut stream = match TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) {
        Ok(s) => s,
        Err(err) => return HttpProbeResp::Offline(err.to_string()),
    };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    let target = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let req = format!("GET {target} HTTP/1.0\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    if let Err(err) = stream.write_all(req.as_bytes()) {
        return HttpProbeResp::Offline(err.to_string());
    }
    let mut buf = Vec::new();
    let _ = stream
        .take(MAX_PROBE_BODY_BYTES as u64)
        .read_to_end(&mut buf);
    let Ok(raw) = std::str::from_utf8(&buf) else {
        return HttpProbeResp::OtherError;
    };
    let Some((head, body)) = raw.split_once("\r\n\r\n") else {
        return HttpProbeResp::OtherError;
    };
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    match status {
        200 => HttpProbeResp::Ok(body.to_owned()),
        404 => HttpProbeResp::NotFound,
        _ => HttpProbeResp::OtherError,
    }
}
