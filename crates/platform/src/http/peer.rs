//! The socket peer of a request, and whether an address is loopback.
//!
//! The server is served with the peer's `ConnectInfo<SocketAddr>` in every
//! request's extensions. In-process tests insert the same extension.

use std::net::{IpAddr, SocketAddr};

use axum::extract::connect_info::ConnectInfo;
use axum::extract::Request;

/// The socket peer's address, when the transport reported one. Only the
/// client address resolver reads it; everything else uses
/// [`super::client_addr::client_addr`].
pub(super) fn peer_addr(request: &Request) -> Option<IpAddr> {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip())
}

/// Whether `ip` is loopback: every `127.0.0.0/8` address, `::1`, and an
/// IPv4-mapped IPv6 form of either.
pub fn is_loopback(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// Whether `host` (a bare host name or IP) is loopback. `localhost` counts.
pub fn host_is_loopback(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(is_loopback)
}
