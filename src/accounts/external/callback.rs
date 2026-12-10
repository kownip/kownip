//! The provider's answer: the callback checks, the token request, the ID
//! token checks (OIDC Core 3.1.3.7) and the optional userinfo read.
//!
//! In order, any failure ending the flow with one fixed refusal code:
//!
//! 1. The flow is taken from the map by `state` before anything else, so a
//!    state works once even when a later step fails.
//! 2. The browser binding cookie matches and the flow has not expired.
//! 3. The provider id in the path is the flow's (each provider has its own
//!    callback path: the mix-up defence of RFC 9700 4.4.2.2).
//! 4. `iss` (RFC 9207): required and equal to the issuer when the provider
//!    says it sends it; equal when present otherwise. Checked before
//!    `error`, so an error from a mixed-up server is not trusted.
//! 5. `error`: `access_denied` is a cancel, anything else a provider error.
//!    The provider's description is only logged.
//! 6. The provider is still on and unchanged since the start.
//! 7. The token request, with the PKCE verifier.
//! 8. The ID token: signature with a provider key chosen by key id (T1),
//!    an allowed algorithm (T2), issuer (T3), audience (T4), `azp` (T5),
//!    `exp` with 60 s leeway (T6), `iat` no earlier than the start and not in
//!    the future, both with 60 s leeway (T7), nonce (T8), `sub` of 1 to 255
//!    bytes (T9); encrypted or `crit` tokens are refused (T10).
//! 9. Userinfo, only when the ID token lacks email or name; its `sub` must
//!    be the ID token's or it is ignored (OIDC Core 5.3.2).

use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use openidconnect::core::{CoreIdToken, CoreIdTokenClaims, CoreIdTokenVerifier};
use openidconnect::{
    ClaimsVerificationError, ClientId, IssuerUrl, Nonce, SignatureVerificationError,
};
use serde::Deserialize;

use super::flow::{Flow, Intent};
use super::metadata::Discovered;
use super::store::Provider;
use super::Service;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::{Duration, Timestamp, SECOND};

/// How far a provider's clock may be off.
pub const LEEWAY: Duration = Duration(60 * SECOND.0);
/// The longest `sub`, in bytes.
pub const MAX_SUBJECT_BYTES: usize = 255;
/// The most of a provider's error description that is logged.
const MAX_DESCRIPTION_BYTES: usize = 200;

/// Why a callback ended without a sign-in or a link. The code is all kow
/// gets; it shows its own text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Unknown, used or expired state; no or another browser's cookie.
    Expired,
    /// The person cancelled at the provider.
    Cancelled,
    /// The provider answered an error, or the token request failed.
    ProviderError,
    /// A check of the answer or the ID token failed.
    InvalidResponse,
    /// The provider was turned off, deleted or changed during the flow.
    ProviderOff,
    /// No kownip account uses the outside account, and the provider's rule
    /// makes none.
    UnknownAccount,
    /// The account waits for the admin's approval.
    PendingApproval,
    /// The linked account is disabled.
    AccountDisabled,
    /// The outside account is linked to another user.
    LinkTaken,
    /// The session that started a link ended before the callback.
    LinkSessionEnded,
}

impl Refusal {
    /// The code kow gets.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Expired => "signin_expired",
            Refusal::Cancelled => "signin_cancelled",
            Refusal::ProviderError => "signin_provider_error",
            Refusal::InvalidResponse => "signin_invalid_response",
            Refusal::ProviderOff => "signin_provider_off",
            Refusal::UnknownAccount => "signin_unknown_account",
            Refusal::PendingApproval => "signin_pending_approval",
            Refusal::AccountDisabled => "account_disabled",
            Refusal::LinkTaken => "link_taken",
            Refusal::LinkSessionEnded => "link_session_ended",
        }
    }
}

/// What the provider sent the browser back with.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Params {
    /// The code.
    pub code: Option<String>,
    /// The state moss sent.
    pub state: Option<String>,
    /// The issuer (RFC 9207).
    pub iss: Option<String>,
    /// An error code.
    pub error: Option<String>,
    /// The provider's error text; logged only.
    pub error_description: Option<String>,
}

/// The outside account and what the provider says about it. Only `issuer`
/// and `subject` identify it; the rest is shown, never matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The issuer.
    pub issuer: String,
    /// The `sub`.
    pub subject: String,
    /// The email the provider sent.
    pub email: Option<String>,
    /// Whether the provider verified that email.
    pub email_verified: bool,
    /// The name.
    pub name: Option<String>,
    /// The provider's username.
    pub preferred_username: Option<String>,
}

/// A checked answer: the outside account, the flow's intent and the
/// provider.
#[derive(Debug, Clone)]
pub struct Checked {
    /// The provider.
    pub provider: Provider,
    /// The outside account.
    pub account: Account,
    /// What the flow was for.
    pub intent: Intent,
}

/// What kind of flow a callback ended, for where the browser goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A sign-in.
    SignIn,
    /// A link.
    Link,
}

#[derive(Deserialize)]
struct TokenAnswer {
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct UserInfo {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<serde_json::Value>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
}

fn utc(at: Timestamp) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(at.0).unwrap_or_default()
}

/// Logs a provider's error text, scrubbed and cut short.
fn log_provider_error(provider: &str, error: &str, description: Option<&str>) {
    let mut text = description.unwrap_or_default().to_string();
    if text.len() > MAX_DESCRIPTION_BYTES {
        let mut cut = MAX_DESCRIPTION_BYTES;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    let text = moss_platform::logs::scrub::scrub(&text);
    tracing::warn!(provider, error, description = %text, "sign-in provider answered an error");
}

impl Service {
    /// Checks the callback of provider `path_id` with `params`, sent by the
    /// browser holding the binding cookie `binding`. Answers the kind of the
    /// flow (a sign-in when no flow is found) and the checked outside
    /// account or the refusal.
    pub async fn check_callback(
        &self,
        path_id: &str,
        params: &Params,
        binding: Option<&str>,
    ) -> (Kind, Result<Checked, Refusal>) {
        let Some(flow) = params.state.as_deref().and_then(|s| self.flows.take(s)) else {
            return (Kind::SignIn, Err(Refusal::Expired));
        };
        let kind = match flow.intent {
            Intent::SignIn { .. } => Kind::SignIn,
            Intent::Link { .. } => Kind::Link,
        };
        (kind, self.check_flow(path_id, params, binding, flow).await)
    }

    async fn check_flow(
        &self,
        path_id: &str,
        params: &Params,
        binding: Option<&str>,
        flow: Flow,
    ) -> Result<Checked, Refusal> {
        let now = (self.now)();
        if !binding.is_some_and(|b| flow.bound_to(b)) || flow.expired(now) {
            return Err(Refusal::Expired);
        }
        if flow.provider_id != path_id {
            return Err(Refusal::InvalidResponse);
        }
        let provider = match self.store.get(path_id).await {
            Ok(p) => p,
            Err(super::store::Error::NotFound) => return Err(Refusal::ProviderOff),
            Err(e) => {
                tracing::error!(error = %e, "sign-in callback: reading the provider");
                return Err(Refusal::ProviderError);
            }
        };
        let found = self
            .metadata
            .get(&provider)
            .await
            .map_err(|_| Refusal::ProviderError)?;
        match params.iss.as_deref() {
            Some(iss) if iss != flow.issuer => return Err(Refusal::InvalidResponse),
            None if found.iss_parameter => return Err(Refusal::InvalidResponse),
            _ => {}
        }
        if let Some(error) = params.error.as_deref() {
            log_provider_error(&provider.id, error, params.error_description.as_deref());
            return Err(match error {
                "access_denied" => Refusal::Cancelled,
                _ => Refusal::ProviderError,
            });
        }
        if !provider.enabled
            || provider.issuer != flow.issuer
            || provider.client_id != flow.client_id
            || provider.updated_at != flow.provider_updated_at
        {
            return Err(Refusal::ProviderOff);
        }
        let code = params
            .code
            .as_deref()
            .filter(|c| !c.is_empty())
            .ok_or(Refusal::InvalidResponse)?;
        let answer = self.exchange(&provider, &found, code, &flow).await?;
        let id_token = answer.id_token.as_deref().ok_or(Refusal::InvalidResponse)?;
        let mut account = self.verify(&provider, found, id_token, &flow).await?;
        if account.email.is_none() || account.name.is_none() {
            self.fill_from_userinfo(&provider, &mut account, answer.access_token.as_deref())
                .await;
        }
        Ok(Checked {
            provider,
            account,
            intent: flow.intent,
        })
    }

    /// The token request.
    async fn exchange(
        &self,
        provider: &Provider,
        found: &Discovered,
        code: &str,
        flow: &Flow,
    ) -> Result<TokenAnswer, Refusal> {
        let redirect_uri = self
            .redirect_uri(&provider.id)
            .ok_or(Refusal::ProviderOff)?;
        let request = self.token_request(provider, found, code, flow, &redirect_uri)?;
        let client = self
            .metadata
            .client(provider)
            .map_err(|_| Refusal::ProviderError)?;
        let response = client.send(request).await.map_err(|e| {
            tracing::warn!(provider = %provider.id, error = %e, "sign-in: token request failed");
            Refusal::ProviderError
        })?;
        if !response.status().is_success() {
            tracing::warn!(
                provider = %provider.id,
                status = response.status().as_u16(),
                "sign-in: the token endpoint refused the code"
            );
            return Err(Refusal::ProviderError);
        }
        serde_json::from_slice(response.body()).map_err(|_| Refusal::InvalidResponse)
    }

    /// The token request: the client authenticates with Basic when the
    /// provider lists it, else in the form.
    fn token_request(
        &self,
        provider: &Provider,
        found: &Discovered,
        code: &str,
        flow: &Flow,
        redirect_uri: &str,
    ) -> Result<http::Request<Vec<u8>>, Refusal> {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("code_verifier", &flow.verifier);
        let mut request = http::Request::post(found.token_endpoint.as_str())
            .header(
                http::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header(http::header::ACCEPT, "application/json");
        let secret: &Secret = &provider.secret;
        if secret.is_set() && found.takes_basic() {
            // RFC 6749 2.3.1: both parts form-encoded before Basic.
            let enc =
                |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
            let pair = format!("{}:{}", enc(&provider.client_id), enc(secret.reveal()));
            request = request.header(
                http::header::AUTHORIZATION,
                format!("Basic {}", STANDARD.encode(pair)),
            );
        } else {
            form.append_pair("client_id", &provider.client_id);
            if secret.is_set() {
                form.append_pair("client_secret", secret.reveal());
            }
        }
        request
            .body(form.finish().into_bytes())
            .map_err(|_| Refusal::ProviderError)
    }

    /// The ID token checks; a key id the cached keys lack refetches them
    /// once.
    async fn verify(
        &self,
        provider: &Provider,
        found: Arc<Discovered>,
        id_token: &str,
        flow: &Flow,
    ) -> Result<Account, Refusal> {
        let token: CoreIdToken = id_token.parse().map_err(|_| Refusal::InvalidResponse)?;
        match self.verify_with(&found, &token, flow) {
            Err(ClaimsVerificationError::SignatureVerification(
                SignatureVerificationError::NoMatchingKey,
            )) => {
                let Some(fresh) = self.metadata.refetch_keys(provider).await else {
                    return Err(Refusal::InvalidResponse);
                };
                self.verify_with(&fresh, &token, flow)
            }
            other => other,
        }
        .map_err(|e| {
            tracing::info!(provider = %provider.id, reason = %e, "sign-in: the ID token was refused");
            Refusal::InvalidResponse
        })
    }

    fn verify_with(
        &self,
        found: &Discovered,
        token: &CoreIdToken,
        flow: &Flow,
    ) -> Result<Account, ClaimsVerificationError> {
        let issuer = IssuerUrl::new(flow.issuer.clone())
            .map_err(|e| ClaimsVerificationError::Other(e.to_string()))?;
        let now = (self.now)();
        let started = flow.created_at;
        let verifier = CoreIdTokenVerifier::new_public_client(
            ClientId::new(flow.client_id.clone()),
            issuer,
            found.key_set(),
        )
        .set_allowed_algs(found.algs.clone())
        .set_time_fn(move || utc(now.sub(LEEWAY)))
        .set_issue_time_verifier_fn(move |iat| {
            if iat > utc(now.add(LEEWAY)) {
                return Err("issued in the future".to_string());
            }
            if iat < utc(started.sub(LEEWAY)) {
                return Err("issued before the sign-in started".to_string());
            }
            Ok(())
        });
        let nonce = Nonce::new(flow.nonce.clone());
        let claims: &CoreIdTokenClaims = token.claims(&verifier, &nonce)?;
        if let Some(azp) = claims.authorized_party() {
            if azp.as_str() != flow.client_id {
                return Err(ClaimsVerificationError::InvalidAudience(
                    "azp is another client".to_string(),
                ));
            }
        }
        let subject = claims.subject().as_str();
        if subject.is_empty() || subject.len() > MAX_SUBJECT_BYTES {
            return Err(ClaimsVerificationError::Other(
                "sub is empty or too long".to_string(),
            ));
        }
        Ok(Account {
            issuer: flow.issuer.clone(),
            subject: subject.to_string(),
            email: claims.email().map(|e| e.as_str().to_string()),
            email_verified: claims.email_verified().unwrap_or(false),
            name: claims
                .name()
                .and_then(|n| n.get(None))
                .map(|n| n.as_str().to_string()),
            preferred_username: claims.preferred_username().map(|u| u.as_str().to_string()),
        })
    }

    /// Reads userinfo for what the ID token left out. Any failure leaves
    /// the account as it is: the profile is for display only.
    async fn fill_from_userinfo(
        &self,
        provider: &Provider,
        account: &mut Account,
        access_token: Option<&str>,
    ) {
        let (Some(token), Ok(found)) = (access_token, self.metadata.get(provider).await) else {
            return;
        };
        let Some(endpoint) = found.userinfo_endpoint.as_ref() else {
            return;
        };
        let Ok(client) = self.metadata.client(provider) else {
            return;
        };
        let Ok(request) = http::Request::get(endpoint.as_str())
            .header(http::header::AUTHORIZATION, format!("Bearer {token}"))
            .header(http::header::ACCEPT, "application/json")
            .body(Vec::new())
        else {
            return;
        };
        let info = match client.send(request).await {
            Ok(r) if r.status().is_success() => serde_json::from_slice::<UserInfo>(r.body()).ok(),
            _ => None,
        };
        let Some(info) = info else {
            return;
        };
        if info.sub != account.subject {
            tracing::warn!(provider = %provider.id, "sign-in: userinfo names another sub; ignored");
            return;
        }
        if account.email.is_none() {
            account.email = info.email;
            account.email_verified =
                matches!(info.email_verified, Some(serde_json::Value::Bool(true)))
                    || info.email_verified.as_ref().and_then(|v| v.as_str()) == Some("true");
        }
        if account.name.is_none() {
            account.name = info.name;
        }
        if account.preferred_username.is_none() {
            account.preferred_username = info.preferred_username;
        }
    }
}

#[cfg(test)]
#[path = "callback_tests.rs"]
mod tests;
