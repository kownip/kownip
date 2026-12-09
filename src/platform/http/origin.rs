//! Whether a browser request comes from moss's own pages. A browser names
//! the page that sent a request in `Origin`, and for some requests only in
//! `Referer`. The page is moss's own when its host and port equal the
//! request's `Host` (case-insensitive, ports 80 and 443 dropped, scheme
//! ignored, so moss behind a TLS proxy and the web app's dev proxy both
//! match), or when it is the public URL's origin.

use http::{header, HeaderMap};

/// `host[:port]` in lower case, with a default port (80, 443) dropped.
fn normal_authority(authority: &str) -> String {
    let lower = authority.to_ascii_lowercase();
    for default in [":80", ":443"] {
        if let Some(host) = lower.strip_suffix(default) {
            return host.to_string();
        }
    }
    lower
}

/// Whether the page URL `url` (an `Origin` or a `Referer`) is this server:
/// its host and port equal `host`, or its origin is `public_origin`.
fn is_own(url: &str, host: Option<&str>, public_origin: Option<&str>) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if host.is_some_and(|host| normal_authority(authority) == normal_authority(host)) {
        return true;
    }
    public_origin.is_some_and(|public| {
        url::Url::parse(&format!("{scheme}://{authority}"))
            .is_ok_and(|page| page.origin().ascii_serialization() == public)
    })
}

/// Whether the request's `Origin` may open a socket: no header (not a
/// browser), or an origin whose host and port equal the request's `Host`.
pub fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    origin
        .to_str()
        .is_ok_and(|origin| host.is_some() && is_own(origin, host, None))
}

/// Whether a state-changing request may run: its `Origin` is this server's,
/// or, without `Origin`, its `Referer` is. A request with neither is not
/// from a browser page and is allowed. `public_origin` is the public URL's
/// origin, for a proxy that does not pass the browser's `Host` on.
pub fn source_allowed(headers: &HeaderMap, public_origin: Option<&str>) -> bool {
    let page = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER));
    let Some(page) = page else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    page.to_str()
        .is_ok_and(|page| is_own(page, host, public_origin))
}

#[cfg(test)]
#[path = "origin_tests.rs"]
mod tests;
