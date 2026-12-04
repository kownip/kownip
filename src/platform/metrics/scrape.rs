//! Who may read `/metrics`: a signed-in administrator, a client that sends the
//! metrics token, or a client on this computer.

use std::net::IpAddr;
use std::sync::RwLock;

use http::HeaderMap;
use subtle::ConstantTimeEq as _;

use crate::platform::http::peer::is_loopback;
use crate::platform::secrets::Secret;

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
    /// its client address is loopback, or its `Authorization: Bearer` value is
    /// the token.
    pub fn allows(&self, is_admin: bool, client: Option<IpAddr>, headers: &HeaderMap) -> bool {
        is_admin || client.is_some_and(is_loopback) || self.token_matches(headers)
    }

    fn token_matches(&self, headers: &HeaderMap) -> bool {
        let Some(sent) = bearer(headers) else {
            return false;
        };
        let token = self.token.read().unwrap_or_else(|e| e.into_inner());
        token.is_set() && bool::from(token.reveal().as_bytes().ct_eq(sent.as_bytes()))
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
