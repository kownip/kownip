//! The authorization code flow up to the code: parsing and checking an
//! authorize request, deciding whether the user must see the web app first
//! (an interaction), consents, one-time authorization codes, and redeeming a
//! code for the token endpoint.

use std::sync::Arc;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::Digest as _;
use subtle::ConstantTimeEq as _;

use super::claims::{self, Scope};
use super::clients::{Client, ClientError, Clients};
use super::refresh::Refresh;
use crate::accounts::users;
use moss_platform::db::{self, Db};
use moss_platform::timestamp::Timestamp;

/// How long an interaction waits for the web app, in milliseconds.
pub const INTERACTION_TTL_MS: i64 = 10 * 60 * 1000;
/// How long an authorization code works, in milliseconds.
pub const CODE_TTL_MS: i64 = 5 * 60 * 1000;
/// Expired interactions are kept this long before deletion.
const KEEP_EXPIRED_MS: i64 = 60 * 60 * 1000;
/// Expired codes are kept this long, so that a code used twice is noticed.
const KEEP_CODES_MS: i64 = 24 * 60 * 60 * 1000;
/// The longest `state` or `nonce`, in bytes.
const MAX_OPAQUE_BYTES: usize = 512;

/// The parameters of an authorize request, as sent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthRequest {
    /// The client id.
    pub client_id: String,
    /// Where the app wants the answer.
    pub redirect_uri: String,
    /// `response_type`.
    pub response_type: Option<String>,
    /// `scope`, space separated.
    pub scope: Option<String>,
    /// `state`, echoed back.
    pub state: Option<String>,
    /// `nonce`, copied into the ID token later.
    pub nonce: Option<String>,
    /// The PKCE `code_challenge`.
    pub code_challenge: Option<String>,
    /// The PKCE `code_challenge_method`.
    pub code_challenge_method: Option<String>,
    /// `response_mode`.
    pub response_mode: Option<String>,
    /// `prompt`, space separated.
    pub prompt: Option<String>,
    /// `max_age`, in seconds.
    pub max_age: Option<String>,
    /// `request` (a request object, not supported).
    pub request: Option<String>,
    /// `request_uri` (not supported).
    pub request_uri: Option<String>,
}

impl AuthRequest {
    /// The mode an error goes back in: `form_post` only when asked for.
    pub fn error_mode(&self) -> &'static str {
        if self.response_mode.as_deref() == Some("form_post") {
            "form_post"
        } else {
            "query"
        }
    }

    /// The `state` to echo in an error: the request's, unless it is too long.
    pub fn error_state(&self) -> Option<&str> {
        self.state
            .as_deref()
            .filter(|s| s.len() <= MAX_OPAQUE_BYTES)
    }
}

/// Why a request could not be read. Neither case redirects to the app.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// A parameter was given more than once.
    #[error("the parameter {0} is given more than once")]
    Duplicate(String),
    /// `client_id` or `redirect_uri` is missing.
    #[error("client_id and redirect_uri are required")]
    MissingClientOrRedirect,
}

/// Reads an authorize request from decoded query or form pairs. A repeated
/// parameter is refused (RFC 6749 3.1) and an empty value counts as absent.
pub fn parse_request(pairs: &[(String, String)]) -> Result<AuthRequest, ParseError> {
    let mut seen: Vec<&str> = Vec::new();
    for (name, value) in pairs {
        if value.is_empty() {
            continue;
        }
        if seen.contains(&name.as_str()) {
            return Err(ParseError::Duplicate(name.clone()));
        }
        seen.push(name);
    }
    let get = |name: &str| {
        pairs
            .iter()
            .find(|(n, v)| n == name && !v.is_empty())
            .map(|(_, v)| v.clone())
    };
    let (Some(client_id), Some(redirect_uri)) = (get("client_id"), get("redirect_uri")) else {
        return Err(ParseError::MissingClientOrRedirect);
    };
    // Request objects are refused (`check`), but the refusal must reach the app the way the object asked for.
    // OIDC Core 6.1 lets `response_mode` and `state` live only inside the object, so read those two from it
    // when they are not given outside. Nothing else in the object is used, and it is not verified.
    let request = get("request");
    let inner = |name: &str| {
        request
            .as_deref()
            .and_then(|r| request_object_string(r, name))
    };
    let response_mode = get("response_mode").or_else(|| inner("response_mode"));
    let state = get("state").or_else(|| inner("state"));
    Ok(AuthRequest {
        client_id,
        redirect_uri,
        response_type: get("response_type"),
        scope: get("scope"),
        state,
        nonce: get("nonce"),
        code_challenge: get("code_challenge"),
        code_challenge_method: get("code_challenge_method"),
        response_mode,
        prompt: get("prompt"),
        max_age: get("max_age"),
        request,
        request_uri: get("request_uri"),
    })
}

/// A non-empty string claim from the payload of a compact JWT, read without
/// checking the signature. `None` when the token or the claim is malformed.
fn request_object_string(token: &str, name: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims
        .get(name)?
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// Why the client or redirect URI is not trusted. The browser must not be
/// sent to the app.
#[derive(Debug, thiserror::Error)]
pub enum Untrusted {
    /// No client has the id.
    #[error("unknown client")]
    UnknownClient,
    /// The redirect URI is not one of the client's, byte for byte.
    #[error("redirect_uri is not registered for this client")]
    RedirectNotRegistered,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// A request error that goes back to the app as an OAuth error response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthError {
    /// The OAuth error code.
    pub error: &'static str,
    /// A sentence for developers.
    pub description: String,
}

fn auth_error(error: &'static str, description: impl Into<String>) -> AuthError {
    AuthError {
        error,
        description: description.into(),
    }
}

/// A request that passed [`Flow::check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The redirect URI, already trusted.
    pub redirect_uri: String,
    /// The kept scopes, space separated.
    pub scope: String,
    /// `state`.
    pub state: Option<String>,
    /// `nonce`.
    pub nonce: Option<String>,
    /// The PKCE challenge.
    pub code_challenge: Option<String>,
    /// `query` or `form_post`.
    pub response_mode: String,
    /// `prompt=none`: never show a page.
    pub prompt_none: bool,
    /// `prompt=login` or `select_account`.
    pub force_login: bool,
    /// `prompt=consent`.
    pub force_consent: bool,
    /// `max_age`, in seconds.
    pub max_age_s: Option<i64>,
}

/// What an authorize request leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Send the app this authorization code.
    Code(String),
    /// Send the app this error.
    Error(AuthError),
    /// Send the browser to the web app to handle this interaction.
    Interaction(String),
}

/// Where to send the browser after an authorize request or an interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completed {
    /// The URI to go to.
    pub redirect_to: String,
    /// `query` (redirect) or `form_post` (POST `params` to `redirect_to`).
    pub response_mode: String,
    /// The response parameters.
    pub params: Vec<(String, String)>,
}

/// What the web app shows about a pending interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractionView {
    /// The client id.
    pub client_id: String,
    /// The client's shown name.
    pub client_name: String,
    /// The requested scopes.
    pub scopes: Vec<String>,
    /// Whether the user must sign in again.
    pub force_login: bool,
    /// Whether the user must be asked for consent.
    pub consent_required: bool,
}

/// Why an interaction could not be completed.
#[derive(Debug, thiserror::Error)]
pub enum CompleteError {
    /// The interaction is unknown, expired or already used.
    #[error("interaction not found")]
    NotFound,
    /// The app asked for a fresh sign-in and the session is older than the
    /// interaction. The interaction is kept.
    #[error("the user must sign in again")]
    ReauthenticationRequired,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

impl From<ClientError> for CompleteError {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::NotFound => CompleteError::NotFound,
            ClientError::Db(e) => CompleteError::Db(e),
            other => CompleteError::Db(db::Error::Message(other.to_string())),
        }
    }
}

/// The flow's state: it stores interactions, consents and codes.
pub struct Flow {
    db: Db,
    clients: Arc<Clients>,
    refresh: Refresh,
    issuer: String,
    now: users::Clock,
}

/// An interaction row.
struct Interaction {
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: Option<String>,
    nonce: Option<String>,
    code_challenge: Option<String>,
    response_mode: String,
    force_login: bool,
    force_consent: bool,
    created_at: i64,
}

const INTERACTION_COLUMNS: &str = "client_id, redirect_uri, scope, state, nonce, code_challenge, \
     response_mode, force_login, force_consent, created_at";

fn random_b64<const N: usize>() -> String {
    URL_SAFE_NO_PAD.encode(moss_platform::random::bytes::<N>())
}

/// Whether `stored` names every scope in `wanted` (both space separated).
fn covers(stored: &str, wanted: &str) -> bool {
    let have: Vec<&str> = stored.split_whitespace().collect();
    wanted.split_whitespace().all(|s| have.contains(&s))
}

fn is_pkce_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~".contains(c)
}

impl Flow {
    /// A flow over `db` that looks clients up in `clients`, names `issuer` in
    /// responses and reads time from `now`.
    pub fn new(db: Db, clients: Arc<Clients>, issuer: String, now: users::Clock) -> Flow {
        Flow {
            refresh: Refresh::new(db.clone(), now.clone()),
            db,
            clients,
            issuer,
            now,
        }
    }

    /// Stage 1: the client exists and `req.redirect_uri` is one of its
    /// redirect URIs, byte for byte.
    pub async fn trust(&self, req: &AuthRequest) -> Result<Client, Untrusted> {
        let client = match self.clients.get(&req.client_id).await {
            Ok(client) => client,
            Err(ClientError::NotFound) => return Err(Untrusted::UnknownClient),
            Err(ClientError::Db(e)) => return Err(Untrusted::Db(e)),
            Err(other) => return Err(Untrusted::Db(db::Error::Message(other.to_string()))),
        };
        if !client.redirect_uris.contains(&req.redirect_uri) {
            return Err(Untrusted::RedirectNotRegistered);
        }
        Ok(client)
    }

    /// Stage 2: the rest of the request. An error goes back to the app.
    pub fn check(client: &Client, req: &AuthRequest) -> Result<Checked, AuthError> {
        if req.request.is_some() {
            return Err(auth_error(
                "request_not_supported",
                "request objects are not supported",
            ));
        }
        if req.request_uri.is_some() {
            return Err(auth_error(
                "request_uri_not_supported",
                "request_uri is not supported",
            ));
        }
        if req.response_type.as_deref() != Some("code") {
            return Err(auth_error(
                "unsupported_response_type",
                "response_type must be code",
            ));
        }
        let response_mode = match req.response_mode.as_deref() {
            None => "query",
            Some(m @ ("query" | "form_post")) => m,
            Some(_) => {
                return Err(auth_error(
                    "invalid_request",
                    "response_mode must be query or form_post",
                ))
            }
        };
        let requested = req.scope.as_deref().unwrap_or("");
        if !requested.split_whitespace().any(|s| s == "openid") {
            return Err(auth_error("invalid_scope", "scope must include openid"));
        }
        let scope = Scope::parse_list(requested)
            .into_iter()
            .map(Scope::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        match req.code_challenge_method.as_deref() {
            None | Some("S256") => {}
            Some(_) => {
                return Err(auth_error(
                    "invalid_request",
                    "code_challenge_method must be S256",
                ))
            }
        }
        if let Some(challenge) = req.code_challenge.as_deref() {
            if req.code_challenge_method.is_none() {
                return Err(auth_error(
                    "invalid_request",
                    "code_challenge needs code_challenge_method=S256",
                ));
            }
            if !(43..=128).contains(&challenge.len()) || !challenge.chars().all(is_pkce_char) {
                return Err(auth_error(
                    "invalid_request",
                    "code_challenge must be 43 to 128 characters of A-Z a-z 0-9 - . _ ~",
                ));
            }
        } else if client.require_pkce {
            return Err(auth_error(
                "invalid_request",
                "PKCE (S256) is required for this client",
            ));
        }
        let (mut none, mut login, mut consent) = (false, false, false);
        if let Some(prompt) = req.prompt.as_deref() {
            let mut count = 0;
            for value in prompt.split_whitespace() {
                count += 1;
                match value {
                    "none" => none = true,
                    "login" | "select_account" => login = true,
                    "consent" => consent = true,
                    other => {
                        return Err(auth_error(
                            "invalid_request",
                            format!("unknown prompt value {other}"),
                        ))
                    }
                }
            }
            if none && count > 1 {
                return Err(auth_error(
                    "invalid_request",
                    "prompt=none cannot be combined with other values",
                ));
            }
        }
        let max_age_s = match req.max_age.as_deref() {
            None => None,
            Some(text) => match text.parse::<i64>() {
                Ok(n) if n >= 0 && text.bytes().all(|b| b.is_ascii_digit()) => Some(n),
                _ => {
                    return Err(auth_error(
                        "invalid_request",
                        "max_age must be a non-negative number of seconds",
                    ))
                }
            },
        };
        for (name, value) in [("state", &req.state), ("nonce", &req.nonce)] {
            if value.as_ref().is_some_and(|v| v.len() > MAX_OPAQUE_BYTES) {
                return Err(auth_error(
                    "invalid_request",
                    format!("{name} must be at most {MAX_OPAQUE_BYTES} bytes"),
                ));
            }
        }
        Ok(Checked {
            redirect_uri: req.redirect_uri.clone(),
            scope,
            state: req.state.clone(),
            nonce: req.nonce.clone(),
            code_challenge: req.code_challenge.clone(),
            response_mode: response_mode.to_string(),
            prompt_none: none,
            force_login: login,
            force_consent: consent,
            max_age_s,
        })
    }

    /// Decides what a checked request leads to. `session` is the signed-in
    /// user and session, if any; `user_role_ids` are that user's roles.
    pub async fn decide(
        &self,
        client: &Client,
        checked: &Checked,
        session: Option<(users::User, users::AuthSession)>,
        user_role_ids: &[String],
    ) -> Result<Outcome, db::Error> {
        let now = (self.now)();
        let session = session.filter(|(user, _)| !user.disabled);
        let mut needs_login = session.is_none();
        let mut forced = false;
        if let Some((_, s)) = &session {
            // A sign-in time after now is not fresh either.
            let too_old = checked
                .max_age_s
                .is_some_and(|m| !s.signed_in_at.within_ms_before(now, m.saturating_mul(1000)));
            if checked.force_login || too_old {
                needs_login = true;
                forced = true;
            }
        }
        let mut needs_consent = false;
        if let Some((user, _)) = &session {
            if !claims::allowed(client, user, user_role_ids) {
                return Ok(Outcome::Error(auth_error(
                    "access_denied",
                    "the user may not sign in to this app",
                )));
            }
            if !client.skip_consent {
                needs_consent = checked.force_consent
                    || !self
                        .has_consent(&user.id, &client.id, &checked.scope)
                        .await?;
            }
        }
        if checked.prompt_none {
            if needs_login {
                return Ok(Outcome::Error(auth_error(
                    "login_required",
                    "the user is not signed in",
                )));
            }
            if needs_consent {
                return Ok(Outcome::Error(auth_error(
                    "consent_required",
                    "the user has not agreed to share this data with the app",
                )));
            }
        }
        if !needs_login && !needs_consent {
            if let Some((user, s)) = &session {
                let code = self
                    .issue_code(
                        client,
                        &user.id,
                        &checked.redirect_uri,
                        &checked.scope,
                        checked.nonce.as_deref(),
                        checked.code_challenge.as_deref(),
                        s.signed_in_at,
                    )
                    .await?;
                return Ok(Outcome::Code(code));
            }
        }
        let id = moss_platform::random::hex(16);
        self.db
            .query(
                "INSERT INTO oidc_interactions (id, client_id, redirect_uri, scope, state, nonce, \
                 code_challenge, response_mode, force_login, force_consent, created_at, expires_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id.clone())
            .bind(client.id.clone())
            .bind(checked.redirect_uri.clone())
            .bind(checked.scope.clone())
            .bind(checked.state.clone())
            .bind(checked.nonce.clone())
            .bind(checked.code_challenge.clone())
            .bind(checked.response_mode.clone())
            .bind(forced)
            .bind(checked.force_consent)
            .bind(now.0)
            .bind(now.0 + INTERACTION_TTL_MS)
            .execute(&self.db)
            .await?;
        Ok(Outcome::Interaction(id))
    }

    async fn has_consent(
        &self,
        user_id: &str,
        client_id: &str,
        scope: &str,
    ) -> Result<bool, db::Error> {
        Ok(match self.consent_scope(user_id, client_id).await? {
            Some(stored) => covers(&stored, scope),
            None => false,
        })
    }

    async fn consent_scope(
        &self,
        user_id: &str,
        client_id: &str,
    ) -> Result<Option<String>, db::Error> {
        let row = self
            .db
            .query("SELECT scope FROM oidc_consents WHERE user_id = ? AND client_id = ?")
            .bind(user_id.to_string())
            .bind(client_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        row.map(|r| r.get("scope")).transpose()
    }

    async fn touch_consent(&self, user_id: &str, client_id: &str) -> Result<(), db::Error> {
        self.db
            .query("UPDATE oidc_consents SET last_used_at = ? WHERE user_id = ? AND client_id = ?")
            .bind((self.now)().0)
            .bind(user_id.to_string())
            .bind(client_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

impl Flow {
    /// Stores a new authorization code and returns its text. The code works
    /// for [`CODE_TTL_MS`]; only its hash is stored. The user's consent for
    /// the client, when there is one, is marked as used. The code starts a
    /// new token family; its id is stored with the code.
    #[allow(clippy::too_many_arguments)]
    pub async fn issue_code(
        &self,
        client: &Client,
        user_id: &str,
        redirect_uri: &str,
        scope: &str,
        nonce: Option<&str>,
        code_challenge: Option<&str>,
        auth_time: Timestamp,
    ) -> Result<String, db::Error> {
        let code = random_b64::<32>();
        let now = (self.now)().0;
        let family_id = random_b64::<16>();
        self.db
            .query(
                "INSERT INTO oidc_auth_codes (code_hash, client_id, user_id, redirect_uri, scope, \
                 nonce, code_challenge, auth_time, created_at, expires_at, family_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(users::hash_token(&code))
            .bind(client.id.clone())
            .bind(user_id.to_string())
            .bind(redirect_uri.to_string())
            .bind(scope.to_string())
            .bind(nonce.map(str::to_string))
            .bind(code_challenge.map(str::to_string))
            .bind(auth_time.0)
            .bind(now)
            .bind(now + CODE_TTL_MS)
            .bind(family_id)
            .execute(&self.db)
            .await?;
        self.touch_consent(user_id, &client.id).await?;
        Ok(code)
    }

    async fn load_interaction(&self, id: &str) -> Result<Option<Interaction>, db::Error> {
        let row = self
            .db
            .query(&format!(
                "SELECT {INTERACTION_COLUMNS} FROM oidc_interactions WHERE id = ? AND expires_at > ?"
            ))
            .bind(id.to_string())
            .bind((self.now)().0)
            .fetch_optional(&self.db)
            .await?;
        row.map(|r| {
            Ok(Interaction {
                client_id: r.get("client_id")?,
                redirect_uri: r.get("redirect_uri")?,
                scope: r.get("scope")?,
                state: r.get("state")?,
                nonce: r.get("nonce")?,
                code_challenge: r.get("code_challenge")?,
                response_mode: r.get("response_mode")?,
                force_login: r.get("force_login")?,
                force_consent: r.get("force_consent")?,
                created_at: r.get("created_at")?,
            })
        })
        .transpose()
    }

    /// What the web app shows for interaction `id`, or `None` when it is
    /// unknown or expired. `user` is the signed-in user, if any; without one
    /// consent is reported as required unless the client skips it.
    pub async fn get_interaction(
        &self,
        id: &str,
        user: Option<&users::User>,
    ) -> Result<Option<InteractionView>, db::Error> {
        let Some(i) = self.load_interaction(id).await? else {
            return Ok(None);
        };
        let client = match self.clients.get(&i.client_id).await {
            Ok(client) => client,
            Err(ClientError::NotFound) => return Ok(None),
            Err(ClientError::Db(e)) => return Err(e),
            Err(other) => return Err(db::Error::Message(other.to_string())),
        };
        let consent_required = if client.skip_consent {
            false
        } else if i.force_consent {
            true
        } else if let Some(user) = user {
            !self.has_consent(&user.id, &client.id, &i.scope).await?
        } else {
            true
        };
        Ok(Some(InteractionView {
            client_id: client.id,
            client_name: client.name,
            scopes: i.scope.split_whitespace().map(str::to_string).collect(),
            force_login: i.force_login,
            consent_required,
        }))
    }

    /// Finishes interaction `id` for `user` and returns where to send the
    /// browser. The interaction is single use, except that
    /// [`CompleteError::ReauthenticationRequired`] keeps it.
    pub async fn complete(
        &self,
        id: &str,
        user: &users::User,
        session: &users::AuthSession,
        user_role_ids: &[String],
        approve: bool,
    ) -> Result<Completed, CompleteError> {
        let Some(i) = self.load_interaction(id).await? else {
            return Err(CompleteError::NotFound);
        };
        // The sign-in must fall after the interaction began and not after now.
        let reauthenticated = (i.created_at..=(self.now)().0).contains(&session.signed_in_at.0);
        if i.force_login && !reauthenticated {
            return Err(CompleteError::ReauthenticationRequired);
        }
        let client = self.clients.get(&i.client_id).await?;
        let deleted = self
            .db
            .query("DELETE FROM oidc_interactions WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        if deleted == 0 {
            return Err(CompleteError::NotFound);
        }
        let denied = |description: &str| {
            self.error_redirect(
                &i.redirect_uri,
                &i.response_mode,
                &auth_error("access_denied", description),
                i.state.as_deref(),
            )
        };
        if !claims::allowed(&client, user, user_role_ids) {
            return Ok(denied("the user may not sign in to this app"));
        }
        if !approve {
            return Ok(denied("the user declined"));
        }
        if !client.skip_consent {
            let now = (self.now)().0;
            let scope = match self.consent_scope(&user.id, &client.id).await? {
                Some(old) => {
                    let mut all: Vec<&str> = old.split_whitespace().collect();
                    for s in i.scope.split_whitespace() {
                        if !all.contains(&s) {
                            all.push(s);
                        }
                    }
                    all.join(" ")
                }
                None => i.scope.clone(),
            };
            self.db
                .query(
                    "INSERT INTO oidc_consents (user_id, client_id, scope, granted_at, last_used_at) \
                     VALUES (?, ?, ?, ?, ?) \
                     ON CONFLICT (user_id, client_id) DO UPDATE SET scope = excluded.scope, \
                     granted_at = excluded.granted_at, last_used_at = excluded.last_used_at",
                )
                .bind(user.id.clone())
                .bind(client.id.clone())
                .bind(scope)
                .bind(now)
                .bind(now)
                .execute(&self.db)
                .await?;
        }
        let code = self
            .issue_code(
                &client,
                &user.id,
                &i.redirect_uri,
                &i.scope,
                i.nonce.as_deref(),
                i.code_challenge.as_deref(),
                session.signed_in_at,
            )
            .await?;
        Ok(self.code_redirect(&i.redirect_uri, &i.response_mode, &code, i.state.as_deref()))
    }

    /// The response that carries authorization code `code` to the app.
    pub fn code_redirect(
        &self,
        redirect_uri: &str,
        response_mode: &str,
        code: &str,
        state: Option<&str>,
    ) -> Completed {
        let mut params = vec![("code".to_string(), code.to_string())];
        if let Some(state) = state {
            params.push(("state".to_string(), state.to_string()));
        }
        params.push(("iss".to_string(), self.issuer.clone()));
        redirect(redirect_uri, response_mode, params)
    }

    /// The response that carries `error` to the app.
    pub fn error_redirect(
        &self,
        redirect_uri: &str,
        response_mode: &str,
        error: &AuthError,
        state: Option<&str>,
    ) -> Completed {
        let mut params = vec![
            ("error".to_string(), error.error.to_string()),
            ("error_description".to_string(), error.description.clone()),
        ];
        if let Some(state) = state {
            params.push(("state".to_string(), state.to_string()));
        }
        params.push(("iss".to_string(), self.issuer.clone()));
        redirect(redirect_uri, response_mode, params)
    }
}

/// Builds the response for `params`. `query` appends them to the redirect
/// URI's query; `form_post` leaves the URI alone and the caller POSTs
/// `params` to it. `params` is returned in both cases.
pub fn redirect(
    redirect_uri: &str,
    response_mode: &str,
    params: Vec<(String, String)>,
) -> Completed {
    let redirect_to = if response_mode == "form_post" {
        redirect_uri.to_string()
    } else {
        match url::Url::parse(redirect_uri) {
            Ok(mut url) => {
                url.query_pairs_mut()
                    .extend_pairs(params.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                url.to_string()
            }
            Err(_) => redirect_uri.to_string(),
        }
    };
    Completed {
        redirect_to,
        response_mode: response_mode.to_string(),
        params,
    }
}

/// Why a code could not be redeemed.
#[derive(Debug, thiserror::Error)]
pub enum GrantError {
    /// The code, redirect URI or PKCE verifier is not acceptable.
    #[error("invalid_grant: {0}")]
    InvalidGrant(&'static str),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// What a redeemed authorization code stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redeemed {
    /// The user the code was issued for.
    pub user_id: String,
    /// The granted scopes, space separated.
    pub scope: String,
    /// The `nonce` of the authorize request.
    pub nonce: Option<String>,
    /// When the user signed in.
    pub auth_time: Timestamp,
    /// The refresh token family of this sign-in.
    pub family_id: String,
}

/// The longest authorization code accepted, in bytes.
const MAX_CODE_BYTES: usize = 128;

impl Flow {
    /// The current time, from the flow's clock.
    pub fn now(&self) -> Timestamp {
        (self.now)()
    }

    /// Redeems authorization code `code` for `client_id` (RFC 6749 4.1.3).
    /// The code works once: it is claimed before anything else is checked, so
    /// a failed attempt also uses it up. `redirect_uri` must equal the one of
    /// the authorize request. When the request had a PKCE challenge,
    /// `code_verifier` must match it; otherwise none may be given.
    pub async fn redeem_code(
        &self,
        code: &str,
        client_id: &str,
        redirect_uri: Option<&str>,
        code_verifier: Option<&str>,
    ) -> Result<Redeemed, GrantError> {
        const BAD_CODE: GrantError = GrantError::InvalidGrant("invalid, used or expired code");
        if code.is_empty() || code.len() > MAX_CODE_BYTES {
            return Err(BAD_CODE);
        }
        let hash = users::hash_token(code);
        let now = (self.now)().0;
        let claimed = self
            .db
            .query(
                "UPDATE oidc_auth_codes SET used_at = ? \
                 WHERE code_hash = ? AND used_at IS NULL AND expires_at > ?",
            )
            .bind(now)
            .bind(hash.clone())
            .bind(now)
            .execute(&self.db)
            .await?;
        if claimed == 0 {
            // A code used a second time revokes the tokens it issued. Known
            // narrow race: a reuse that lands between the first claim and the
            // first refresh token insert revokes nothing.
            let row = self
                .db
                .query("SELECT family_id, used_at FROM oidc_auth_codes WHERE code_hash = ?")
                .bind(hash)
                .fetch_optional(&self.db)
                .await?;
            if let Some(row) = row {
                let used: Option<i64> = row.get("used_at")?;
                let family: Option<String> = row.get("family_id")?;
                if let (Some(_), Some(family)) = (used, family) {
                    self.refresh.revoke_family(&family).await?;
                }
            }
            return Err(BAD_CODE);
        }
        let row = self
            .db
            .query(
                "SELECT client_id, user_id, redirect_uri, scope, nonce, code_challenge, auth_time, \
                 family_id FROM oidc_auth_codes WHERE code_hash = ?",
            )
            .bind(hash)
            .fetch_one(&self.db)
            .await?;
        let stored_client: String = row.get("client_id")?;
        let stored_redirect: String = row.get("redirect_uri")?;
        let challenge: Option<String> = row.get("code_challenge")?;
        if stored_client != client_id {
            return Err(GrantError::InvalidGrant(
                "the code was issued to another client",
            ));
        }
        if redirect_uri != Some(stored_redirect.as_str()) {
            return Err(GrantError::InvalidGrant(
                "redirect_uri does not match the authorization request",
            ));
        }
        match (challenge, code_verifier) {
            (Some(challenge), Some(verifier)) => {
                if !(43..=128).contains(&verifier.len()) || !verifier.chars().all(is_pkce_char) {
                    return Err(GrantError::InvalidGrant("malformed code_verifier"));
                }
                let computed = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
                if !bool::from(computed.as_bytes().ct_eq(challenge.as_bytes())) {
                    return Err(GrantError::InvalidGrant("code_verifier does not match"));
                }
            }
            (Some(_), None) => return Err(GrantError::InvalidGrant("code_verifier is required")),
            (None, Some(_)) => {
                return Err(GrantError::InvalidGrant(
                    "code_verifier given but the request had no code_challenge",
                ))
            }
            (None, None) => {}
        }
        Ok(Redeemed {
            user_id: row.get("user_id")?,
            scope: row.get("scope")?,
            nonce: row.get("nonce")?,
            auth_time: Timestamp(row.get("auth_time")?),
            family_id: row.get::<Option<String>>("family_id")?.unwrap_or_default(),
        })
    }

    /// Deletes expired interactions and, a day later, expired codes (they
    /// are kept to notice reuse). Returns how many rows went.
    pub async fn cleanup(&self) -> Result<u64, db::Error> {
        let now = (self.now)().0;
        let mut n = 0;
        for (sql, keep) in [
            (
                "DELETE FROM oidc_interactions WHERE expires_at < ?",
                KEEP_EXPIRED_MS,
            ),
            (
                "DELETE FROM oidc_auth_codes WHERE expires_at < ?",
                KEEP_CODES_MS,
            ),
        ] {
            n += self
                .db
                .query(sql)
                .bind(now - keep)
                .execute(&self.db)
                .await?;
        }
        Ok(n)
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod flow_tests;
