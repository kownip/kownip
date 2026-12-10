//! The client address of every request. It is the socket peer, unless the peer
//! is a trusted reverse proxy: then it is the address the proxy reports in
//! `X-Forwarded-For`. One middleware resolves it once per request; handlers
//! read it with [`client_addr`].

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use http::HeaderMap;
use ipnet::IpNet;

use super::peer::peer_addr;

/// `KOWNIP_SERVER_TRUSTED_PROXIES` when it is not set: this computer, where
/// the web app's preview and dev servers run.
pub const DEFAULT_TRUSTED_PROXIES: &str = "127.0.0.0/8, ::1";

const FORWARDED_FOR: &str = "x-forwarded-for";

/// The resolved client address, in the request extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientAddr(pub IpAddr);

/// The client address of `request`, when the resolver ran and the transport
/// reported a peer.
pub fn client_addr(request: &Request) -> Option<IpAddr> {
    request.extensions().get::<ClientAddr>().map(|addr| addr.0)
}

/// The live trusted proxy list, and the last address that sent a forwarding
/// header without being on it.
pub struct TrustedProxies {
    nets: RwLock<Arc<[IpNet]>>,
    untrusted_forwarder: Mutex<Option<IpAddr>>,
    warned: AtomicBool,
}

impl TrustedProxies {
    /// Trusts the proxies in `nets`.
    pub fn new(nets: Vec<IpNet>) -> TrustedProxies {
        TrustedProxies {
            nets: RwLock::new(nets.into()),
            untrusted_forwarder: Mutex::new(None),
            warned: AtomicBool::new(false),
        }
    }

    /// Trusts the proxies in `text`, a list [`parse_list`] accepts. An
    /// invalid list trusts none.
    pub fn from_text(text: &str) -> TrustedProxies {
        TrustedProxies::new(parse_list(text).unwrap_or_default())
    }

    /// Replaces the list. A recorded untrusted forwarder that the new list
    /// trusts is forgotten.
    pub fn set(&self, nets: Vec<IpNet>) {
        let nets: Arc<[IpNet]> = nets.into();
        let mut last = self.forwarder();
        if last.is_some_and(|ip| trusted(&nets, ip)) {
            *last = None;
        }
        *self.nets.write().unwrap_or_else(|e| e.into_inner()) = nets;
    }

    /// The last address that sent `X-Forwarded-For` but is not a trusted
    /// proxy, since start or since the list last trusted it.
    pub fn untrusted_forwarder(&self) -> Option<IpAddr> {
        *self.forwarder()
    }

    /// Whether `ip` is a trusted proxy.
    pub fn trusts(&self, ip: IpAddr) -> bool {
        let nets = self.nets.read().unwrap_or_else(|e| e.into_inner());
        trusted(&nets, ip.to_canonical())
    }

    fn forwarder(&self) -> MutexGuard<'_, Option<IpAddr>> {
        self.untrusted_forwarder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The client address of a request from the socket peer `peer` with
    /// `headers`.
    pub fn resolve(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.to_canonical();
        let nets = Arc::clone(&self.nets.read().unwrap_or_else(|e| e.into_inner()));
        let mut values = headers.get_all(FORWARDED_FOR).iter().peekable();
        if !trusted(&nets, peer) {
            if values.peek().is_some() {
                let mut last = self.forwarder();
                if *last != Some(peer) {
                    *last = Some(peer);
                }
            }
            return peer;
        }
        if values.peek().is_none() {
            if !self.warned.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    proxy = %peer,
                    "request from trusted proxy {peer} without X-Forwarded-For; \
                     the proxy is taken as the client"
                );
            }
            return peer;
        }
        let hops: Vec<Option<&str>> = values
            .flat_map(|value| match value.to_str() {
                Ok(text) => text.split(',').map(Some).collect::<Vec<_>>(),
                Err(_) => vec![None],
            })
            .collect();
        let mut client = peer;
        for hop in hops.iter().rev() {
            let Some(ip) = hop.and_then(|hop| hop.trim().parse::<IpAddr>().ok()) else {
                return client;
            };
            client = ip.to_canonical();
            if !trusted(&nets, client) {
                return client;
            }
        }
        client
    }
}

fn trusted(nets: &[IpNet], ip: IpAddr) -> bool {
    nets.iter().any(|net| net.contains(&ip))
}

/// Parses a trusted proxy list: IP addresses and CIDR ranges, separated by
/// commas, spaces or new lines. Empty trusts none.
pub fn parse_list(text: &str) -> Result<Vec<IpNet>, String> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            entry
                .parse::<IpNet>()
                .map(|net| net.trunc())
                .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                .map_err(|_| format!("{entry:?} is not an IP address or a CIDR range"))
        })
        .collect()
}

/// The canonical text of a list: each entry as [`parse_list`] read it, a
/// single address without its prefix length, joined with `, `.
pub fn format_list(nets: &[IpNet]) -> String {
    nets.iter()
        .map(|net| {
            if net.prefix_len() == net.max_prefix_len() {
                net.addr().to_string()
            } else {
                net.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Puts the [`ClientAddr`] of every request with a socket peer into its
/// extensions.
pub async fn assign(
    State(proxies): State<Arc<TrustedProxies>>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some(peer) = peer_addr(&request) {
        let client = proxies.resolve(peer, request.headers());
        request.extensions_mut().insert(ClientAddr(client));
    }
    next.run(request).await
}

#[cfg(test)]
mod tests;
