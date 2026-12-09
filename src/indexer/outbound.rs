//! The one HTTP client for addresses an indexer gives moss: its API (caps,
//! search, the feed check) and the `.nzb` / `.torrent` links of its results.
//!
//! A bad or compromised indexer must not make moss read the local network,
//! so these fetches refuse loopback, private, link-local and other local
//! addresses. The check runs on the addresses DNS gives, inside the
//! resolver, so the address checked is the address connected to (no gap for
//! a name that answers a public address first and a local one next). An IP
//! literal in a URL never reaches the resolver and is checked before the
//! request. Redirects are followed here, one hop at a time, each checked the
//! same way.
//!
//! One exception: the host and port of the base URL the admin typed for the
//! indexer (a home Prowlarr on the LAN is normal). Download clients the admin
//! configured do not use this client at all.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;

/// The most redirects one fetch follows.
pub const MAX_REDIRECTS: usize = 10;

/// Whether moss refuses to connect to `ip` for an indexer.
///
/// IPv4: loopback, unspecified (`0.0.0.0/8`), private (RFC 1918), link-local
/// (`169.254/16` with the cloud metadata address), shared CGNAT
/// (`100.64/10`), IETF protocol assignments (`192.0.0.0/24`), benchmarking
/// (`198.18/15`), reserved `240/4` with broadcast, and multicast.
///
/// IPv6: loopback, unspecified, unique local (`fc00::/7`), link-local
/// (`fe80::/10`), old site-local (`fec0::/10`), multicast, documentation
/// (`2001:db8::/32`) and local-use NAT64 (`64:ff9b:1::/48`, whose prefix
/// length the operator picks, so it is refused whole). Forms that carry an
/// IPv4 address are judged by that address: mapped (`::ffff:a.b.c.d`),
/// translated (`::ffff:0:a.b.c.d`), compatible (`::a.b.c.d`), NAT64
/// (`64:ff9b::/96`), 6to4 (`2002::/16`) and Teredo (`2001::/32`, the
/// server and the client address).
pub fn is_refused(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_refused(v4),
        IpAddr::V6(v6) => v6_refused(v6),
    }
}

fn v4_refused(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b & 0xfe) == 18)
}

fn v6_refused(ip: Ipv6Addr) -> bool {
    let embedded = embedded_v4(ip);
    if !embedded.is_empty() {
        return embedded.into_iter().any(v4_refused);
    }
    let s = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
}

fn v4_of(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::new((high >> 8) as u8, high as u8, (low >> 8) as u8, low as u8)
}

/// The IPv4 addresses an IPv6 address stands for, when it is one of the
/// forms that reach an IPv4 host; empty otherwise.
fn embedded_v4(ip: Ipv6Addr) -> Vec<Ipv4Addr> {
    let s = ip.segments();
    let last = v4_of(s[6], s[7]);
    match s {
        // Mapped `::ffff:a.b.c.d`.
        [0, 0, 0, 0, 0, 0xffff, _, _] => vec![last],
        // Translated `::ffff:0:a.b.c.d` (SIIT).
        [0, 0, 0, 0, 0xffff, 0, _, _] => vec![last],
        // Compatible `::a.b.c.d` (deprecated); `::` and `::1` are not.
        [0, 0, 0, 0, 0, 0, hi, lo] if !(hi == 0 && lo <= 1) => vec![last],
        // NAT64, the well-known prefix (RFC 6052).
        [0x64, 0xff9b, 0, 0, 0, 0, _, _] => vec![last],
        // 6to4: `2002:aabb:ccdd::/48`.
        [0x2002, hi, lo, ..] => vec![v4_of(hi, lo)],
        // Teredo: the server in bits 32..64, the client inverted at the end.
        [0x2001, 0, hi, lo, ..] => vec![v4_of(hi, lo), v4_of(!s[6], !s[7])],
        _ => Vec::new(),
    }
}

/// The host and port of the base URL the admin typed for an indexer: the
/// one place an indexer fetch may reach on the local network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trusted {
    host: String,
    port: u16,
}

impl Trusted {
    /// The host and port of `base_url`, if it is an `http(s)` URL.
    pub fn of_base_url(base_url: &str) -> Option<Trusted> {
        let url = url::Url::parse(base_url.trim()).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        Some(Trusted {
            host: url.host_str()?.to_ascii_lowercase(),
            port: url.port_or_known_default()?,
        })
    }

    fn matches(&self, url: &url::Url) -> bool {
        url.host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
            && url.port_or_known_default() == Some(self.port)
    }
}

/// A fetch that did not get an answer.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum OutboundError {
    /// The URL is not `http` or `https` with a host.
    #[error("the link is not an http or https URL")]
    BadUrl,
    /// The address is on the local network (or another refused class) and
    /// is not the indexer's own base URL.
    #[error("the link points to a local network address ({0}), which is not allowed")]
    Refused(String),
    /// More than [`MAX_REDIRECTS`] redirects.
    #[error("too many redirects")]
    TooManyRedirects,
    /// The request failed. The text never holds the URL.
    #[error("{0}")]
    Request(String),
}

/// The resolver error for a name whose every address is refused.
#[derive(Debug, Error)]
#[error("{0} has no address that is allowed")]
struct RefusedName(String);

/// Looks up the addresses of a host name.
#[async_trait::async_trait]
pub trait Lookup: Send + Sync {
    /// The addresses of `host`.
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>>;
}

/// The system resolver.
struct SystemLookup;

#[async_trait::async_trait]
impl Lookup for SystemLookup {
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, 0))
            .await?
            .map(|a| a.ip())
            .collect())
    }
}

/// The resolver of the guarded client: it hands reqwest only the allowed
/// addresses, so reqwest connects to an address that was checked.
#[derive(Clone)]
struct GuardResolver {
    lookup: Arc<dyn Lookup>,
    /// Addresses tests treat as public (a stub server on loopback).
    #[cfg(test)]
    pretend_public: Vec<IpAddr>,
}

impl GuardResolver {
    fn refused(&self, ip: IpAddr) -> bool {
        #[cfg(test)]
        if self.pretend_public.contains(&ip) {
            return false;
        }
        is_refused(ip)
    }
}

impl reqwest::dns::Resolve for GuardResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let this = self.clone();
        Box::pin(async move {
            let host = name.as_str().to_string();
            let found = this.lookup.lookup(&host).await?;
            let allowed: Vec<SocketAddr> = found
                .into_iter()
                .filter(|ip| !this.refused(*ip))
                .map(|ip| SocketAddr::new(ip, 0))
                .collect();
            if allowed.is_empty() {
                return Err(Box::new(RefusedName(host)) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(allowed.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// The HTTP client for indexer-given addresses. Cheap to clone.
#[derive(Clone)]
pub struct Outbound {
    /// Every address but the indexer's base URL: refuses local addresses.
    /// It sends no request through an environment proxy, because a proxy
    /// would connect to the target itself, past the check.
    guarded: reqwest::Client,
    /// The base URL the admin typed: any address, as the admin chose it.
    trusted: reqwest::Client,
}

impl Default for Outbound {
    fn default() -> Self {
        Outbound::new()
    }
}

impl Outbound {
    /// The client with the system resolver. It panics when the HTTP client
    /// cannot be built (no TLS backend): moss is built at start, so the start
    /// stops rather than run without the address check.
    pub fn new() -> Outbound {
        Outbound::build(GuardResolver {
            lookup: Arc::new(SystemLookup),
            #[cfg(test)]
            pretend_public: Vec::new(),
        })
    }

    /// A client whose names resolve through `lookup`, treating the
    /// addresses in `pretend_public` as public when a name resolves to them
    /// (an IP literal in a URL is still judged as it is).
    #[cfg(test)]
    pub fn with_lookup(lookup: Arc<dyn Lookup>, pretend_public: Vec<IpAddr>) -> Outbound {
        Outbound::build(GuardResolver {
            lookup,
            pretend_public,
        })
    }

    fn build(resolver: GuardResolver) -> Outbound {
        let guarded = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(resolver))
            .build()
            // A default client would have no address check: never fall back.
            .expect("indexer outbound: cannot build the checked HTTP client (TLS setup failed)");
        let trusted = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("indexer outbound: cannot build the HTTP client (TLS setup failed)");
        Outbound { guarded, trusted }
    }

    /// GETs `url`, following up to [`MAX_REDIRECTS`] redirects, each hop
    /// checked. A redirect to a link that is not `http(s)` (a magnet link)
    /// is not followed: the redirect itself is the answer. `trusted` is the
    /// indexer's base URL, when the fetch is for a known indexer.
    pub async fn get(
        &self,
        url: &str,
        trusted: Option<&Trusted>,
        timeout: Duration,
        accept: Option<&str>,
    ) -> Result<reqwest::Response, OutboundError> {
        let mut url = url::Url::parse(url).map_err(|_| OutboundError::BadUrl)?;
        for _ in 0..=MAX_REDIRECTS {
            let response = self.hop(&url, trusted, timeout, accept).await?;
            if !response.status().is_redirection() {
                return Ok(response);
            }
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|l| url.join(l).ok());
            match next {
                Some(next) if matches!(next.scheme(), "http" | "https") => url = next,
                _ => return Ok(response),
            }
        }
        Err(OutboundError::TooManyRedirects)
    }

    async fn hop(
        &self,
        url: &url::Url,
        trusted: Option<&Trusted>,
        timeout: Duration,
        accept: Option<&str>,
    ) -> Result<reqwest::Response, OutboundError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(OutboundError::BadUrl);
        }
        let host = url.host().ok_or(OutboundError::BadUrl)?;
        let client = if trusted.is_some_and(|t| t.matches(url)) {
            &self.trusted
        } else {
            let literal = match host {
                url::Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
                url::Host::Ipv6(ip) => Some(IpAddr::V6(ip)),
                url::Host::Domain(_) => None,
            };
            if literal.is_some_and(is_refused) {
                return Err(OutboundError::Refused(host.to_string()));
            }
            &self.guarded
        };
        let mut request = client.get(url.clone()).timeout(timeout);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        request.send().await.map_err(|e| {
            if let Some(name) = refused_name(&e) {
                OutboundError::Refused(name)
            } else {
                OutboundError::Request(e.without_url().to_string())
            }
        })
    }
}

/// The host name, when `e` comes from the resolver refusing every address.
fn refused_name(e: &reqwest::Error) -> Option<String> {
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(err) = source {
        if let Some(refused) = err.downcast_ref::<RefusedName>() {
            return Some(refused.0.clone());
        }
        source = err.source();
    }
    None
}

#[cfg(test)]
#[path = "outbound_tests.rs"]
mod tests;
