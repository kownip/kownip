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
//! One exception: the origin of the base URL the admin typed for the
//! indexer, when that base is on the local network (a home Prowlarr on the
//! LAN is normal); see [`Trusted`]. Download clients the admin configured do
//! not use this client at all.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;

/// The most redirects one fetch follows.
pub const MAX_REDIRECTS: usize = 10;

/// How long deciding whether a base URL is local waits for DNS.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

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

/// The origin (scheme, host and port) of the base URL the admin typed for an
/// indexer, and whether that base is on the local network.
///
/// Only a local base is an exception to the address rule: it was local when
/// the admin saved or tested the indexer (an IP literal that is local, or a
/// name that resolved only to local addresses), so the admin chose a local
/// server. A base with a public name always goes through the checked
/// client: if its name later points to a local address, the fetch is
/// refused until the admin saves or tests the indexer again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trusted {
    scheme: String,
    host: String,
    port: u16,
    local: bool,
}

impl Trusted {
    /// The origin of `base_url`, if it is an `http(s)` URL; `local` is what
    /// the last save or test found ([`Outbound::base_is_local`]).
    pub fn of_base_url(base_url: &str, local: bool) -> Option<Trusted> {
        let url = url::Url::parse(base_url.trim()).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        Some(Trusted {
            scheme: url.scheme().to_string(),
            host: url.host_str()?.to_ascii_lowercase(),
            port: url.port_or_known_default()?,
            local,
        })
    }

    fn same_host(&self, url: &url::Url) -> bool {
        url.host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
    }

    /// Whether `url` is on this origin and the origin is a local base.
    fn admits(&self, url: &url::Url) -> bool {
        self.local
            && url.scheme() == self.scheme
            && self.same_host(url)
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
    /// is not the indexer's own local base URL.
    #[error("the link points to a local network address ({0}), which is not allowed")]
    Refused(String),
    /// The indexer's base URL has a name that was public when the indexer
    /// was saved or tested and now points to a local address.
    #[error(
        "the indexer's address {0} now points to the local network; \
         save or test the indexer again to allow a local server"
    )]
    BaseNowLocal(String),
    /// A redirect from `https` to `http`, off the local base.
    #[error("a redirect from https to plain http, which is not allowed")]
    Downgrade,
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

/// The resolver of both clients. With `filter`, it hands reqwest only the
/// allowed addresses, so reqwest connects to an address that was checked.
#[derive(Clone)]
struct GuardResolver {
    lookup: Arc<dyn Lookup>,
    filter: bool,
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
                .filter(|ip| !this.filter || !this.refused(*ip))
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
    /// Every address but a local base URL: refuses local addresses. It
    /// sends no request through an environment proxy, because a proxy would
    /// connect to the target itself, past the check.
    guarded: reqwest::Client,
    /// A local base URL the admin typed: any address, as the admin chose it.
    trusted: reqwest::Client,
    resolver: GuardResolver,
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
            filter: true,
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
            filter: true,
            pretend_public,
        })
    }

    fn build(resolver: GuardResolver) -> Outbound {
        let guarded = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(resolver.clone()))
            .build()
            // A default client would have no address check: never fall back.
            .expect("indexer outbound: cannot build the checked HTTP client (TLS setup failed)");
        let plain = GuardResolver {
            filter: false,
            ..resolver.clone()
        };
        let trusted = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(plain))
            .build()
            .expect("indexer outbound: cannot build the HTTP client (TLS setup failed)");
        Outbound {
            guarded,
            trusted,
            resolver,
        }
    }

    /// Whether `base_url` is on the local network: an IP literal that is
    /// refused by the address rule, or a name whose every address is. A name
    /// that resolves to any public address is not. `None` when the name does
    /// not resolve (in [`LOOKUP_TIMEOUT`]): undecided, so treated as public.
    /// Decided when an indexer is saved or tested, and stored.
    pub async fn base_is_local(&self, base_url: &str) -> Option<bool> {
        let url = url::Url::parse(base_url.trim()).ok()?;
        match url.host()? {
            url::Host::Ipv4(ip) => Some(is_refused(IpAddr::V4(ip))),
            url::Host::Ipv6(ip) => Some(is_refused(IpAddr::V6(ip))),
            url::Host::Domain(name) => {
                let found = tokio::time::timeout(LOOKUP_TIMEOUT, self.resolver.lookup.lookup(name))
                    .await
                    .ok()?
                    .ok()?;
                if found.is_empty() {
                    return None;
                }
                Some(found.iter().all(|ip| self.resolver.refused(*ip)))
            }
        }
    }

    /// GETs `url`, following up to [`MAX_REDIRECTS`] redirects, each hop
    /// checked, all within `timeout` (reading the body with [`read_body`]
    /// included). A redirect to a link that is not `http(s)` (a magnet link)
    /// is not followed: the redirect itself is the answer. `trusted` is the
    /// indexer's base URL, when the fetch is for a known indexer: a hop uses
    /// the unchecked client only when it and every hop before it are on a
    /// local base.
    pub async fn get(
        &self,
        url: &str,
        trusted: Option<&Trusted>,
        timeout: Duration,
        accept: Option<&str>,
    ) -> Result<reqwest::Response, OutboundError> {
        let mut url = url::Url::parse(url).map_err(|_| OutboundError::BadUrl)?;
        // One deadline for the whole chain, the body read included (the
        // last hop's request timeout covers its body): ten slow hops must
        // not take ten times as long.
        let deadline = tokio::time::Instant::now() + timeout;
        // The local base is trusted only while every hop so far was on it: a
        // public hop must not lead into it.
        let mut on_base = true;
        for _ in 0..=MAX_REDIRECTS {
            let base = trusted.filter(|t| on_base && t.admits(&url));
            on_base = base.is_some();
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Err(OutboundError::Request("timed out".into()));
            }
            let response = self
                .hop(&url, trusted, base.is_some(), left, accept)
                .await?;
            if !response.status().is_redirection() {
                return Ok(response);
            }
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|l| url.join(l).ok());
            match next {
                Some(next) if matches!(next.scheme(), "http" | "https") => {
                    // An https link must not drop to plain http, where the
                    // answer can be changed on the way; the local base the
                    // admin typed as http is the one exception (and the rule
                    // above still decides which client that hop uses).
                    let to_base = trusted.is_some_and(|t| t.admits(&next));
                    if is_downgrade(&url, &next, to_base) {
                        return Err(OutboundError::Downgrade);
                    }
                    url = next;
                }
                _ => return Ok(response),
            }
        }
        Err(OutboundError::TooManyRedirects)
    }

    async fn hop(
        &self,
        url: &url::Url,
        trusted: Option<&Trusted>,
        on_base: bool,
        timeout: Duration,
        accept: Option<&str>,
    ) -> Result<reqwest::Response, OutboundError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(OutboundError::BadUrl);
        }
        let host = url.host().ok_or(OutboundError::BadUrl)?;
        // A refusal on the host of a base that was public when saved.
        let refused = |name: String| match trusted {
            Some(t) if !t.local && t.same_host(url) => OutboundError::BaseNowLocal(name),
            _ => OutboundError::Refused(name),
        };
        let client = if on_base {
            &self.trusted
        } else {
            let literal = match host {
                url::Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
                url::Host::Ipv6(ip) => Some(IpAddr::V6(ip)),
                url::Host::Domain(_) => None,
            };
            if literal.is_some_and(is_refused) {
                return Err(refused(host.to_string()));
            }
            &self.guarded
        };
        let mut request = client.get(url.clone()).timeout(timeout);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        request.send().await.map_err(|e| {
            if let Some(name) = refused_name(&e) {
                refused(name)
            } else {
                OutboundError::Request(e.without_url().to_string())
            }
        })
    }
}

/// A body that could not be read.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum BodyError {
    /// The body is longer than the limit.
    #[error("the answer is larger than the limit")]
    TooLarge,
    /// The read failed or timed out. The text never holds the URL.
    #[error("{0}")]
    Read(String),
}

/// Reads `response`'s body, stopping as soon as it passes `max` bytes: a
/// body without `Content-Length` (chunked, or endless) is never buffered
/// past the limit.
pub async fn read_body(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, BodyError> {
    if response
        .content_length()
        .is_some_and(|len| len > max as u64)
    {
        return Err(BodyError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| BodyError::Read(e.without_url().to_string()))?
    {
        if body.len() + chunk.len() > max {
            return Err(BodyError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Whether a redirect from `from` to `to` drops from `https` to `http`
/// to somewhere other than the local base (`to_base`: `to` is on it).
fn is_downgrade(from: &url::Url, to: &url::Url, to_base: bool) -> bool {
    from.scheme() == "https" && to.scheme() == "http" && !to_base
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
