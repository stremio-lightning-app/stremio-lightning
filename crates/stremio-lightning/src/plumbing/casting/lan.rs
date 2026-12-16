//! Rewrites loopback `stream-server` URLs to a LAN IP reachable by the target Cast Device.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

use serde_json::Value;
use url::Url;

const NETWORK_INFO_TIMEOUT: Duration = Duration::from_millis(800);

/// Returns `true` when `host` is a loopback or wildcard address that a Cast Device cannot reach.
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim_matches(|c| c == '[' || c == ']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match trimmed.parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback() || ip.is_unspecified(),
        Err(_) => false,
    }
}

/// Pure URL rewrite helper: replaces loopback HTTP/HTTPS hosts with `lan_ip`, leaving external
/// or already-LAN URLs unchanged.
pub fn rewrite_stream_url_with(stream_url: &str, lan_ip: Option<IpAddr>) -> String {
    let Ok(mut parsed) = Url::parse(stream_url) else {
        return stream_url.to_owned();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return stream_url.to_owned();
    }
    let Some(host) = parsed.host_str() else {
        return stream_url.to_owned();
    };
    if !is_loopback_host(host) {
        return stream_url.to_owned();
    }
    let Some(ip) = lan_ip.filter(|ip| !ip.is_loopback() && !ip.is_unspecified()) else {
        return stream_url.to_owned();
    };
    let host_str = match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    if parsed.set_host(Some(&host_str)).is_ok() {
        parsed.to_string()
    } else {
        stream_url.to_owned()
    }
}

/// Asks the OS routing table which local interface IP routes toward `target` (sends no packets).
pub fn detect_routing_ip(target: IpAddr) -> Option<IpAddr> {
    let bind_addr = match target {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0),
    };
    let sock = UdpSocket::bind(bind_addr).ok()?;
    sock.connect(SocketAddr::new(target, 8009)).ok()?;
    let local = sock.local_addr().ok()?.ip();
    (!local.is_loopback() && !local.is_unspecified()).then_some(local)
}

/// Parses `stream-server`'s `GET /network-info` JSON (`{"availableInterfaces": [...]}`).
pub fn parse_network_info_ip(body: &str) -> Option<IpAddr> {
    let val: Value = serde_json::from_str(body).ok()?;
    let list = val.get("availableInterfaces")?.as_array()?;
    let mut ipv6_fallback = None;
    for entry in list {
        let Some(raw) = entry.as_str() else { continue };
        let Ok(ip) = raw.parse::<IpAddr>() else {
            continue;
        };
        if ip.is_loopback() || ip.is_unspecified() {
            continue;
        }
        match ip {
            IpAddr::V4(v4) if !v4.is_link_local() => return Some(IpAddr::V4(v4)),
            IpAddr::V6(_) if ipv6_fallback.is_none() => ipv6_fallback = Some(ip),
            _ => {}
        }
    }
    ipv6_fallback
}

/// Queries the local `stream-server`'s `/network-info` endpoint over plain HTTP/1.1.
pub fn fetch_network_info_ip(stream_url: &str) -> Option<IpAddr> {
    let parsed = Url::parse(stream_url).ok()?;
    let port = parsed.port_or_known_default()?;
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream = TcpStream::connect_timeout(&addr, NETWORK_INFO_TIMEOUT).ok()?;
    let _ = stream.set_read_timeout(Some(NETWORK_INFO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(NETWORK_INFO_TIMEOUT));
    let req = format!(
        "GET /network-info HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = stream.take(16 * 1024).read_to_end(&mut buf);
    let raw = std::str::from_utf8(&buf).ok()?;
    let body = raw.split_once("\r\n\r\n")?.1;
    parse_network_info_ip(body)
}

/// Rewrites loopback `stream-server` URLs to the routing interface IP toward `device_host`,
/// falling back to `/network-info`, while passing already-reachable URLs through unchanged.
pub fn resolve_cast_url(stream_url: &str, device_host: IpAddr) -> String {
    let Ok(parsed) = Url::parse(stream_url) else {
        return stream_url.to_owned();
    };
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.host_str().is_some_and(is_loopback_host)
    {
        return stream_url.to_owned();
    }
    let lan_ip = detect_routing_ip(device_host).or_else(|| fetch_network_info_ip(stream_url));
    rewrite_stream_url_with(stream_url, lan_ip)
}
