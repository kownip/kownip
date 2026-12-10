//! The sign-in and link flows in progress: from the click on a button to the
//! provider's callback. They live in memory, like passkey ceremonies: a map
//! keyed by the SHA-256 of `state`, 10 minutes each, at most 10 000. A
//! restart during a flow means "try again".
//!
//! Each flow is bound to the browser that started it by a random value in
//! the `moss_signin_flow` cookie (only its hash is kept), so a callback URL
//! opened in another browser does nothing (login CSRF). The PKCE verifier
//! and the nonce never leave the server except to the token endpoint and in
//! the authorization URL.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use super::store::Provider;
use super::{Error, Result, Service};
use moss_platform::random;
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};

/// How long a flow waits for its callback.
pub const FLOW_TTL: Duration = Duration(10 * MINUTE.0);
/// The most flows in progress at once.
pub const MAX_FLOWS: usize = 10_000;
/// The most flows one client address may have in progress, so one client
/// cannot fill the map for everyone.
pub const MAX_FLOWS_PER_ADDRESS: usize = 40;
/// The address key of requests whose client address is unknown: they share
/// one limit rather than none.
const UNKNOWN_ADDRESS: &str = "unknown";
/// The longest `next`, in bytes.
pub const MAX_NEXT_BYTES: usize = 512;
/// The cookie that binds a flow to its browser.
pub const COOKIE: &str = "moss_signin_flow";

/// What the callback does once the outside account is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// Sign in, then go to the kow route `next`.
    SignIn {
        /// A kow route such as `/` or `/authorize/abc`.
        next: String,
    },
    /// Link the outside account to `user_id`, whose session `session_id`
    /// started the flow and must still be open.
    Link {
        /// The user.
        user_id: String,
        /// The session that started the link.
        session_id: String,
    },
}

/// One flow in progress.
#[derive(Debug, Clone)]
pub struct Flow {
    /// The provider, as it was at the start.
    pub provider_id: String,
    /// Its issuer then.
    pub issuer: String,
    /// Its client id then.
    pub client_id: String,
    /// When it last changed then.
    pub provider_updated_at: Timestamp,
    /// The SHA-256 of the browser binding.
    binding_hash: [u8; 32],
    /// The PKCE verifier.
    pub verifier: String,
    /// The nonce the ID token must carry.
    pub nonce: String,
    /// What happens at the end.
    pub intent: Intent,
    /// When the flow started.
    pub created_at: Timestamp,
    /// The address key of the client that started it.
    address: String,
}

impl Flow {
    /// Whether `binding` (the cookie value) is this flow's browser binding.
    pub fn bound_to(&self, binding: &str) -> bool {
        let hash: [u8; 32] = Sha256::digest(binding.as_bytes()).into();
        bool::from(hash.ct_eq(&self.binding_hash))
    }

    /// Whether the flow ran out of time at `now`.
    pub fn expired(&self, now: Timestamp) -> bool {
        now >= self.created_at.add(FLOW_TTL)
    }
}

/// The flows in progress.
#[derive(Default)]
pub struct Flows(Mutex<HashMap<[u8; 32], Flow>>);

fn state_key(state: &str) -> [u8; 32] {
    Sha256::digest(state.as_bytes()).into()
}

impl Flows {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], Flow>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stores `flow` under `state`. Expired flows go first. A full map
    /// refuses with [`Error::TooManyFlows`]; an address at its own limit with
    /// [`Error::RateLimited`], until its oldest flow expires.
    fn insert(&self, now: Timestamp, state: &str, flow: Flow) -> Result<()> {
        let mut map = self.lock();
        map.retain(|_, f| !f.expired(now));
        let mine: Vec<Timestamp> = map
            .values()
            .filter(|f| f.address == flow.address)
            .map(|f| f.created_at)
            .collect();
        if mine.len() >= MAX_FLOWS_PER_ADDRESS {
            let oldest = mine.into_iter().min().unwrap_or(now);
            let wait = oldest.add(FLOW_TTL).since_ms(now).max(0);
            return Err(Error::RateLimited(std::time::Duration::from_millis(
                u64::try_from(wait).unwrap_or(0),
            )));
        }
        if map.len() >= MAX_FLOWS {
            return Err(Error::TooManyFlows);
        }
        map.insert(state_key(state), flow);
        Ok(())
    }

    /// Removes and returns the flow of `state`, expired or not: a state
    /// works once, even when a later check fails.
    pub fn take(&self, state: &str) -> Option<Flow> {
        self.lock().remove(&state_key(state))
    }

    /// How many flows are stored.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no flow is stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A started flow: where the browser goes and the cookie that binds it.
#[derive(Debug, Clone)]
pub struct Started {
    /// The provider's authorization URL.
    pub redirect_to: String,
    /// The value of the binding cookie.
    pub binding: String,
}

/// `next` when it is a kow route moss may send the browser to: one leading
/// `/`, at most 512 bytes, no backslash, no control character, no `#`.
/// Anything else is `/`. The browser goes to `<public url>/app/#<next>`, so
/// it never leaves the server's origin.
pub fn clean_next(next: Option<&str>) -> String {
    let Some(next) = next else {
        return "/".to_string();
    };
    let ok = next.len() <= MAX_NEXT_BYTES
        && next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains(['\\', '#'])
        && !next.chars().any(char::is_control);
    if ok {
        next.to_string()
    } else {
        "/".to_string()
    }
}

/// The rate-limit key of the client at `client`.
fn address_of(client: Option<IpAddr>) -> String {
    client.map_or_else(
        || UNKNOWN_ADDRESS.to_string(),
        crate::accounts::auth::address_key,
    )
}

fn random_text() -> String {
    URL_SAFE_NO_PAD.encode(random::bytes::<32>())
}

impl Service {
    /// The flows in progress.
    pub fn flows(&self) -> &Flows {
        &self.flows
    }

    /// The provider `id` when it is on and the public URL is set.
    pub(super) async fn usable(&self, id: &str) -> Result<Provider> {
        let provider = self.store.get(id).await?;
        if !provider.enabled {
            return Err(Error::ProviderOff);
        }
        if self.signin.public_url().is_none() {
            return Err(Error::PublicUrlRequired);
        }
        Ok(provider)
    }

    /// The public URL with no trailing slash; empty while it is unset.
    pub fn public_base(&self) -> String {
        self.signin
            .public_url()
            .map(|u| u.as_str())
            .unwrap_or_default()
    }

    /// The enabled providers people may sign in with now, in button order;
    /// none while the public URL is unset.
    pub async fn sign_in_buttons(&self) -> Result<Vec<Provider>> {
        if self.signin.public_url().is_none() {
            return Ok(Vec::new());
        }
        Ok(self
            .store
            .list()
            .await?
            .into_iter()
            .filter(|p| p.enabled)
            .collect())
    }

    /// Refuses a start whose page is not on the public URL: the callback
    /// lands there, and a cookie set on another host would not.
    pub(super) fn check_origin(&self, origin: Option<&str>) -> Result<()> {
        let public = self.signin.public_url().ok_or(Error::PublicUrlRequired)?;
        let ok = origin.is_some_and(|o| {
            url::Url::parse(o).is_ok_and(|u| u.origin().ascii_serialization() == public.origin())
        });
        if ok {
            Ok(())
        } else {
            Err(Error::PublicUrlMismatch(public.as_str()))
        }
    }

    /// Starts a sign-in with provider `id` for the browser at `client` whose
    /// page sent `origin`, going to the kow route `next` afterwards.
    pub async fn start_sign_in(
        &self,
        id: &str,
        origin: Option<&str>,
        client: Option<IpAddr>,
        next: Option<&str>,
    ) -> Result<Started> {
        let provider = self.usable(id).await?;
        self.check_origin(origin)?;
        let address = self.take_start(client)?;
        let intent = Intent::SignIn {
            next: clean_next(next),
        };
        self.start(&provider, intent, address).await
    }

    /// Counts a start by the client at `client` against its limit and
    /// answers its address key.
    pub(super) fn take_start(&self, client: Option<IpAddr>) -> Result<String> {
        let address = address_of(client);
        self.starts
            .take(&address, crate::accounts::passkeys::LOGIN_STARTS_PER_WINDOW)
            .map_err(Error::RateLimited)?;
        Ok(address)
    }

    /// Stores a new flow for `provider` and builds the authorization URL.
    pub(super) async fn start(
        &self,
        provider: &Provider,
        intent: Intent,
        address: String,
    ) -> Result<Started> {
        let found = self
            .metadata
            .get(provider)
            .await
            .map_err(Error::Unreachable)?;
        let redirect_uri = self
            .redirect_uri(&provider.id)
            .ok_or(Error::PublicUrlRequired)?;
        let state = random_text();
        let binding = random_text();
        let verifier = random_text();
        let nonce = random_text();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        // A link asks the provider to show its account picker, so a browser
        // still signed in to someone else's account there (an attacker's,
        // say) cannot link that account without the person seeing it.
        let select_account = matches!(intent, Intent::Link { .. });
        let now = (self.now)();
        self.flows.insert(
            now,
            &state,
            Flow {
                provider_id: provider.id.clone(),
                issuer: provider.issuer.clone(),
                client_id: provider.client_id.clone(),
                provider_updated_at: provider.updated_at,
                binding_hash: Sha256::digest(binding.as_bytes()).into(),
                verifier,
                nonce: nonce.clone(),
                intent,
                created_at: now,
                address,
            },
        )?;
        let mut url = found.authorization_endpoint.clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &provider.client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("scope", &provider.scopes)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if select_account {
            url.query_pairs_mut()
                .append_pair("prompt", "select_account");
        }
        Ok(Started {
            redirect_to: url.to_string(),
            binding,
        })
    }

    /// The `Set-Cookie` value of the binding cookie: HttpOnly, on the
    /// callback path under the public URL, 10 minutes, Secure on https,
    /// `SameSite=Lax` (the provider's redirect back is a top-level GET).
    pub fn flow_cookie(&self, binding: &str) -> String {
        let (path, secure) = self.cookie_scope();
        format!(
            "{COOKIE}={binding}; Path={path}; Max-Age={}; HttpOnly; SameSite=Lax{secure}",
            FLOW_TTL.seconds()
        )
    }

    /// The `Set-Cookie` value that clears the binding cookie.
    pub fn clear_flow_cookie(&self) -> String {
        let (path, secure) = self.cookie_scope();
        format!("{COOKIE}=; Path={path}; Max-Age=0; HttpOnly; SameSite=Lax{secure}")
    }

    fn cookie_scope(&self) -> (String, &'static str) {
        match self.signin.public_url() {
            Some(url) => {
                let base = url.as_str();
                let path = url::Url::parse(&base)
                    .map(|u| u.path().trim_end_matches('/').to_string())
                    .unwrap_or_default();
                let secure = if base.starts_with("https://") {
                    "; Secure"
                } else {
                    ""
                };
                (format!("{path}/auth/external/"), secure)
            }
            None => ("/auth/external/".to_string(), ""),
        }
    }
}

/// The binding cookie's value in `headers`, if any.
pub fn binding_from(headers: &http::HeaderMap) -> Option<String> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value.to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
