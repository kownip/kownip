//! Go's `net/url` for redirect `Location` values and the request URL.
//!
//! `net/http.Client.do` resolves a redirect with `req.URL.Parse(loc)`, which is
//! `url.Parse` followed by `URL.ResolveReference`: RFC 3986, not WHATWG. The
//! WHATWG URL parser behind `reqwest::Url` differs in ways that matter for
//! security. In particular `Url::join("/\\127.0.0.1:9000/path")` treats the
//! backslash as a slash and produces a *different host*, while Go keeps it as a
//! path byte (`/%5C127.0.0.1:9000/path`, same host). This module parses and
//! resolves a `Location` with Go's rules, then converts the result to a
//! `reqwest::Url` only after proving that the URL crate did not change the
//! scheme, host, port or request target. Anything that cannot be represented
//! exactly is refused rather than silently sent somewhere else.
//!
//! The parser is byte-oriented because a `Location` header is bytes, not UTF-8
//! (`0x80..=0xff` are legal obs-text and Go keeps them in the path, escaping
//! them to `%XX` when it builds the request target).

use std::net::IpAddr;

use reqwest::Url;

use super::proxy::{go_split_port, idna_ascii, unescape_bytes, valid_optional_port_bytes, Mode};

/// A parse or representation failure. The text is diagnostics only: the
/// caller maps every failure onto Go's redacted transport error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GoUrlError(pub(super) &'static str);

/// The fields of Go's `*url.URL` that decide where a request goes and what a
/// `Referer` says. Every string is bytes, as in Go: only `scheme` is
/// constrained to ASCII (Go lowercases it in `parse`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct GoUrl {
    scheme: String,
    opaque: Vec<u8>,
    user: Option<GoUserinfo>,
    host: Vec<u8>,
    path: Vec<u8>,
    raw_path: Vec<u8>,
    force_query: bool,
    raw_query: Vec<u8>,
    fragment: Vec<u8>,
    raw_fragment: Vec<u8>,
    omit_host: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GoUserinfo {
    username: Vec<u8>,
    password: Option<Vec<u8>>,
}

impl GoUrl {
    pub(super) fn scheme(&self) -> &str {
        &self.scheme
    }

    /// `URL.Host` exactly as Go leaves it, brackets and `:port` included.
    pub(super) fn host_bytes(&self) -> &[u8] {
        &self.host
    }

    /// `URL.Hostname()`.
    pub(super) fn hostname(&self) -> &[u8] {
        go_split_port(&self.host).0
    }

    /// `URL.Port()`, without the leading colon.
    pub(super) fn port_bytes(&self) -> &[u8] {
        go_split_port(&self.host).1
    }

    pub(super) fn without_user(&self) -> GoUrl {
        let mut u = self.clone();
        u.user = None;
        u
    }

    /// `removeEmptyPort` from `http.NewRequest`: the initial request URL loses
    /// a trailing empty port (`http://h:/x` -> `http://h/x`). A redirect
    /// `Location` keeps it, because `Client.do` builds the next request without
    /// re-running `NewRequest`.
    pub(super) fn remove_empty_port(&mut self) {
        let colon = self.host.iter().rposition(|&b| b == b':');
        let bracket = self.host.iter().rposition(|&b| b == b']');
        if colon > bracket && self.host.last() == Some(&b':') {
            self.host.pop();
        }
    }

    /// `User.Username()` and `Password()`, decoded. `Some` when the URL had a
    /// userinfo, including an entirely empty one (`http://@host/`).
    pub(super) fn user_credentials(&self) -> Option<(&[u8], Option<&[u8]>)> {
        self.user
            .as_ref()
            .map(|user| (user.username.as_slice(), user.password.as_deref()))
    }

    /// `URL.String()`. Non-ASCII path/fragment/host/userinfo bytes are
    /// percent-escaped, so the result is UTF-8 except for an unvalidated
    /// `RawQuery` (Go never escapes the query).
    pub(super) fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.scheme.is_empty() {
            out.extend_from_slice(self.scheme.as_bytes());
            out.push(b':');
        }
        if !self.opaque.is_empty() {
            out.extend_from_slice(&self.opaque);
        } else {
            if !self.scheme.is_empty() || !self.host.is_empty() || self.user.is_some() {
                if self.omit_host && self.host.is_empty() && self.user.is_none() {
                    // Go omits an empty authority for `scheme:/path`.
                } else {
                    if !self.host.is_empty() || !self.path.is_empty() || self.user.is_some() {
                        out.extend_from_slice(b"//");
                    }
                    if let Some(user) = &self.user {
                        out.extend(escape_bytes(&user.username, Mode::UserPassword));
                        if let Some(password) = &user.password {
                            out.push(b':');
                            out.extend(escape_bytes(password, Mode::UserPassword));
                        }
                        out.push(b'@');
                    }
                    if !self.host.is_empty() {
                        out.extend(escape_bytes(&self.host, Mode::Host));
                    }
                }
            }
            let path = self.escaped_path();
            if !path.is_empty() && path[0] != b'/' && !self.host.is_empty() {
                out.push(b'/');
            }
            if out.is_empty() {
                // A leading segment containing ':' would read as a scheme.
                let segment = path.split(|&b| b == b'/').next().unwrap_or(&[]);
                if segment.contains(&b':') {
                    out.extend_from_slice(b"./");
                }
            }
            out.extend_from_slice(&path);
        }
        if self.force_query || !self.raw_query.is_empty() {
            out.push(b'?');
            out.extend_from_slice(&self.raw_query);
        }
        if !self.fragment.is_empty() {
            out.push(b'#');
            out.extend_from_slice(&self.escaped_fragment());
        }
        out
    }

    /// `URL.RequestURI()`: the path-and-query a client puts on the request
    /// line. A fragment is never sent.
    pub(super) fn request_target(&self) -> Vec<u8> {
        let mut out = if !self.opaque.is_empty() {
            let mut opaque = self.opaque.clone();
            if opaque.starts_with(b"//") {
                let mut with_scheme = self.scheme.as_bytes().to_vec();
                with_scheme.push(b':');
                with_scheme.extend(opaque);
                opaque = with_scheme;
            }
            opaque
        } else {
            let path = self.escaped_path();
            if path.is_empty() {
                b"/".to_vec()
            } else {
                path
            }
        };
        if self.force_query || !self.raw_query.is_empty() {
            out.push(b'?');
            out.extend_from_slice(&self.raw_query);
        }
        out
    }

    fn escaped_path(&self) -> Vec<u8> {
        if !self.raw_path.is_empty()
            && valid_encoded(&self.raw_path, Mode::Path)
            && unescape_bytes(&self.raw_path, Mode::Path).is_ok_and(|p| p == self.path)
        {
            return self.raw_path.clone();
        }
        if self.path == b"*" {
            return b"*".to_vec();
        }
        escape_bytes(&self.path, Mode::Path)
    }

    fn escaped_fragment(&self) -> Vec<u8> {
        if !self.raw_fragment.is_empty()
            && valid_encoded(&self.raw_fragment, Mode::Fragment)
            && unescape_bytes(&self.raw_fragment, Mode::Fragment).is_ok_and(|f| f == self.fragment)
        {
            return self.raw_fragment.clone();
        }
        escape_bytes(&self.fragment, Mode::Fragment)
    }

    fn set_path(&mut self, raw: &[u8]) -> Result<(), GoUrlError> {
        let path = unescape_bytes(raw, Mode::Path).map_err(|_| GoUrlError("path escape"))?;
        if escape_bytes(&path, Mode::Path) == raw {
            self.raw_path.clear();
        } else {
            self.raw_path = raw.to_vec();
        }
        self.path = path;
        Ok(())
    }

    fn set_fragment(&mut self, raw: &[u8]) -> Result<(), GoUrlError> {
        let fragment =
            unescape_bytes(raw, Mode::Fragment).map_err(|_| GoUrlError("fragment escape"))?;
        if escape_bytes(&fragment, Mode::Fragment) == raw {
            self.raw_fragment.clear();
        } else {
            self.raw_fragment = raw.to_vec();
        }
        self.fragment = fragment;
        Ok(())
    }
}

/// `url.Parse`, over bytes.
pub(super) fn parse(raw: &[u8]) -> Result<GoUrl, GoUrlError> {
    if raw.iter().any(|&b| b < b' ' || b == 0x7f) {
        return Err(GoUrlError("control character"));
    }
    let (body, fragment) = match raw.iter().position(|&b| b == b'#') {
        Some(i) => (&raw[..i], Some(&raw[i + 1..])),
        None => (raw, None),
    };
    let mut url = parse_body(body)?;
    if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
        url.set_fragment(fragment)?;
    }
    Ok(url)
}

fn parse_body(raw: &[u8]) -> Result<GoUrl, GoUrlError> {
    let mut url = GoUrl::default();
    if raw == b"*" {
        url.path = b"*".to_vec();
        return Ok(url);
    }
    let (scheme, mut rest) = get_scheme(raw)?;
    // getScheme only accepts ASCII, so this is lossless.
    url.scheme = String::from_utf8_lossy(scheme)
        .into_owned()
        .to_ascii_lowercase();

    if rest.ends_with(b"?") && rest.iter().filter(|&&b| b == b'?').count() == 1 {
        url.force_query = true;
        rest = &rest[..rest.len() - 1];
    } else if let Some(i) = rest.iter().position(|&b| b == b'?') {
        url.raw_query = rest[i + 1..].to_vec();
        rest = &rest[..i];
    }

    if !rest.starts_with(b"/") {
        if !url.scheme.is_empty() {
            // Rootless with a scheme is opaque, and Go does not unescape it.
            url.opaque = rest.to_vec();
            return Ok(url);
        }
        let first_segment = rest.split(|&b| b == b'/').next().unwrap_or(&[]);
        if first_segment.contains(&b':') {
            return Err(GoUrlError("colon in first path segment"));
        }
    }

    if (!url.scheme.is_empty() || !rest.starts_with(b"///")) && rest.starts_with(b"//") {
        let after = &rest[2..];
        let (authority, path) = match after.iter().position(|&b| b == b'/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, &b""[..]),
        };
        let (user, host) = parse_authority(&url.scheme, authority)?;
        url.user = user;
        url.host = host;
        rest = path;
    } else if !url.scheme.is_empty() && rest.starts_with(b"/") {
        url.omit_host = true;
    }

    url.set_path(rest)?;
    Ok(url)
}

/// `getScheme`: `scheme:rest`, or `("", raw)` when there is no valid scheme.
fn get_scheme(s: &[u8]) -> Result<(&[u8], &[u8]), GoUrlError> {
    for (i, &c) in s.iter().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                if i == 0 {
                    return Ok((&[], s));
                }
            }
            b':' => {
                if i == 0 {
                    return Err(GoUrlError("missing protocol scheme"));
                }
                return Ok((&s[..i], &s[i + 1..]));
            }
            _ => return Ok((&[], s)),
        }
    }
    Ok((&[], s))
}

fn parse_authority(
    scheme: &str,
    authority: &[u8],
) -> Result<(Option<GoUserinfo>, Vec<u8>), GoUrlError> {
    let at = authority.iter().rposition(|&b| b == b'@');
    let host_part = match at {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    let host = parse_host(scheme, host_part)?;
    let Some(at) = at else {
        return Ok((None, host));
    };
    let userinfo = &authority[..at];
    if !valid_userinfo(userinfo) {
        return Err(GoUrlError("invalid userinfo"));
    }
    if let Some(colon) = userinfo.iter().position(|&b| b == b':') {
        Ok((
            Some(GoUserinfo {
                username: unescape_bytes(&userinfo[..colon], Mode::UserPassword)
                    .map_err(|_| GoUrlError("userinfo escape"))?,
                password: Some(
                    unescape_bytes(&userinfo[colon + 1..], Mode::UserPassword)
                        .map_err(|_| GoUrlError("userinfo escape"))?,
                ),
            }),
            host,
        ))
    } else {
        Ok((
            Some(GoUserinfo {
                username: unescape_bytes(userinfo, Mode::UserPassword)
                    .map_err(|_| GoUrlError("userinfo escape"))?,
                password: None,
            }),
            host,
        ))
    }
}

fn valid_userinfo(s: &[u8]) -> bool {
    s.iter().all(|&c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                b'-' | b'.'
                    | b'_'
                    | b':'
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
                    | b'%'
                    | b'@'
            )
    })
}

fn parse_host(scheme: &str, host: &[u8]) -> Result<Vec<u8>, GoUrlError> {
    if let Some(open) = host.iter().rposition(|&b| b == b'[') {
        if open > 0 {
            return Err(GoUrlError("invalid IP-literal"));
        }
        let Some(close) = host.iter().rposition(|&b| b == b']') else {
            return Err(GoUrlError("missing ']' in host"));
        };
        let colon_port = &host[close + 1..];
        if !valid_optional_port_bytes(colon_port) {
            return Err(GoUrlError("invalid port after host"));
        }
        let colon_port =
            unescape_bytes(colon_port, Mode::Host).map_err(|_| GoUrlError("host escape"))?;
        let hostname = &host[1..close];
        let unescaped_hostname = match find_subslice(hostname, b"%25") {
            Some(zone) => {
                let mut out = unescape_bytes(&hostname[..zone], Mode::Host)
                    .map_err(|_| GoUrlError("host escape"))?;
                out.extend(
                    unescape_bytes(&hostname[zone..], Mode::Zone)
                        .map_err(|_| GoUrlError("zone escape"))?,
                );
                out
            }
            None => unescape_bytes(hostname, Mode::Host).map_err(|_| GoUrlError("host escape"))?,
        };
        let literal =
            std::str::from_utf8(&unescaped_hostname).map_err(|_| GoUrlError("invalid host"))?;
        super::proxy::validate_ip_literal(literal).map_err(|_| GoUrlError("invalid IP-literal"))?;
        let mut out = Vec::with_capacity(unescaped_hostname.len() + 2 + colon_port.len());
        out.push(b'[');
        out.extend_from_slice(&unescaped_hostname);
        out.push(b']');
        out.extend_from_slice(&colon_port);
        return Ok(out);
    }
    if let Some(first) = host.iter().position(|&b| b == b':') {
        let last = host.iter().rposition(|&b| b == b':').expect("a colon");
        let mut split = first;
        if last != first && scheme != "http" && scheme != "https" {
            split = last;
        }
        if !valid_optional_port_bytes(&host[split..]) {
            return Err(GoUrlError("invalid port after host"));
        }
    }
    unescape_bytes(host, Mode::Host).map_err(|_| GoUrlError("host escape"))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// `URL.ResolveReference`.
pub(super) fn resolve_reference(base: &GoUrl, reference: &GoUrl) -> Result<GoUrl, GoUrlError> {
    let mut url = reference.clone();
    if reference.scheme.is_empty() {
        url.scheme = base.scheme.clone();
    }
    if !reference.scheme.is_empty() || !reference.host.is_empty() || reference.user.is_some() {
        // The "absoluteURI" or "net_path" cases.
        let path = resolve_path(&reference.escaped_path(), &[]);
        url.set_path(&path)?;
        return Ok(url);
    }
    if !reference.opaque.is_empty() {
        url.user = None;
        url.host.clear();
        url.path.clear();
        return Ok(url);
    }
    if reference.path.is_empty() && !reference.force_query && reference.raw_query.is_empty() {
        url.raw_query = base.raw_query.clone();
        if reference.fragment.is_empty() {
            url.fragment = base.fragment.clone();
            url.raw_fragment = base.raw_fragment.clone();
        }
    }
    if reference.path.is_empty() && !base.opaque.is_empty() {
        url.opaque = base.opaque.clone();
        url.user = None;
        url.host.clear();
        url.path.clear();
        return Ok(url);
    }
    url.host = base.host.clone();
    url.user = base.user.clone();
    let path = resolve_path(&base.escaped_path(), &reference.escaped_path());
    url.set_path(&path)?;
    Ok(url)
}

/// `resolvePath`, including Go's exact treatment of `.`/`..` and of a trailing
/// dot segment. It works on the *escaped* path, so `%2e` is not a dot segment
/// to Go (the WHATWG parser disagrees; such a URL is refused later).
fn resolve_path(base: &[u8], reference: &[u8]) -> Vec<u8> {
    let full: Vec<u8> = if reference.is_empty() {
        base.to_vec()
    } else if reference[0] != b'/' {
        let mut out = match base.iter().rposition(|&b| b == b'/') {
            Some(i) => base[..=i].to_vec(),
            None => Vec::new(),
        };
        out.extend_from_slice(reference);
        out
    } else {
        reference.to_vec()
    };
    if full.is_empty() {
        return Vec::new();
    }

    let mut out: Vec<u8> = vec![b'/'];
    let mut first = true;
    let mut remaining: &[u8] = &full;
    let mut elem: &[u8] = b"";
    let mut found = true;
    while found {
        match remaining.iter().position(|&b| b == b'/') {
            Some(i) => {
                elem = &remaining[..i];
                remaining = &remaining[i + 1..];
            }
            None => {
                elem = remaining;
                remaining = &[];
                found = false;
            }
        }
        if elem == b"." {
            first = false;
            continue;
        }
        if elem == b".." {
            let index = out[1..].iter().rposition(|&b| b == b'/');
            match index {
                None => {
                    out.truncate(1);
                    first = true;
                }
                Some(i) => out.truncate(1 + i),
            }
        } else {
            if !first {
                out.push(b'/');
            }
            out.extend_from_slice(elem);
            first = false;
        }
    }
    if elem == b"." || elem == b".." {
        out.push(b'/');
    }
    if out.len() > 1 && out[1] == b'/' {
        out.remove(0);
    }
    out
}

/// `encodePath`, `encodeFragment`, `encodeHost`, `encodeZone` and
/// `encodeUserPassword` from `net/url`'s `shouldEscape`.
pub(super) fn should_escape(c: u8, mode: Mode) -> bool {
    if c.is_ascii_alphanumeric() {
        return false;
    }
    if matches!(mode, Mode::Host | Mode::Zone)
        && matches!(
            c,
            b'!' | b'$'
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
    {
        return false;
    }
    match c {
        b'-' | b'_' | b'.' | b'~' => return false,
        b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'?' | b'@' => {
            return match mode {
                Mode::Path => c == b'?',
                Mode::UserPassword => matches!(c, b'@' | b'/' | b'?' | b':'),
                Mode::Host | Mode::Zone => true,
                Mode::Fragment => false,
            };
        }
        _ => {}
    }
    !(mode == Mode::Fragment && matches!(c, b'!' | b'(' | b')' | b'*'))
}

fn escape_bytes(s: &[u8], mode: Mode) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = Vec::with_capacity(s.len());
    for &c in s {
        if should_escape(c, mode) {
            out.push(b'%');
            out.push(HEX[(c >> 4) as usize]);
            out.push(HEX[(c & 15) as usize]);
        } else {
            out.push(c);
        }
    }
    out
}

/// `validEncoded`: a RawPath/RawFragment hint that Go would accept as an
/// encoding of the decoded value. Percent escapes themselves are only checked
/// by the following `unescape`.
fn valid_encoded(s: &[u8], mode: Mode) -> bool {
    s.iter().all(|&c| {
        matches!(
            c,
            b'!' | b'$'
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
                | b'@'
                | b'['
                | b']'
                | b'%'
        ) || !should_escape(c, mode)
    })
}

/// Convert a Go URL to the URL type `reqwest` sends, or refuse.
///
/// The conversion is only accepted when the URL crate did not change the
/// scheme, the dialled host, the port, the path or the query. WHATWG
/// normalizations that would change any of them (encoded dot segments,
/// numeric-shorthand IPv4, a literal space in the query, a non-ASCII host, an
/// opaque URL) are refused. This is the security boundary: a redirect may never
/// reach a host Go would not have dialled.
pub(super) fn request_url(url: &GoUrl) -> Result<Url, GoUrlError> {
    if url.scheme != "http" && url.scheme != "https" {
        return Err(GoUrlError("scheme"));
    }
    if !url.opaque.is_empty() {
        return Err(GoUrlError("opaque URL"));
    }
    if url.host.is_empty() {
        return Err(GoUrlError("no host"));
    }
    let bytes = url.to_bytes();
    let text = std::str::from_utf8(&bytes).map_err(|_| GoUrlError("non-UTF-8 query"))?;
    let parsed = Url::parse(text).map_err(|_| GoUrlError("WHATWG parse"))?;
    check_authority(url, &parsed)?;
    check_target(url, &parsed)?;
    Ok(parsed)
}

fn check_authority(url: &GoUrl, parsed: &Url) -> Result<(), GoUrlError> {
    let hostname = std::str::from_utf8(url.hostname()).map_err(|_| GoUrlError("host encoding"))?;
    let parsed_host = parsed.host_str().ok_or(GoUrlError("host"))?;
    match (hostname.parse::<IpAddr>(), parsed_host.parse::<IpAddr>()) {
        (Ok(go), Ok(reqwest)) if go == reqwest => {}
        (Err(_), Err(_)) => {
            let go = idna_ascii(hostname).ok_or(GoUrlError("IDNA"))?;
            if !go.eq_ignore_ascii_case(parsed_host) {
                return Err(GoUrlError("host changed"));
            }
        }
        // A numeric form the URL crate rewrote (`127.1`, `0x7f.0.0.1`,
        // `010.0.0.1`) is exactly the case that must not slip through.
        _ => return Err(GoUrlError("host changed")),
    }

    let default_port = match url.scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return Err(GoUrlError("scheme")),
    };
    let parsed_port = parsed.port_or_known_default().ok_or(GoUrlError("port"))?;
    let port = url.port_bytes();
    if port.is_empty() {
        if parsed_port != default_port {
            return Err(GoUrlError("port changed"));
        }
    } else {
        let digits = std::str::from_utf8(port).map_err(|_| GoUrlError("port encoding"))?;
        let port: u32 = digits.parse().map_err(|_| GoUrlError("port"))?;
        if port > u16::MAX as u32 || parsed_port != port as u16 {
            return Err(GoUrlError("port changed"));
        }
    }
    Ok(())
}

fn check_target(url: &GoUrl, parsed: &Url) -> Result<(), GoUrlError> {
    let expected = url.request_target();
    let mut got = parsed.path().as_bytes().to_vec();
    if let Some(query) = parsed.query() {
        got.push(b'?');
        got.extend_from_slice(query.as_bytes());
    }
    if got != expected {
        return Err(GoUrlError("request target changed"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "gourl_tests.rs"]
mod gourl_tests;
