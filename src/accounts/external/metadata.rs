//! What moss knows about each provider: its discovery document and signing
//! keys, fetched with the provider's own [`ProviderClient`] and kept in
//! memory.
//!
//! - Discovery is kept 24 hours. The `issuer` it names must equal the one the
//!   admin typed, byte for byte (OIDC Discovery 4.3).
//! - Keys are kept for the answer's `Cache-Control: max-age`, clamped to 5
//!   minutes .. 24 hours (1 hour when absent); at most 20 keys.
//! - A failed refresh keeps the last good copy and records the error class;
//!   after a failure, at most one refresh a minute.
//! - An ID token with an unknown key id refetches the keys once, at most once
//!   a minute per provider.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use openidconnect::core::{CoreJsonWebKey, CoreJsonWebKeySet, CoreJwsSigningAlgorithm};
use openidconnect::JsonWebKey as _;
use serde::Deserialize;

use super::fetch::{FetchError, ProviderClient};
use super::store::Provider;
use crate::accounts::users::Clock;
use moss_platform::http::address::Lookup;
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MINUTE};

/// How long a discovery document is used.
pub const DISCOVERY_TTL: Duration = Duration(24 * HOUR.0);
/// The shortest and longest time keys are kept.
pub const MIN_KEYS_TTL: Duration = Duration(5 * MINUTE.0);
/// See [`MIN_KEYS_TTL`].
pub const MAX_KEYS_TTL: Duration = Duration(24 * HOUR.0);
/// How long keys are kept when the answer says nothing.
pub const DEFAULT_KEYS_TTL: Duration = HOUR;
/// The most keys kept for one provider.
pub const MAX_KEYS: usize = 20;
/// The shortest time between two refreshes after a failure, and between two
/// key refetches for an unknown key id.
pub const RETRY_AFTER: Duration = MINUTE;

/// The signature algorithms moss accepts, before the provider's own list
/// narrows them. Never `none`, never a shared-secret (HS*) one.
pub const ALLOWED_ALGS: [CoreJwsSigningAlgorithm; 8] = [
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha384,
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha512,
    CoreJwsSigningAlgorithm::RsaSsaPssSha256,
    CoreJwsSigningAlgorithm::RsaSsaPssSha384,
    CoreJwsSigningAlgorithm::RsaSsaPssSha512,
    CoreJwsSigningAlgorithm::EcdsaP256Sha256,
    CoreJwsSigningAlgorithm::EcdsaP384Sha384,
];

/// The parts of a discovery document moss reads.
#[derive(Deserialize)]
struct Document {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    userinfo_endpoint: Option<String>,
    jwks_uri: String,
    #[serde(default)]
    id_token_signing_alg_values_supported: Vec<serde_json::Value>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

/// A provider's discovery and keys.
#[derive(Debug, Clone)]
pub struct Discovered {
    /// The issuer, as discovery names it (equal to the configured one).
    pub issuer: String,
    /// Where the browser goes to sign in.
    pub authorization_endpoint: url::Url,
    /// Where moss exchanges the code.
    pub token_endpoint: url::Url,
    /// Where moss may read the profile.
    pub userinfo_endpoint: Option<url::Url>,
    /// The signature algorithms accepted for this provider.
    pub algs: Vec<CoreJwsSigningAlgorithm>,
    /// The client authentication methods the token endpoint takes.
    pub auth_methods: Vec<String>,
    /// The PKCE methods the provider lists.
    pub pkce_methods: Vec<String>,
    /// Whether the provider sends `iss` with its answer (RFC 9207).
    pub iss_parameter: bool,
    /// Where the keys are.
    pub jwks_uri: url::Url,
    /// The signing keys.
    pub keys: Vec<CoreJsonWebKey>,
}

impl Discovered {
    /// The keys as a set for the verifier.
    pub fn key_set(&self) -> CoreJsonWebKeySet {
        CoreJsonWebKeySet::new(self.keys.clone())
    }

    /// Whether the token endpoint takes `client_secret_basic`. With no list
    /// the default is basic (OIDC Discovery 3).
    pub fn takes_basic(&self) -> bool {
        self.auth_methods.is_empty() || self.auth_methods.iter().any(|m| m == "client_secret_basic")
    }

    /// Whether a client without a secret may use the provider: it lists
    /// `none` and `S256`.
    pub fn takes_public_clients(&self) -> bool {
        self.auth_methods.iter().any(|m| m == "none")
            && self.pkce_methods.iter().any(|m| m == "S256")
    }
}

/// The last check of a provider, for the admin list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    /// When moss last fetched from the provider.
    pub checked_at: Option<Timestamp>,
    /// The class of the last failure; `None` after a success.
    pub error: Option<FetchError>,
}

/// What the cached copy was fetched for; a change starts over.
#[derive(Clone, PartialEq, Eq)]
struct Fingerprint {
    issuer: String,
    allow_http: bool,
    ca_cert: Option<String>,
}

impl Fingerprint {
    fn of(provider: &Provider) -> Fingerprint {
        Fingerprint {
            issuer: provider.issuer.clone(),
            allow_http: provider.allow_http,
            ca_cert: provider.ca_cert.clone(),
        }
    }
}

struct Entry {
    fingerprint: Fingerprint,
    client: ProviderClient,
    good: Option<Arc<Discovered>>,
    discovered_at: Timestamp,
    keys_until: Timestamp,
    failed_at: Option<Timestamp>,
    keys_refetched_at: Option<Timestamp>,
    status: Status,
}

/// The cache of every provider's metadata.
pub struct Metadata {
    entries: Mutex<HashMap<String, Entry>>,
    now: Clock,
    lookup: Option<Arc<dyn Lookup>>,
}

impl Metadata {
    /// An empty cache that reads the clock through `now`.
    pub fn new(now: Clock) -> Metadata {
        Metadata {
            entries: Mutex::new(HashMap::new()),
            now,
            lookup: None,
        }
    }

    /// A cache whose clients resolve names through `lookup`.
    pub fn with_lookup(now: Clock, lookup: Arc<dyn Lookup>) -> Metadata {
        Metadata {
            lookup: Some(lookup),
            ..Metadata::new(now)
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The HTTP client of `provider`.
    pub fn client(&self, provider: &Provider) -> Result<ProviderClient, FetchError> {
        let fingerprint = Fingerprint::of(provider);
        if let Some(entry) = self.lock().get(&provider.id) {
            if entry.fingerprint == fingerprint {
                return Ok(entry.client.clone());
            }
        }
        let client = match &self.lookup {
            Some(lookup) => ProviderClient::with_lookup(
                &provider.issuer,
                provider.allow_http,
                provider.ca_cert.as_deref(),
                Arc::clone(lookup),
            )?,
            None => ProviderClient::new(
                &provider.issuer,
                provider.allow_http,
                provider.ca_cert.as_deref(),
            )?,
        };
        let mut entries = self.lock();
        let entry = entries.entry(provider.id.clone()).or_insert_with(|| Entry {
            fingerprint: fingerprint.clone(),
            client: client.clone(),
            good: None,
            discovered_at: Timestamp::ZERO,
            keys_until: Timestamp::ZERO,
            failed_at: None,
            keys_refetched_at: None,
            status: Status::default(),
        });
        if entry.fingerprint != fingerprint {
            *entry = Entry {
                fingerprint,
                client: client.clone(),
                good: None,
                discovered_at: Timestamp::ZERO,
                keys_until: Timestamp::ZERO,
                failed_at: None,
                keys_refetched_at: None,
                status: Status::default(),
            };
        }
        Ok(entry.client.clone())
    }

    /// The metadata of `provider`: the cached copy while it is fresh, else a
    /// refresh. A failed refresh answers the last good copy when there is
    /// one.
    pub async fn get(&self, provider: &Provider) -> Result<Arc<Discovered>, FetchError> {
        let client = self.client(provider)?;
        let now = (self.now)();
        let (good, discover, keys) = {
            let entries = self.lock();
            let entry = entries.get(&provider.id).expect("entry made by client()");
            let discover = entry.good.is_none() || now >= entry.discovered_at.add(DISCOVERY_TTL);
            let keys = discover || now >= entry.keys_until;
            let waiting = entry.failed_at.is_some_and(|at| now < at.add(RETRY_AFTER));
            if !(discover || keys) || waiting {
                return match &entry.good {
                    Some(good) => Ok(Arc::clone(good)),
                    None => Err(entry.status.error.unwrap_or(FetchError::Connect)),
                };
            }
            (entry.good.clone(), discover, keys)
        };
        let fetched = match (discover, &good) {
            (false, Some(good)) if keys => refresh_keys(&client, good)
                .await
                .map(|(d, ttl)| (d, ttl, false)),
            _ => fetch_all(&client, &provider.issuer)
                .await
                .map(|(d, ttl)| (d, ttl, true)),
        };
        self.record(provider, fetched, now)
    }

    /// Fetches discovery and keys now, whatever the cache holds (the admin's
    /// test). A success replaces the cached copy.
    pub async fn test(&self, provider: &Provider) -> Result<Arc<Discovered>, FetchError> {
        let client = self.client(provider)?;
        let now = (self.now)();
        let fetched = fetch_all(&client, &provider.issuer).await;
        // The test reports this fetch, never an older good copy.
        let failed = fetched.as_ref().err().copied();
        let recorded = self.record(provider, fetched.map(|(d, ttl)| (d, ttl, true)), now);
        match failed {
            Some(e) => Err(e),
            None => recorded,
        }
    }

    /// Fetches the keys again after an ID token named a key id the cached
    /// keys lack. At most once a minute; `None` when nothing new was fetched.
    pub async fn refetch_keys(&self, provider: &Provider) -> Option<Arc<Discovered>> {
        let client = self.client(provider).ok()?;
        let now = (self.now)();
        let good = {
            let mut entries = self.lock();
            let entry = entries.get_mut(&provider.id)?;
            if entry
                .keys_refetched_at
                .is_some_and(|at| now < at.add(RETRY_AFTER))
            {
                return None;
            }
            entry.keys_refetched_at = Some(now);
            entry.good.clone()?
        };
        let fetched = refresh_keys(&client, &good)
            .await
            .map(|(d, ttl)| (d, ttl, false));
        self.record(provider, fetched, now).ok()
    }

    fn record(
        &self,
        provider: &Provider,
        fetched: Result<(Discovered, Duration, bool), FetchError>,
        now: Timestamp,
    ) -> Result<Arc<Discovered>, FetchError> {
        let mut entries = self.lock();
        let Some(entry) = entries.get_mut(&provider.id) else {
            return fetched.map(|(d, _, _)| Arc::new(d));
        };
        match fetched {
            Ok((discovered, ttl, all)) => {
                let discovered = Arc::new(discovered);
                if all {
                    entry.discovered_at = now;
                }
                entry.keys_until = now.add(ttl);
                entry.good = Some(Arc::clone(&discovered));
                entry.failed_at = None;
                entry.status = Status {
                    checked_at: Some(now),
                    error: None,
                };
                Ok(discovered)
            }
            Err(e) => {
                entry.failed_at = Some(now);
                entry.status = Status {
                    checked_at: Some(now),
                    error: Some(e),
                };
                tracing::warn!(provider = %provider.id, error = %e, "sign-in provider: fetch failed");
                match &entry.good {
                    Some(good) => Ok(Arc::clone(good)),
                    None => Err(e),
                }
            }
        }
    }

    /// The last check of provider `id`.
    pub fn status(&self, id: &str) -> Status {
        self.lock().get(id).map(|e| e.status).unwrap_or_default()
    }

    /// Drops what is cached for provider `id`.
    pub fn forget(&self, id: &str) {
        self.lock().remove(id);
    }
}

/// GETs `url` as JSON and parses it.
async fn get_json<T: serde::de::DeserializeOwned>(
    client: &ProviderClient,
    url: &str,
) -> Result<(T, http::HeaderMap), FetchError> {
    let request = http::Request::get(url)
        .header(http::header::ACCEPT, "application/json")
        .body(Vec::new())
        .map_err(|_| FetchError::BadUrl)?;
    let response = client.send(request).await?;
    if !response.status().is_success() {
        return Err(FetchError::HttpStatus(response.status().as_u16()));
    }
    let value = serde_json::from_slice(response.body()).map_err(|_| FetchError::NotJson)?;
    Ok((value, response.headers().clone()))
}

/// The discovery URL of `issuer` (OIDC Discovery 4.1: a trailing slash goes
/// before the well-known path is added).
pub fn discovery_url(issuer: &str) -> String {
    format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    )
}

fn parse_url(text: &str) -> Result<url::Url, FetchError> {
    let url = url::Url::parse(text).map_err(|_| FetchError::NotJson)?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(FetchError::BadUrl);
    }
    Ok(url)
}

async fn fetch_all(
    client: &ProviderClient,
    issuer: &str,
) -> Result<(Discovered, Duration), FetchError> {
    let (doc, _) = get_json::<Document>(client, &discovery_url(issuer)).await?;
    if doc.issuer != issuer {
        return Err(FetchError::IssuerMismatch);
    }
    let listed: Vec<CoreJwsSigningAlgorithm> =
        if doc.id_token_signing_alg_values_supported.is_empty() {
            // RS256 is the default an ID token is signed with (OIDC Core 3.1.3.7).
            vec![CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256]
        } else {
            doc.id_token_signing_alg_values_supported
                .iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        };
    let algs: Vec<CoreJwsSigningAlgorithm> = ALLOWED_ALGS
        .iter()
        .filter(|alg| listed.contains(alg))
        .cloned()
        .collect();
    if algs.is_empty() {
        return Err(FetchError::NoSigningKeys);
    }
    let jwks_uri = parse_url(&doc.jwks_uri)?;
    let (keys, ttl) = fetch_keys(client, &jwks_uri).await?;
    let discovered = Discovered {
        issuer: doc.issuer,
        authorization_endpoint: parse_url(&doc.authorization_endpoint)?,
        token_endpoint: parse_url(&doc.token_endpoint)?,
        userinfo_endpoint: doc
            .userinfo_endpoint
            .as_deref()
            .map(parse_url)
            .transpose()?,
        algs,
        auth_methods: doc
            .token_endpoint_auth_methods_supported
            .unwrap_or_default(),
        pkce_methods: doc.code_challenge_methods_supported,
        iss_parameter: doc.authorization_response_iss_parameter_supported,
        keys,
        jwks_uri,
    };
    Ok((discovered, ttl))
}

async fn refresh_keys(
    client: &ProviderClient,
    good: &Discovered,
) -> Result<(Discovered, Duration), FetchError> {
    let (keys, ttl) = fetch_keys(client, &good.jwks_uri).await?;
    Ok((
        Discovered {
            keys,
            ..good.clone()
        },
        ttl,
    ))
}

async fn fetch_keys(
    client: &ProviderClient,
    uri: &url::Url,
) -> Result<(Vec<CoreJsonWebKey>, Duration), FetchError> {
    let (set, headers) = get_json::<CoreJsonWebKeySet>(client, uri.as_str()).await?;
    let keys: Vec<CoreJsonWebKey> = set
        .keys()
        .iter()
        .filter(|key| {
            key.key_use()
                .is_none_or(openidconnect::JsonWebKeyUse::allows_signature)
        })
        .take(MAX_KEYS)
        .cloned()
        .collect();
    if keys.is_empty() {
        return Err(FetchError::NoSigningKeys);
    }
    Ok((keys, keys_ttl(&headers)))
}

/// How long keys are kept, from `Cache-Control: max-age`.
pub fn keys_ttl(headers: &http::HeaderMap) -> Duration {
    let max_age = headers
        .get_all(http::header::CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|part| part.trim().strip_prefix("max-age="))
        .find_map(|n| n.trim().parse::<i64>().ok());
    match max_age {
        None => DEFAULT_KEYS_TTL,
        Some(secs) => {
            let ms = secs.saturating_mul(1000);
            let ns = ms.saturating_mul(1_000_000);
            Duration(ns.clamp(MIN_KEYS_TTL.0, MAX_KEYS_TTL.0))
        }
    }
}

#[cfg(test)]
#[path = "metadata_tests.rs"]
mod tests;
