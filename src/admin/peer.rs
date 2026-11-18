//! Which address a request came from, and whether it is loopback. Port of
//! Go's `peerLoopback` in `internal/admin/settings/http.go` and
//! `internal/admin/fs/http.go`.
//!
//! The server is served with `into_make_service_with_connect_info::<SocketAddr>`,
//! which puts the peer's address in every request's extensions. In-process
//! tests insert the same extension.

use std::net::{IpAddr, SocketAddr};

use axum::extract::connect_info::ConnectInfo;
use axum::extract::Request;

/// The peer's address, when the transport reported one.
pub fn peer_addr(request: &Request) -> Option<SocketAddr> {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0)
}

/// Whether `addr` is a loopback peer. Go's `net.IP.IsLoopback` counts every
/// `127.0.0.0/8` address, `::1`, and an IPv4-mapped IPv6 form of either.
///
/// A request with no peer information is not loopback: Go's `httptest` default
/// remote address is `192.0.2.1`, and a real connection always has an address.
pub fn is_loopback(addr: Option<SocketAddr>) -> bool {
    let Some(addr) = addr else {
        return false;
    };
    match addr.ip() {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.is_loopback(),
            None => v6.is_loopback(),
        },
    }
}

/// Whether the request came from a loopback peer.
pub fn request_is_loopback(request: &Request) -> bool {
    is_loopback(peer_addr(request))
}

/// Whether `host` (a bare host name or IP, as Go's `net.SplitHostPort` leaves
/// it) is loopback. `localhost` counts.
pub fn host_is_loopback(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(ip) => is_loopback(Some(SocketAddr::new(ip, 0))),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_loopback_addresses() {
        let addr = |text: &str| Some(text.parse::<SocketAddr>().unwrap());
        assert!(is_loopback(addr("127.0.0.1:5555")));
        assert!(is_loopback(addr("127.2.3.4:1")));
        assert!(is_loopback(addr("[::1]:5555")));
        assert!(is_loopback(addr("[::ffff:127.0.0.1]:5555")));
        assert!(!is_loopback(addr("203.0.113.9:1234")));
        assert!(!is_loopback(addr("[2001:db8::1]:80")));
        assert!(!is_loopback(None));
    }

    #[test]
    fn localhost_names_the_loopback() {
        assert!(host_is_loopback("localhost"));
        assert!(host_is_loopback("127.0.0.1"));
        assert!(host_is_loopback("::1"));
        assert!(!host_is_loopback("example.com"));
    }
}
