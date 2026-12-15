//! Who may read `/metrics`: a signed-in administrator, a client that sends the
//! metrics token, or a client on this computer.
//!
//! "On this computer" is a loopback client address on a request that came
//! straight to the server. A reverse proxy or a tunnel agent on this
//! computer also connects from loopback, and one that adds no
//! `X-Forwarded-For` would make every visitor look local. So a request that
//! shows a sign of a proxy (a forwarding header, or a `Host` that is not a
//! loopback name) is not local, and needs the token or an administrator.

use std::net::IpAddr;
use std::sync::RwLock;

use http::HeaderMap;
use subtle::ConstantTimeEq as _;

use crate::http::peer::{host_is_loopback, is_loopback};
use crate::secrets::Secret;

/// The live `KOWNIP_METRICS_TOKEN` and the scrape rule.
pub struct ScrapeAccess {
    token: RwLock<Secret>,
}

impl ScrapeAccess {
    /// A rule with `token`; an empty token lets no client in by token.
    pub fn new(token: Secret) -> ScrapeAccess {
        ScrapeAccess {
            token: RwLock::new(token),
        }
    }

    /// Replaces the token.
    pub fn set_token(&self, token: Secret) {
        *self.token.write().unwrap_or_else(|e| e.into_inner()) = token;
    }

    /// Whether a request may read `/metrics`: its user is an administrator,
    /// it came straight from this computer ([`is_local`]), or its
    /// `Authorization: Bearer` value is the token.
    pub fn allows(&self, is_admin: bool, client: Option<IpAddr>, headers: &HeaderMap) -> bool {
        is_admin || is_local(client, headers) || self.token_matches(headers)
    }

    fn token_matches(&self, headers: &HeaderMap) -> bool {
        let Some(sent) = bearer(headers) else {
            return false;
        };
        let token = self.token.read().unwrap_or_else(|e| e.into_inner());
        token.is_set() && bool::from(token.reveal().as_bytes().ct_eq(sent.as_bytes()))
    }
}

/// The headers a proxy adds to the requests it passes on.
const PROXY_HEADERS: &[&str] = &[
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
    "via",
    "cf-connecting-ip",
    "true-client-ip",
];

/// Whether the request came straight from this computer: the client address
/// is loopback, no header of a proxy is present, and the `Host`, when the
/// request has one, names this computer (`localhost` or a loopback address).
pub fn is_local(client: Option<IpAddr>, headers: &HeaderMap) -> bool {
    if !client.is_some_and(is_loopback) {
        return false;
    }
    if PROXY_HEADERS.iter().any(|name| headers.contains_key(*name)) {
        return false;
    }
    match headers.get(http::header::HOST) {
        None => true,
        Some(host) => host.to_str().is_ok_and(|host| {
            host.parse::<http::uri::Authority>().is_ok_and(|authority| {
                let name = authority.host();
                let name = name
                    .strip_prefix('[')
                    .and_then(|inner| inner.strip_suffix(']'))
                    .unwrap_or(name);
                host_is_loopback(&name.to_ascii_lowercase())
            })
        }),
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let text = headers.get(http::header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = text.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("Bearer")
        .then(|| rest.trim())
        .filter(|token| !token.is_empty())
}

#[cfg(test)]
mod tests;
