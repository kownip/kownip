//! Proxy selection for the default HTTP transport.
//!
//! This is a port of Go's `net/http.ProxyFromEnvironment` and the
//! `golang.org/x/net/http/httpproxy` package that `net/http` vendors
//! (`transport.go:966-974`, `vendor/golang.org/x/net/http/httpproxy/proxy.go`,
//! Go 1.26). Every `http.Client` whose `Transport` field is nil (including
//! `http.DefaultClient` and `&http.Client{})` uses `http.DefaultTransport`,
//! whose `Proxy` is `ProxyFromEnvironment`; so a zero-value client reads
//! `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY`, and its lowercase spellings.
//!
//! Go caches the environment once per process: `http.envProxyOnce` runs on the
//! first lookup, so a variable set afterwards is ignored for the life of the
//! process. [`config`] has the same lifetime and timing.
//!
//! The decision is made per request URL, including each redirect hop, exactly
//! where Go's `Transport` calls its `Proxy` function.
//!
//! `httpfile` never puts a proxy URL or its userinfo in an error or a log line;
//! [`ProxyChoice`] deliberately has no `Debug` that renders the URL.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

use reqwest::Url;

/// A proxy URL Go accepted, plus the transport form reqwest can dial.
///
/// The decision fields are kept in Go's own shape: the host as written (raw
/// case, literal port including leading zeros, unicode) and the userinfo as
/// bytes. [`ProxyUrl::transport`] is `None` when Go would fail at dial time
/// (no host, a port above 65535, or a scheme with no default port and no
/// explicit one); such a value is still a non-nil proxy in Go, so it is never a
/// direct connection.
#[derive(Clone)]
pub(super) struct ProxyUrl {
    go: GoUrl,
    transport: Option<Url>,
}

impl ProxyUrl {
    fn new(go: GoUrl) -> ProxyUrl {
        let transport = build_transport(&go);
        ProxyUrl { go, transport }
    }

    pub(super) fn scheme(&self) -> &str {
        &self.go.scheme
    }

    /// Go's `URL.Hostname()`: the host with the port removed and, for an
    /// IPv6 literal, the brackets removed.
    pub(super) fn hostname_display(&self) -> String {
        String::from_utf8_lossy(go_hostname(&self.go.host)).into_owned()
    }

    /// Go's `URL.Port()`: the literal port as written, leading zeros included,
    /// or `""` when the authority has no numeric port.
    pub(super) fn port_raw_display(&self) -> String {
        String::from_utf8_lossy(go_port(&self.go.host)).into_owned()
    }

    /// `(username, password)`, both Go's decoded values; `None` when the URL
    /// had no `@`. An empty username with no password is `Some(("", None))`:
    /// Go still sends `Proxy-Authorization: Basic Og==`.
    pub(super) fn user_parts(&self) -> Option<(String, Option<String>)> {
        let user = self.go.user.as_ref()?;
        let username = String::from_utf8_lossy(&user.username).into_owned();
        let password = user
            .password
            .as_ref()
            .map(|p| String::from_utf8_lossy(p).into_owned());
        Some((username, password))
    }

    fn transport(&self) -> Option<&Url> {
        self.transport.as_ref()
    }

    /// Go's `canonicalAddr` of this proxy for the raw transport: the
    /// IDNA-mapped hostname and the port, as text.
    ///
    /// The port is kept exactly as written (leading zeros included) or replaced
    /// by the scheme's default, which is what `Transport.dialConn` dials —
    /// `canonicalAddr` never range-checks it, so the caller's `u16` parse is
    /// Go's dial-time rejection. `None` means Go's dial could not be attempted
    /// on this build's terms: no hostname at all (Go dials `:port`, the local
    /// system; refused here rather than dialled) or no port and no default for
    /// the scheme. A non-UTF-8 host, or one the IDNA lookup cannot map, is not
    /// dialable here either; `canonicalAddr` would keep the raw bytes.
    pub(super) fn dial_target(&self) -> Option<(String, String)> {
        let (hostname, raw_port) = go_split_port(&self.go.host);
        let hostname = std::str::from_utf8(hostname).ok()?;
        if hostname.is_empty() {
            return None;
        }
        let host = if hostname.is_ascii() {
            hostname.to_string()
        } else {
            idna::domain_to_ascii(hostname).ok()?
        };
        let port = if raw_port.is_empty() {
            default_port(&self.go.scheme)?.to_string()
        } else {
            std::str::from_utf8(raw_port).ok()?.to_string()
        };
        Some((host, port))
    }

    /// Go's `connectMethod.proxyAuth`: the `Proxy-Authorization` value a hop to
    /// this proxy carries — `Basic base64(user:password)`, percent-decoded, with
    /// an absent password treated as empty.
    ///
    /// `None` only when the proxy URL had no `@` at all. An entirely empty
    /// userinfo (`http://@proxy`, `http://:@proxy`) is present in Go and sends
    /// `Basic Og==`. The value is a transport credential: it belongs on the
    /// absolute-form forward request or the `CONNECT`, never on a request to
    /// the origin.
    pub(super) fn proxy_authorization(&self) -> Option<Vec<u8>> {
        let user = self.go.user.as_ref()?;
        let mut plain = user.username.clone();
        plain.push(b':');
        plain.extend_from_slice(user.password.as_deref().unwrap_or(&[]));
        let mut out = b"Basic ".to_vec();
        out.extend_from_slice(super::raw::base64(&plain).as_bytes());
        Some(out)
    }

    /// The SOCKS username/password from the proxy URL, as Go's SOCKS client
    /// reads them: `URL.User != nil` selects the username/password methods and
    /// supplies both parts, with an absent password reported as `""`.
    ///
    /// `None` means the URL had no `@` at all: Go then offers only "no
    /// authentication". An entirely empty userinfo is `Some(("", ""))`, which
    /// Go offers both methods for and then *fails* at the server's choice of
    /// username/password (`invalid username/password`), never sends as an HTTP
    /// header.
    pub(super) fn socks_credentials(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        let user = self.go.user.as_ref()?;
        Some((
            user.username.clone(),
            user.password.clone().unwrap_or_default(),
        ))
    }

    /// Go sends `Proxy-Authorization: Basic Og==` for `User("")` and
    /// `UserPassword("", "")`. Neither the URL crate's serializer nor reqwest
    /// can express an empty userinfo (the WHATWG serializer omits it when both
    /// parts are empty), so the client attaches that header itself to a custom
    /// proxy that matches only these decisions. See
    /// [`ProxyChoice::empty_userinfo_transport_url`].
    fn empty_userinfo(&self) -> bool {
        match &self.go.user {
            Some(user) => {
                user.username.is_empty() && user.password.as_ref().is_none_or(|p| p.is_empty())
            }
            None => false,
        }
    }
}

/// The decision for one request URL. `Proxy` keeps the URL parsed from the
/// environment, userinfo included; it is never rendered into an error.
pub(super) enum ProxyChoice {
    /// No proxy: connect directly.
    Direct,
    /// Use this proxy URL.
    Proxy(ProxyUrl),
    /// The request must fail before a connection is made. That covers Go's CGI
    /// error, and a non-empty value that Go parses into a URL its transport
    /// cannot dial (no host, or a non-HTTP scheme with no port). A value Go's
    /// `parseProxy` rejects outright is [`ProxyChoice::Direct`], because
    /// `config.init` ignores that error; see [`parse_proxy`].
    Refuse,
}

impl ProxyChoice {
    /// Whether Go would get past its proxy function and into a connection
    /// attempt. Deliberately false for a parsed-but-undialable proxy: Go would
    /// fail in the transport, and this build fails before sending instead.
    pub(super) fn usable_proxy(&self) -> bool {
        match self {
            ProxyChoice::Direct => true,
            ProxyChoice::Refuse => false,
            ProxyChoice::Proxy(url) => url.transport().is_some(),
        }
    }

    /// The URL to hand reqwest for a `Proxy` decision.
    pub(super) fn transport_url(&self) -> Option<Url> {
        match self {
            ProxyChoice::Proxy(url) => url.transport().cloned(),
            _ => None,
        }
    }

    /// The transport URL for a request whose proxy URL has an empty userinfo
    /// (`http://@proxy`, `http://:@proxy`). Go's `connectMethod.proxyAuth`
    /// sends `Proxy-Authorization: Basic Og==` on the hop to such a proxy —
    /// the forward request or the `CONNECT` — because the userinfo is present
    /// but empty. The URL type cannot carry empty credentials, so the client
    /// attaches that header to a custom proxy that matches only these
    /// decisions (`HttpClient::builder`); it stays a transport credential
    /// and is never written on an origin request.
    ///
    /// `None` for every other decision, including SOCKS: Go puts the empty
    /// username/password in the SOCKS handshake, not in an HTTP header.
    pub(super) fn empty_userinfo_transport_url(&self) -> Option<Url> {
        match self {
            ProxyChoice::Proxy(url)
                if url.empty_userinfo() && !matches!(url.scheme(), "socks5" | "socks5h") =>
            {
                url.transport().cloned()
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Go's net/url parser, restricted to what parseProxy and its transport read
// ---------------------------------------------------------------------------

/// The fields of Go's `*url.URL` that matter to a proxy decision. `host` is
/// `URL.Host` exactly as Go leaves it (brackets and `:port` included, raw case,
/// possibly non-UTF-8 after percent decoding).
#[derive(Clone)]
struct GoUrl {
    scheme: String,
    host: Vec<u8>,
    user: Option<GoUserinfo>,
}

#[derive(Clone)]
struct GoUserinfo {
    username: Vec<u8>,
    password: Option<Vec<u8>>,
}

/// `url.Parse` failed. `parseProxy` turns this into a direct connection when
/// both parses fail and into Go's parsed URL otherwise.
pub(super) struct UrlParseError;

/// Go's `url.Parse` for a proxy value (`viaRequest == false`).
///
/// The parts that matter are the ones whose failure changes Go's fallback: an
/// ASCII control byte anywhere, a malformed `%XX`, an invalid host byte, an
/// invalid port, an invalid userinfo, a relative reference whose first segment
/// contains `:`, and a malformed escape in the path or fragment. An *opaque*
/// reference (`scheme:rest`) is stored without validating `rest`: Go does not
/// unescape it.
fn go_url_parse(raw: &str) -> Result<GoUrl, UrlParseError> {
    if raw.bytes().any(|b| b < b' ' || b == 0x7f) {
        return Err(UrlParseError);
    }
    let (body, fragment) = match raw.split_once('#') {
        Some((body, fragment)) => (body, Some(fragment)),
        None => (raw, None),
    };
    let url = go_url_parse_body(body)?;
    if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
        unescape_bytes(fragment.as_bytes(), Mode::Fragment)?;
    }
    Ok(url)
}

fn go_url_parse_body(raw: &str) -> Result<GoUrl, UrlParseError> {
    if raw == "*" {
        return Ok(GoUrl {
            scheme: String::new(),
            host: Vec::new(),
            user: None,
        });
    }
    let (scheme, mut rest) = split_scheme(raw)?;
    let scheme = scheme.to_ascii_lowercase();
    // Parse cuts the query off before looking at the authority or the path,
    // and never validates escapes in it.
    if rest.ends_with('?') && rest.matches('?').count() == 1 {
        rest = &rest[..rest.len() - 1];
    } else if let Some(i) = rest.find('?') {
        rest = &rest[..i];
    }
    if !rest.starts_with('/') {
        if !scheme.is_empty() {
            // RFC 3986 rootless form: opaque, and not validated further.
            return Ok(GoUrl {
                scheme,
                host: Vec::new(),
                user: None,
            });
        }
        let first_segment = rest.split('/').next().unwrap_or("");
        if first_segment.contains(':') {
            return Err(UrlParseError);
        }
    }
    let mut host = Vec::new();
    let mut user = None;
    if (!scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
        let after = &rest[2..];
        let (authority, path) = match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, ""),
        };
        let (parsed_user, parsed_host) = parse_authority(&scheme, authority)?;
        user = parsed_user;
        host = parsed_host;
        rest = path;
    }
    unescape_bytes(rest.as_bytes(), Mode::Path)?;
    Ok(GoUrl { scheme, host, user })
}

/// `getScheme`: `scheme:rest`, or `("", raw)` when there is no valid scheme.
/// A leading `:` is an error.
fn split_scheme(s: &str) -> Result<(&str, &str), UrlParseError> {
    let bytes = s.as_bytes();
    for (i, &c) in bytes.iter().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                if i == 0 {
                    return Ok(("", s));
                }
            }
            b':' => {
                if i == 0 {
                    return Err(UrlParseError);
                }
                return Ok((&s[..i], &s[i + 1..]));
            }
            _ => return Ok(("", s)),
        }
    }
    Ok(("", s))
}

fn parse_authority(
    scheme: &str,
    authority: &str,
) -> Result<(Option<GoUserinfo>, Vec<u8>), UrlParseError> {
    let (userinfo, hostpart) = match authority.rfind('@') {
        Some(i) => (Some(&authority[..i]), &authority[i + 1..]),
        None => (None, authority),
    };
    let host = parse_host(scheme, hostpart)?;
    let Some(userinfo) = userinfo else {
        return Ok((None, host));
    };
    if !valid_userinfo(userinfo) {
        return Err(UrlParseError);
    }
    // `strings.Cut(userinfo, ":")`: the first colon separates the password.
    if let Some((username, password)) = userinfo.split_once(':') {
        Ok((
            Some(GoUserinfo {
                username: unescape_bytes(username.as_bytes(), Mode::UserPassword)?,
                password: Some(unescape_bytes(password.as_bytes(), Mode::UserPassword)?),
            }),
            host,
        ))
    } else {
        Ok((
            Some(GoUserinfo {
                username: unescape_bytes(userinfo.as_bytes(), Mode::UserPassword)?,
                password: None,
            }),
            host,
        ))
    }
}

fn valid_userinfo(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                '-' | '.'
                    | '_'
                    | ':'
                    | '~'
                    | '!'
                    | '$'
                    | '&'
                    | '\''
                    | '('
                    | ')'
                    | '*'
                    | '+'
                    | ','
                    | ';'
                    | '='
                    | '%'
                    | '@'
            )
    })
}

fn parse_host(scheme: &str, host: &str) -> Result<Vec<u8>, UrlParseError> {
    if let Some(open) = host.rfind('[') {
        if open > 0 {
            return Err(UrlParseError);
        }
        // RFC 3986 IP-literal, with the RFC 6874 zone extension.
        let Some(close) = host.rfind(']') else {
            return Err(UrlParseError);
        };
        let colon_port = &host[close + 1..];
        if !valid_optional_port(colon_port) {
            return Err(UrlParseError);
        }
        let colon_port = unescape_bytes(colon_port.as_bytes(), Mode::Host)?;
        let hostname = &host[1..close];
        let hostname = match hostname.find("%25") {
            Some(zone) => {
                let mut out = unescape_bytes(&hostname.as_bytes()[..zone], Mode::Host)?;
                out.extend(unescape_bytes(&hostname.as_bytes()[zone..], Mode::Zone)?);
                out
            }
            None => unescape_bytes(hostname.as_bytes(), Mode::Host)?,
        };
        // Only a valid IPv6 literal may be bracketed. Go rejects a bracketed
        // plain IPv4 address; IPv4-mapped IPv6 is an IPv6 literal.
        let literal = std::str::from_utf8(&hostname).map_err(|_| UrlParseError)?;
        validate_ip_literal(literal)?;
        let mut out = Vec::with_capacity(hostname.len() + 2 + colon_port.len());
        out.push(b'[');
        out.extend_from_slice(&hostname);
        out.push(b']');
        out.extend_from_slice(&colon_port);
        return Ok(out);
    }
    if let Some(first) = host.find(':') {
        // Go 1.26 enforces a single colon in an http/https authority
        // (GODEBUG urlstrictcolons=1 is the default for a `go 1.26` module).
        // Other schemes keep the historical last-colon split.
        let mut split = first;
        if let Some(last) = host.rfind(':') {
            if last != first && scheme != "http" && scheme != "https" {
                split = last;
            }
        }
        if !valid_optional_port(&host[split..]) {
            return Err(UrlParseError);
        }
    }
    unescape_bytes(host.as_bytes(), Mode::Host)
}

/// `netip.ParseAddr` for the bracketed-literal validation in `parseHost`.
/// A zone is allowed on IPv6 only, and a plain IPv4 address is rejected
/// because `parseHost` refuses a bracketed non-IPv6 literal.
pub(super) fn validate_ip_literal(s: &str) -> Result<(), UrlParseError> {
    let (base, zone) = match s.split_once('%') {
        Some((base, zone)) => (base, Some(zone)),
        None => (s, None),
    };
    if let Some(zone) = zone {
        if zone.is_empty() || zone.contains('%') {
            return Err(UrlParseError);
        }
    }
    match base.parse::<IpAddr>() {
        Ok(IpAddr::V6(_)) => Ok(()),
        _ => Err(UrlParseError),
    }
}

/// `validOptionalPort`: empty, or `:` followed only by ASCII digits.
fn valid_optional_port(port: &str) -> bool {
    match port.strip_prefix(':') {
        Some(digits) => digits.bytes().all(|b| b.is_ascii_digit()),
        None => port.is_empty(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Host,
    Zone,
    UserPassword,
    Path,
    Fragment,
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `url.unescape`. Percent escapes are validated in every mode; the host and
/// zone modes additionally restrict what a decoded byte may be, and every
/// *un*escaped ASCII byte in them must be a legal host byte.
pub(super) fn unescape_bytes(s: &[u8], mode: Mode) -> Result<Vec<u8>, UrlParseError> {
    let bytes = s;
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            if i + 2 >= bytes.len() {
                return Err(UrlParseError);
            }
            let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) else {
                return Err(UrlParseError);
            };
            let escape = &s[i..i + 3];
            match mode {
                Mode::Host => {
                    // Host %-encoding is only for non-ASCII bytes, except the
                    // RFC 6874 `%25` that introduces an IPv6 zone.
                    if hi < 8 && escape != b"%25" {
                        return Err(UrlParseError);
                    }
                }
                Mode::Zone => {
                    let value = hi << 4 | lo;
                    if escape != b"%25" && value != b' ' && should_escape_host(value) {
                        return Err(UrlParseError);
                    }
                }
                _ => {}
            }
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        if matches!(mode, Mode::Host | Mode::Zone) && b < 0x80 && should_escape_host(b) {
            return Err(UrlParseError);
        }
        out.push(b);
        i += 1;
    }
    Ok(out)
}

/// `shouldEscape(c, encodeHost)`: the bytes a host may contain unescaped.
fn should_escape_host(c: u8) -> bool {
    if c.is_ascii_alphanumeric() {
        return false;
    }
    !matches!(
        c,
        b'-' | b'.'
            | b'_'
            | b'~'
            | b'!'
            | b'$'
            | b'&'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b'='
            | b':'
            | b'['
            | b']'
            | b'<'
            | b'>'
            | b'"'
    )
}

/// `valid_optional_port` over raw URL bytes (the host may not be UTF-8 after a
/// percent escape).
pub(super) fn valid_optional_port_bytes(port: &[u8]) -> bool {
    match port.strip_prefix(b":") {
        Some(digits) => digits.iter().all(u8::is_ascii_digit),
        None => port.is_empty(),
    }
}

/// Go's `URL.Hostname()`/`URL.Port()` split: the port is the text after the
/// last colon only when it is `:` followed by digits (or empty).
pub(super) fn go_split_port(host: &[u8]) -> (&[u8], &[u8]) {
    let mut hostname = host;
    let mut port: &[u8] = b"";
    if let Some(colon) = host.iter().rposition(|&b| b == b':') {
        let suffix = &host[colon..];
        if valid_optional_port_bytes(suffix) {
            hostname = &host[..colon];
            port = &host[colon + 1..];
        }
    }
    if hostname.starts_with(b"[") && hostname.ends_with(b"]") && hostname.len() >= 2 {
        hostname = &hostname[1..hostname.len() - 1];
    }
    (hostname, port)
}

fn go_hostname(host: &[u8]) -> &[u8] {
    go_split_port(host).0
}

fn go_port(host: &[u8]) -> &[u8] {
    go_split_port(host).1
}

// ---------------------------------------------------------------------------
// The transport form
// ---------------------------------------------------------------------------

/// Map a parsed proxy URL onto what reqwest can dial.
///
/// Go's transport special-cases only `socks5`/`socks5h`; every other scheme is
/// treated as a plain HTTP proxy (plain TCP, absolute-form requests, `CONNECT`
/// for https targets). It also treats `socks5` exactly like `socks5h`: both
/// send the target host name to the proxy, so DNS happens there. reqwest
/// distinguishes the two (`socks5` resolves locally), so both are normalized
/// to `socks5h`; other schemes are rebuilt as an HTTP proxy with the port Go
/// would have dialled.
///
/// `None` means Go's dial would fail (or this build cannot express the dial):
/// no hostname, a port over 65535, a scheme with no default port and no
/// explicit one, or a host the URL crate rejects. Such a proxy is never
/// converted into a direct connection.
fn build_transport(proxy: &GoUrl) -> Option<Url> {
    let (hostname, raw_port) = go_split_port(&proxy.host);
    let hostname = std::str::from_utf8(hostname).ok()?;
    if hostname.is_empty() {
        return None;
    }
    let scheme = match proxy.scheme.as_str() {
        "http" => "http",
        "https" => "https",
        "socks5" | "socks5h" => "socks5h",
        _ => "http",
    };
    let port: u16 = if raw_port.is_empty() {
        default_port(&proxy.scheme)?
    } else {
        std::str::from_utf8(raw_port).ok()?.parse().ok()?
    };
    // Go's canonicalAddr applies the IDNA Lookup mapping before dialling. A
    // mapping error keeps the raw name (and the dial then fails); here the URL
    // cannot be built, which is the same transport failure.
    let dial_host = if hostname.is_ascii() {
        hostname.to_string()
    } else {
        idna::domain_to_ascii(hostname).ok()?
    };
    let mut out = String::with_capacity(dial_host.len() + 32);
    out.push_str(scheme);
    out.push_str("://");
    if let Some(user) = &proxy.user {
        out.push_str(&escape_userinfo(&user.username));
        // The colon is written even without a password. Go's `Password()`
        // returns "" when absent, so `basicAuth(username, "")` is the same
        // header either way. (For an entirely empty userinfo the WHATWG URL
        // serializer drops the credentials altogether; the client attaches
        // that one header to a custom proxy match instead, see
        // `ProxyChoice::empty_userinfo_transport_url`.)
        out.push(':');
        if let Some(password) = &user.password {
            out.push_str(&escape_userinfo(password));
        }
        out.push('@');
    }
    if dial_host.contains(':') {
        out.push('[');
        out.push_str(&dial_host);
        out.push(']');
    } else {
        out.push_str(&dial_host);
    }
    out.push(':');
    out.push_str(&port.to_string());
    out.push('/');
    Url::parse(&out).ok()
}

/// Go's `schemePort`: the default port of a proxy scheme, or `None` when the
/// scheme has none (Go then dials `host:` and the dial fails).
fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        "socks5" | "socks5h" => Some(1080),
        _ => None,
    }
}

/// `escape(s, encodeUserPassword)`: only the userinfo-safe set survives.
fn escape_userinfo(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let allowed = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.' | b'_' | b'~' | b'$' | b'&' | b'+' | b',' | b';' | b'='
            );
        if allowed {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0xf) as usize] as char);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The environment snapshot
// ---------------------------------------------------------------------------

/// The process-wide snapshot of the proxy environment, read once on first use
/// like Go's `envProxyOnce`. `HttpClient::new` installs a `Proxy::custom`
/// closure over it, so no environment is read while the client is built.
static ENV: LazyLock<ProxyConfig> = LazyLock::new(ProxyConfig::from_env);

/// The environment snapshot Go's `envProxyFunc` caches.
pub(super) fn config() -> &'static ProxyConfig {
    &ENV
}

/// A parsed snapshot of `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY` and the CGI
/// marker.
pub(super) struct ProxyConfig {
    http: Option<ProxyUrl>,
    https: Option<ProxyUrl>,
    no_proxy: NoProxy,
    /// `httpproxy.Config.CGI`: `REQUEST_METHOD` is non-empty.
    cgi: bool,
}

impl ProxyConfig {
    fn from_env() -> ProxyConfig {
        ProxyConfig::from_env_vars(&|name| std::env::var(name).ok())
    }

    /// `httpproxy.FromEnvironment`: the first non-empty of each uppercase and
    /// lowercase pair, and `CGI = os.Getenv("REQUEST_METHOD") != ""`.
    pub(super) fn from_env_vars(get: &dyn Fn(&str) -> Option<String>) -> ProxyConfig {
        let get_any = |names: &[&str]| {
            names
                .iter()
                .find_map(|n| get(n).filter(|v| !v.is_empty()))
                .unwrap_or_default()
        };
        ProxyConfig::from_parts(
            &get_any(&["HTTP_PROXY", "http_proxy"]),
            &get_any(&["HTTPS_PROXY", "https_proxy"]),
            &get_any(&["NO_PROXY", "no_proxy"]),
            get("REQUEST_METHOD").is_some_and(|v| !v.is_empty()),
        )
    }

    pub(super) fn from_parts(
        http_proxy: &str,
        https_proxy: &str,
        no_proxy: &str,
        cgi: bool,
    ) -> ProxyConfig {
        ProxyConfig {
            http: parse_proxy(http_proxy),
            https: parse_proxy(https_proxy),
            no_proxy: NoProxy::parse(no_proxy),
            cgi,
        }
    }

    /// `httpproxy.proxyForURL`. Note Go 1.26 checks the request scheme exactly:
    /// an `https` request uses `HTTPS_PROXY` only; it does not fall back to
    /// `HTTP_PROXY` even though older documentation said it did.
    pub(super) fn resolve(&self, url: &Url) -> ProxyChoice {
        let proxy = match url.scheme() {
            "https" => self.https.as_ref(),
            "http" => {
                // A proxy taken from HTTP_PROXY in a CGI environment may be
                // attacker-controlled. The refusal is an error, not a bypass.
                if self.cgi && self.http.is_some() {
                    return ProxyChoice::Refuse;
                }
                self.http.as_ref()
            }
            // `ProxyFromEnvironment` returns nil for any other scheme; the
            // client rejects the request later.
            _ => return ProxyChoice::Direct,
        };
        let Some(proxy) = proxy else {
            return ProxyChoice::Direct;
        };
        if !self.use_proxy(&canonical_addr(url)) {
            return ProxyChoice::Direct;
        }
        ProxyChoice::Proxy(proxy.clone())
    }

    /// `httpproxy.proxyForURL` from Go's own `URL.Hostname()`/`URL.Port()`
    /// bytes, for the raw HTTP/1.1 transport which never builds a
    /// `reqwest::Url`.
    ///
    /// The decision therefore sees Go's spelling throughout: raw case, a
    /// literal port such as `:080`, and a numeric-shorthand host are matched
    /// exactly as `ProxyFromEnvironment` matches them (including the
    /// case-sensitive `localhost` bypass).
    ///
    /// A non-UTF-8 host name has no `&str` form. Go's matcher compares bytes;
    /// this build cannot, so such a host takes the proxy when one is configured
    /// rather than risk bypassing a `NO_PROXY` entry the matcher cannot read.
    /// The dial then fails on both paths (Go's resolver rejects it too).
    pub(super) fn resolve_go(&self, scheme: &str, hostname: &[u8], port: &[u8]) -> ProxyChoice {
        let proxy = match scheme {
            "https" => self.https.as_ref(),
            "http" => {
                if self.cgi && self.http.is_some() {
                    return ProxyChoice::Refuse;
                }
                self.http.as_ref()
            }
            _ => return ProxyChoice::Direct,
        };
        let Some(proxy) = proxy else {
            return ProxyChoice::Direct;
        };
        let Ok(hostname) = std::str::from_utf8(hostname) else {
            return ProxyChoice::Proxy(proxy.clone());
        };
        let host = idna_ascii(hostname).unwrap_or_else(|| hostname.to_string());
        let port = if port.is_empty() {
            match scheme {
                "http" => "80".to_string(),
                "https" => "443".to_string(),
                _ => String::new(),
            }
        } else {
            String::from_utf8_lossy(port).into_owned()
        };
        if !self.use_proxy(&join_host_port(&host, &port)) {
            return ProxyChoice::Direct;
        }
        ProxyChoice::Proxy(proxy.clone())
    }

    /// `httpproxy.config.useProxy`: addr is a `canonicalAddr` with a port.
    /// `localhost` and loopback addresses always bypass the proxy, before
    /// NO_PROXY is consulted.
    fn use_proxy(&self, addr: &str) -> bool {
        if addr.is_empty() {
            return true;
        }
        let Some((host, port)) = go_split_host_port(addr) else {
            return false;
        };
        if host == "localhost" {
            return false;
        }
        let ip = GoIp::parse(&host);
        if let Some(ip) = ip {
            if ip.is_loopback() {
                return false;
            }
        }
        // Go lowercases the host before matching; it never matches the raw
        // case. (The URL parser has already lowercased DNS names here.)
        let host = host.to_lowercase();
        let matched = self.no_proxy.matchers.iter().any(|m| match m {
            Matcher::All => true,
            Matcher::Cidr(net) => ip.is_some_and(|ip| net.contains(ip)),
            Matcher::Ip {
                ip: want,
                port: want_port,
            } => {
                ip.is_some_and(|ip| ip_equal(ip, *want))
                    && (want_port.is_empty() || *want_port == port)
            }
            Matcher::Domain {
                host: want,
                port: want_port,
                match_host,
            } => {
                if ip.is_some() {
                    return false;
                }
                let suffix =
                    host.ends_with(want.as_str()) || (*match_host && host.as_str() == &want[1..]);
                suffix && (want_port.is_empty() || *want_port == port)
            }
        });
        !matched
    }
}

/// `httpproxy.parseProxy` + `config.init`.
///
/// Go's parser is more permissive than the URL crate on junk, and the shape of
/// the fallback matters:
///
/// 1. `url.Parse(proxy)`. If it fails, if its scheme is empty, or if its host
///    is empty, try `url.Parse("http://" + proxy)` and use that result if it
///    parses, *even when it has no host*.
/// 2. Otherwise use the first result, hostless/scheme-less parts included.
/// 3. If the first parse failed and the retry failed, `parseProxy` returns an
///    error, `config.init` ignores it, and the client connects **directly**.
///
/// A value that parses but cannot be dialled is a non-nil proxy in Go, so it is
/// kept as a [`ProxyChoice::Proxy`] with no transport form: the request fails
/// before sending, never with a direct connection.
fn parse_proxy(raw: &str) -> Option<ProxyUrl> {
    if raw.is_empty() {
        return None;
    }
    let first = go_url_parse(raw);
    let retry = match &first {
        Err(_) => true,
        Ok(url) => url.scheme.is_empty() || url.host.is_empty(),
    };
    if retry {
        if let Ok(url) = go_url_parse(&format!("http://{raw}")) {
            return Some(ProxyUrl::new(url));
        }
    }
    match first {
        Ok(url) => Some(ProxyUrl::new(url)),
        Err(_) => None,
    }
}

/// `canonicalAddr`: the request host (brackets stripped) and the effective
/// port, so the result is always `host:port`. Go's `idnaASCII` converts a
/// non-ASCII host with the IDNA Lookup profile; the URL crate has already done
/// that for a parsed request URL, but applying it here keeps the same fallback
/// (an IDNA error keeps the original string).
///
/// Residual: the request URL has already been parsed by the URL crate, so its
/// WHATWG normalizations (numeric IPv4 shorthands such as `127.1`, dropped
/// default ports) are visible here and not in Go. See the notes.
fn canonical_addr(url: &Url) -> String {
    let host = url
        .host_str()
        .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
        .unwrap_or_default();
    let host = idna_ascii(&host).unwrap_or(host);
    let port = url
        .port()
        .map(|p| p.to_string())
        .or_else(|| match url.scheme() {
            "http" => Some("80".to_string()),
            "https" => Some("443".to_string()),
            "socks5" => Some("1080".to_string()),
            _ => None,
        })
        .unwrap_or_default();
    join_host_port(&host, &port)
}

/// `idnaASCII`: ASCII names pass through; a non-ASCII name is mapped with the
/// IDNA lookup profile. `None` is Go's error case (keep the original).
pub(super) fn idna_ascii(s: &str) -> Option<String> {
    if s.is_ascii() {
        Some(s.to_string())
    } else {
        idna::domain_to_ascii(s).ok()
    }
}

/// `net.JoinHostPort`: an IPv6 host is bracketed, and an empty port leaves the
/// trailing colon.
fn join_host_port(host: &str, port: &str) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// `net.SplitHostPort`, including its bracket rules and its refusal to accept a
/// missing colon or unexpected brackets. The port is not validated as numeric.
fn go_split_host_port(s: &str) -> Option<(String, String)> {
    let bytes = s.as_bytes();
    let last_colon = s.rfind(':')?;
    if bytes.first() == Some(&b'[') {
        let end = s.find(']')?;
        if end + 1 == bytes.len() || end + 1 != last_colon {
            return None;
        }
        if s[1..].contains('[') || s[end + 1..].contains(']') {
            return None;
        }
        return Some((s[1..end].to_string(), s[last_colon + 1..].to_string()));
    }
    let host = &s[..last_colon];
    if host.contains(':') || s.contains('[') || s.contains(']') {
        return None;
    }
    Some((host.to_string(), s[last_colon + 1..].to_string()))
}

// ---------------------------------------------------------------------------
// Go net.IP / net.IPNet semantics
// ---------------------------------------------------------------------------

/// A Go `net.IP` as parsed by `netip.ParseAddr(...).AsSlice()`: 4 bytes for an
/// IPv4 address, 16 bytes for an IPv6 address, with an IPv4-mapped IPv6
/// address kept in its 16-byte form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GoIp {
    V4([u8; 4]),
    V6([u8; 16]),
}

impl GoIp {
    fn parse(s: &str) -> Option<GoIp> {
        if s.contains(':') {
            s.parse::<Ipv6Addr>().ok().map(|ip| GoIp::V6(ip.octets()))
        } else {
            s.parse::<Ipv4Addr>().ok().map(|ip| GoIp::V4(ip.octets()))
        }
    }

    /// `IP.To4()`: an IPv4 address, or an IPv4-mapped IPv6 address, becomes its
    /// 4-byte form.
    fn to4(self) -> Option<[u8; 4]> {
        match self {
            GoIp::V4(ip) => Some(ip),
            GoIp::V6(ip) => {
                if ip[..10] == [0; 10] && ip[10] == 0xff && ip[11] == 0xff {
                    Some([ip[12], ip[13], ip[14], ip[15]])
                } else {
                    None
                }
            }
        }
    }

    /// `IP.IsLoopback()`: `To4()[0] == 127`, else `ip == ::1`. The `To4`
    /// normalization is what makes `::ffff:127.0.0.1` loopback, as in Go.
    fn is_loopback(self) -> bool {
        match self.to4() {
            Some(ip) => ip[0] == 127,
            None => self == GoIp::V6([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
        }
    }
}

/// `net.IP.Equal`: a 4-byte IPv4 address equals its 16-byte IPv4-mapped form,
/// and two 16-byte addresses compare byte for byte.
fn ip_equal(a: GoIp, b: GoIp) -> bool {
    match (a, b) {
        (GoIp::V4(a), GoIp::V4(b)) => a == b,
        (GoIp::V6(a), GoIp::V6(b)) => a == b,
        (GoIp::V4(a), GoIp::V6(b)) | (GoIp::V6(b), GoIp::V4(a)) => {
            b[..10] == [0; 10] && b[10] == 0xff && b[11] == 0xff && b[12..] == a
        }
    }
}

// ---- NO_PROXY ----

/// `httpproxy.config.ipMatchers` and `domainMatchers`.
struct NoProxy {
    matchers: Vec<Matcher>,
}

enum Matcher {
    /// `*`: everything bypasses.
    All,
    /// `1.2.3.4/8` or `2001:db8::/32`.
    Cidr(Cidr),
    /// `1.2.3.4` or `1.2.3.4:80` (also a bracketed IPv6 with a port).
    Ip { ip: GoIp, port: String },
    /// A domain with an optional port. `host` always starts with a dot.
    Domain {
        host: String,
        port: String,
        /// The entry had no leading dot, so the bare name matches too.
        match_host: bool,
    },
}

impl NoProxy {
    /// `config.init`'s NO_PROXY loop. A malformed entry is ignored, as in Go.
    fn parse(no_proxy: &str) -> NoProxy {
        let mut matchers = Vec::new();
        for entry in no_proxy.split(',') {
            let p = entry.trim().to_lowercase();
            if p.is_empty() {
                continue;
            }
            if p == "*" {
                // Go returns immediately with both match lists set to all.
                return NoProxy {
                    matchers: vec![Matcher::All],
                };
            }
            if let Some(cidr) = parse_cidr(&p) {
                matchers.push(Matcher::Cidr(cidr));
                continue;
            }
            let (mut phost, pport) = match go_split_host_port(&p) {
                Some((host, port)) => {
                    if host.is_empty() {
                        // No host part: a malformed entry.
                        continue;
                    }
                    (host, port)
                }
                // A bracketed IPv6 *without* a port lands here, and Go treats
                // it as a domain name (net.ParseIP rejects the brackets), so
                // "[::1]" never matches as an address.
                None => (p.clone(), String::new()),
            };
            if let Some(ip) = GoIp::parse(&phost) {
                matchers.push(Matcher::Ip { ip, port: pport });
                continue;
            }
            if phost.is_empty() {
                continue;
            }
            // "*.example.com" is ".example.com"; a leading dot means
            // subdomains only, otherwise the bare name matches too.
            if let Some(stripped) = phost.strip_prefix("*.") {
                phost = format!(".{stripped}");
            }
            let match_host = if phost.starts_with('.') {
                false
            } else {
                phost = format!(".{phost}");
                true
            };
            // `config.init` maps the entry with idna.Lookup after normalizing
            // the leading dot; an IDNA error keeps the entry unchanged.
            if let Some(v) = idna_ascii(&phost) {
                phost = v;
            }
            matchers.push(Matcher::Domain {
                host: phost,
                port: pport,
                match_host,
            });
        }
        NoProxy { matchers }
    }
}

/// Go's `dtoi` for a CIDR prefix: ASCII digits only, at least one, leading
/// zeros allowed, the whole string consumed, no sign or whitespace.
fn parse_prefix(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut n: u32 = 0;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(n)
}

/// `net.ParseCIDR` for the forms NO_PROXY accepts.
fn parse_cidr(s: &str) -> Option<Cidr> {
    let (addr, plen) = s.split_once('/')?;
    let ip = GoIp::parse(addr)?;
    let prefix = parse_prefix(plen)?;
    Cidr::new(ip, prefix)
}

/// A `net.IPNet` built by `net.ParseCIDR`, with Go's length rules.
struct Cidr {
    addr: GoIp,
    prefix: u8,
}

/// How `networkNumberAndMask` views a network: a 4-byte network only matches
/// candidates with a 4-byte `To4()` form (IPv4 or IPv4-mapped); a 16-byte
/// network only matches candidates that stay 16 bytes.
enum Network {
    V4([u8; 4], [u8; 4]),
    V6([u8; 16], [u8; 16]),
}

impl Cidr {
    fn new(addr: GoIp, prefix: u32) -> Option<Cidr> {
        let bits = match addr {
            GoIp::V4(_) => 32,
            GoIp::V6(_) => 128,
        };
        if prefix > bits {
            return None;
        }
        Some(Cidr {
            addr,
            prefix: prefix as u8,
        })
    }

    /// `networkNumberAndMask`: an IPv4-mapped network is reduced to its 4-byte
    /// form with the corresponding low bytes of the mask, but only when the
    /// *masked* network is still IPv4-mapped. `::/0`, `::ffff:0:0/90` and
    /// `::ffff:0:0/95` therefore stay 16-byte networks and do not contain IPv4
    /// addresses.
    fn network(&self) -> Network {
        match self.addr {
            GoIp::V4(addr) => {
                let mask = mask_bytes::<4>(self.prefix);
                let mut net = [0u8; 4];
                for i in 0..4 {
                    net[i] = addr[i] & mask[i];
                }
                Network::V4(net, mask)
            }
            GoIp::V6(addr) => {
                let mask = mask_bytes::<16>(self.prefix);
                let mut net = [0u8; 16];
                for i in 0..16 {
                    net[i] = addr[i] & mask[i];
                }
                if let Some(v4) = GoIp::V6(net).to4() {
                    let mut mask4 = [0u8; 4];
                    mask4.copy_from_slice(&mask[12..]);
                    let mut net4 = [0u8; 4];
                    for i in 0..4 {
                        net4[i] = v4[i] & mask4[i];
                    }
                    Network::V4(net4, mask4)
                } else {
                    Network::V6(net, mask)
                }
            }
        }
    }

    /// `IPNet.Contains`: `To4()` is applied to the candidate first, then the
    /// byte lengths must agree before the masked comparison.
    fn contains(&self, ip: GoIp) -> bool {
        match (self.network(), ip.to4()) {
            (Network::V4(net, mask), Some(candidate)) => {
                (0..4).all(|i| net[i] & mask[i] == candidate[i] & mask[i])
            }
            (Network::V4(..), None) => false,
            (Network::V6(net, mask), None) => {
                let GoIp::V6(candidate) = ip else {
                    return false;
                };
                (0..16).all(|i| net[i] & mask[i] == candidate[i] & mask[i])
            }
            (Network::V6(..), Some(_)) => false,
        }
    }
}

/// `net.CIDRMask` as bytes.
fn mask_bytes<const N: usize>(prefix: u8) -> [u8; N] {
    let mut mask = [0u8; N];
    for (i, byte) in mask.iter_mut().enumerate() {
        let remaining = prefix as i32 - (i as i32 * 8);
        *byte = if remaining >= 8 {
            0xff
        } else if remaining <= 0 {
            0x00
        } else {
            0xff << (8 - remaining)
        };
    }
    mask
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod proxy_tests;
