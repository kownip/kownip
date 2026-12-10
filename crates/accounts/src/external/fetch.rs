//! The HTTP client for one sign-in provider: discovery, keys, token and
//! userinfo requests. Only admins choose issuers, but a provider's discovery
//! names the other addresses, so the client keeps the indexer rule of
//! `platform::http::address` (M-N2): the local network only on the host the admin
//! typed.
//!
//! - The issuer's own host may be on the home network (private, loopback,
//!   CGNAT): Pocket ID at `https://auth.home.example.com` on `192.168.1.10`
//!   is normal. Every other host must be public.
//! - Link-local (with the cloud metadata address), multicast, unspecified and
//!   reserved addresses are never reached.
//! - Plain http only with the provider's switch, only to the issuer's own
//!   host, and only when that host is on the home network.
//!
//! The address check runs inside the resolver, on the addresses reqwest then
//! connects to (no gap for a name that answers a public address first and a
//! local one next); an IP literal is checked before the request. Redirects
//! are not followed, bodies are capped while reading, and no answer body is
//! ever shown back: a failure is one of a few classes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use moss_platform::http::address::{embedded_v4, is_refused, Lookup, SystemLookup};

/// The largest answer read from a provider.
pub const MAX_BODY: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a provider could not be used. [`FetchError::class`] is the text the
/// API and the provider status show; nothing a provider sent is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// No answer in time.
    #[error("timeout")]
    Timeout,
    /// The name did not resolve.
    #[error("dns")]
    Dns,
    /// The TLS handshake or the certificate check failed.
    #[error("tls")]
    Tls,
    /// The connection was refused or broke.
    #[error("connect")]
    Connect,
    /// The address is one moss may not reach for this provider.
    #[error("refused_address")]
    RefusedAddress,
    /// Plain http where it is not allowed.
    #[error("insecure_http")]
    InsecureHttp,
    /// The provider answered with an unexpected status.
    #[error("http_status {0}")]
    HttpStatus(u16),
    /// The answer is larger than [`MAX_BODY`].
    #[error("too_large")]
    TooLarge,
    /// The answer is not the JSON expected.
    #[error("not_json")]
    NotJson,
    /// Discovery names another issuer than the one configured.
    #[error("issuer_mismatch")]
    IssuerMismatch,
    /// The key set holds no key that can check a signature.
    #[error("no_signing_keys")]
    NoSigningKeys,
    /// A URL is not an absolute http(s) URL with a host.
    #[error("bad_url")]
    BadUrl,
}

impl FetchError {
    /// The class text: `timeout`, `http_status 502`, ...
    pub fn class(self) -> String {
        self.to_string()
    }
}

/// The scheme, host and port of the issuer the admin typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    fn of(url: &url::Url) -> Option<Origin> {
        Some(Origin {
            scheme: url.scheme().to_string(),
            host: url.host_str()?.to_ascii_lowercase(),
            port: url.port_or_known_default()?,
        })
    }

    fn same_host(&self, url: &url::Url) -> bool {
        url.host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
            && url.port_or_known_default() == Some(self.port)
    }
}

/// Addresses moss never reaches for a provider, the issuer's host included.
pub fn never(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_never(v4),
        IpAddr::V6(v6) => {
            // An IPv6 form that reaches an IPv4 host (mapped, SIIT, NAT64,
            // 6to4, Teredo) is judged by the IPv4 hosts it reaches.
            let embedded = embedded_v4(v6);
            if !embedded.is_empty() {
                return embedded.into_iter().any(v4_never);
            }
            v6_never(v6)
        }
    }
}

fn v4_never(ip: Ipv4Addr) -> bool {
    let [a, ..] = ip.octets();
    ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() || a == 0 || a >= 240
}

fn v6_never(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    ip.is_unspecified() || ip.is_multicast() || (s[0] & 0xffc0) == 0xfe80
}

/// Whether `ip` is on the home network: refused for indexers, yet not
/// [`never`].
pub fn home_network(ip: IpAddr) -> bool {
    is_refused(ip) && !never(ip)
}

/// Which addresses a resolver hands on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// https: the issuer's host anything but [`never`], other hosts public.
    Secure,
    /// Plain http: only the issuer's host, only on the home network.
    Plain,
}

/// The resolver error for a name whose every address is refused.
#[derive(Debug, thiserror::Error)]
#[error("{0} has no address that is allowed")]
struct RefusedName(String);

/// The resolver error for a name that did not resolve.
#[derive(Debug, thiserror::Error)]
#[error("{0} did not resolve")]
struct NoAddress(String);

#[derive(Clone)]
struct GuardResolver {
    lookup: Arc<dyn Lookup>,
    issuer_host: String,
    mode: Mode,
}

impl GuardResolver {
    fn allowed(&self, host: &str, ip: IpAddr) -> bool {
        let issuer = host.eq_ignore_ascii_case(&self.issuer_host);
        match (self.mode, issuer) {
            (Mode::Secure, true) => !never(ip),
            (Mode::Secure, false) => !is_refused(ip),
            (Mode::Plain, true) => home_network(ip),
            (Mode::Plain, false) => false,
        }
    }
}

impl reqwest::dns::Resolve for GuardResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let this = self.clone();
        Box::pin(async move {
            let host = name.as_str().to_string();
            let found = match this.lookup.lookup(&host).await {
                Ok(found) if !found.is_empty() => found,
                _ => {
                    return Err(
                        Box::new(NoAddress(host)) as Box<dyn std::error::Error + Send + Sync>
                    )
                }
            };
            let allowed: Vec<SocketAddr> = found
                .into_iter()
                .filter(|ip| this.allowed(&host, *ip))
                .map(|ip| SocketAddr::new(ip, 0))
                .collect();
            if allowed.is_empty() {
                return Err(Box::new(RefusedName(host)) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(allowed.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A CA certificate field that does not parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the CA certificate is not PEM certificates")]
pub struct BadCaCert;

/// The certificates in `pem`; at least one.
pub fn parse_ca_cert(pem: &str) -> Result<Vec<reqwest::Certificate>, BadCaCert> {
    if !pem.contains("-----BEGIN CERTIFICATE-----") {
        return Err(BadCaCert);
    }
    match reqwest::Certificate::from_pem_bundle(pem.as_bytes()) {
        Ok(certs) if !certs.is_empty() => Ok(certs),
        _ => Err(BadCaCert),
    }
}

/// The HTTP client of one provider. Cheap to clone.
#[derive(Clone)]
pub struct ProviderClient {
    issuer: Origin,
    allow_http: bool,
    secure: reqwest::Client,
    plain: reqwest::Client,
}

impl std::fmt::Debug for ProviderClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderClient")
            .field("issuer", &self.issuer)
            .field("allow_http", &self.allow_http)
            .finish()
    }
}

impl ProviderClient {
    /// The client for the issuer `issuer`, trusting the CA certificates in
    /// `ca_cert` beside the usual roots.
    pub fn new(
        issuer: &str,
        allow_http: bool,
        ca_cert: Option<&str>,
    ) -> Result<ProviderClient, FetchError> {
        ProviderClient::with_lookup(issuer, allow_http, ca_cert, Arc::new(SystemLookup))
    }

    /// [`ProviderClient::new`] with names resolved through `lookup`.
    pub fn with_lookup(
        issuer: &str,
        allow_http: bool,
        ca_cert: Option<&str>,
        lookup: Arc<dyn Lookup>,
    ) -> Result<ProviderClient, FetchError> {
        ProviderClient::build(issuer, allow_http, ca_cert, lookup, REQUEST_TIMEOUT)
    }

    /// [`ProviderClient::with_lookup`] with a shorter request timeout.
    #[cfg(test)]
    pub(crate) fn with_timeout(
        issuer: &str,
        allow_http: bool,
        ca_cert: Option<&str>,
        lookup: Arc<dyn Lookup>,
        timeout: Duration,
    ) -> Result<ProviderClient, FetchError> {
        ProviderClient::build(issuer, allow_http, ca_cert, lookup, timeout)
    }

    fn build(
        issuer: &str,
        allow_http: bool,
        ca_cert: Option<&str>,
        lookup: Arc<dyn Lookup>,
        timeout: Duration,
    ) -> Result<ProviderClient, FetchError> {
        let url = url::Url::parse(issuer).map_err(|_| FetchError::BadUrl)?;
        let origin = Origin::of(&url).ok_or(FetchError::BadUrl)?;
        let certs = match ca_cert {
            Some(pem) => parse_ca_cert(pem).map_err(|_| FetchError::Tls)?,
            None => Vec::new(),
        };
        let build = |mode: Mode| {
            let resolver = GuardResolver {
                lookup: Arc::clone(&lookup),
                issuer_host: origin.host.clone(),
                mode,
            };
            let mut builder = reqwest::Client::builder()
                .user_agent(moss_platform::USER_AGENT)
                .redirect(reqwest::redirect::Policy::none())
                // A proxy would connect to the target itself, past the check.
                .no_proxy()
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(timeout)
                .dns_resolver(Arc::new(resolver));
            for cert in &certs {
                builder = builder.add_root_certificate(cert.clone());
            }
            // Without a TLS backend there is no safe client: refuse.
            builder.build().map_err(|_| FetchError::Tls)
        };
        Ok(ProviderClient {
            secure: build(Mode::Secure)?,
            plain: build(Mode::Plain)?,
            issuer: origin,
            allow_http,
        })
    }

    /// Checks `url` against the rules before any request: scheme, the http
    /// switch, and an IP literal's class.
    fn check(&self, url: &url::Url) -> Result<Mode, FetchError> {
        let on_issuer = self.issuer.same_host(url);
        let mode = match url.scheme() {
            "https" => Mode::Secure,
            "http" if self.allow_http && on_issuer => Mode::Plain,
            "http" => return Err(FetchError::InsecureHttp),
            _ => return Err(FetchError::BadUrl),
        };
        let literal = match url.host().ok_or(FetchError::BadUrl)? {
            url::Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
            url::Host::Ipv6(ip) => Some(IpAddr::V6(ip)),
            url::Host::Domain(_) => None,
        };
        if let Some(ip) = literal {
            let ok = match (mode, on_issuer) {
                (Mode::Secure, true) => !never(ip),
                (Mode::Secure, false) => !is_refused(ip),
                (Mode::Plain, _) => home_network(ip),
            };
            if !ok {
                return Err(FetchError::RefusedAddress);
            }
        }
        Ok(mode)
    }

    /// Sends `request` and reads the answer, at most [`MAX_BODY`] bytes. A
    /// redirect is an answer like any other (its status), never followed.
    pub async fn send(
        &self,
        request: http::Request<Vec<u8>>,
    ) -> Result<http::Response<Vec<u8>>, FetchError> {
        let (parts, body) = request.into_parts();
        let url = url::Url::parse(&parts.uri.to_string()).map_err(|_| FetchError::BadUrl)?;
        let client = match self.check(&url)? {
            Mode::Secure => &self.secure,
            Mode::Plain => &self.plain,
        };
        let mut builder = client.request(parts.method, url).body(body);
        for (name, value) in &parts.headers {
            builder = builder.header(name, value);
        }
        let mut response = builder.send().await.map_err(|e| classify(&e))?;
        let status = response.status();
        let headers = response.headers().clone();
        if response
            .content_length()
            .is_some_and(|len| len > MAX_BODY as u64)
        {
            return Err(FetchError::TooLarge);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| classify(&e))? {
            if bytes.len() + chunk.len() > MAX_BODY {
                return Err(FetchError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut out = http::Response::new(bytes);
        *out.status_mut() = status;
        *out.headers_mut() = headers;
        Ok(out)
    }
}

/// The class of a failed request.
fn classify(e: &reqwest::Error) -> FetchError {
    if e.is_timeout() {
        return FetchError::Timeout;
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(err) = source {
        if err.is::<RefusedName>() {
            return FetchError::RefusedAddress;
        }
        if err.is::<NoAddress>() {
            return FetchError::Dns;
        }
        if err.is::<rustls::Error>() {
            return FetchError::Tls;
        }
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::TimedOut {
                return FetchError::Timeout;
            }
            // The TLS stream wraps rustls's error in an io::Error, and the
            // connector wraps that in another; io::Error::source skips the
            // value it wraps, so walk the wrapped values here.
            let mut inner = io.get_ref();
            while let Some(err) = inner {
                if err.is::<rustls::Error>() {
                    return FetchError::Tls;
                }
                inner = err
                    .downcast_ref::<std::io::Error>()
                    .and_then(std::io::Error::get_ref);
            }
        }
        source = err.source();
    }
    FetchError::Connect
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
