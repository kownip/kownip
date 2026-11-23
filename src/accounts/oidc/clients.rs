//! OIDC clients: the apps an administrator lets sign in through moss. A client
//! has redirect URIs (matched exactly later), optional secrets (stored only as
//! SHA-256 hashes) and an optional list of roles allowed to use it.

use std::collections::{BTreeSet, HashMap};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use subtle::ConstantTimeEq as _;

use crate::accounts::users;
use crate::platform::db::{self, Db};
use crate::timestamp::Timestamp;

/// The most redirect URIs (and the most post-logout URIs) a client has.
pub const MAX_URIS: usize = 20;
/// The most secrets a client keeps.
pub const MAX_SECRETS: usize = 20;
/// The access token lifetime when the input gives none, in seconds.
pub const DEFAULT_ACCESS_TTL_S: i64 = 3600;
/// The shortest access token lifetime, in seconds.
pub const MIN_ACCESS_TTL_S: i64 = 60;
/// The longest access token lifetime, in seconds.
pub const MAX_ACCESS_TTL_S: i64 = 86_400;
/// The refresh token lifetime when the input gives none, in seconds.
pub const DEFAULT_REFRESH_TTL_S: i64 = 30 * 86_400;
/// The shortest refresh token lifetime, in seconds.
pub const MIN_REFRESH_TTL_S: i64 = 3600;
/// The longest refresh token lifetime, in seconds.
pub const MAX_REFRESH_TTL_S: i64 = 365 * 86_400;

const MAX_NAME_CHARS: usize = 100;
const MAX_URI_BYTES: usize = 2048;
/// Schemes a native app may never claim.
const FORBIDDEN_SCHEMES: [&str; 6] = ["http", "https", "javascript", "data", "file", "vbscript"];

/// A registered client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// The client id.
    pub id: String,
    /// The shown name.
    pub name: String,
    /// The URIs the app may be sent back to, compared exactly.
    pub redirect_uris: Vec<String>,
    /// The URIs the app may be sent to after sign-out, compared exactly.
    pub post_logout_redirect_uris: Vec<String>,
    /// Whether the app cannot keep a secret. A public client has no secrets.
    pub is_public: bool,
    /// Whether the sign-in must use PKCE. Always true for a public client.
    pub require_pkce: bool,
    /// Whether the consent screen is skipped.
    pub skip_consent: bool,
    /// Whether redirect URIs may use plain http on any host.
    pub allow_http_redirects: bool,
    /// The access token lifetime, in seconds.
    pub access_token_ttl_s: i64,
    /// The refresh token lifetime, in seconds.
    pub refresh_token_ttl_s: i64,
    /// The roles allowed to use the client; empty means every user.
    pub role_ids: Vec<String>,
    /// When the client was created.
    pub created_at: Timestamp,
    /// When the client last changed.
    pub updated_at: Timestamp,
}

/// What an administrator sends to create or replace a client.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// The shown name.
    pub name: String,
    /// The redirect URIs.
    pub redirect_uris: Vec<String>,
    /// The post-logout redirect URIs.
    pub post_logout_redirect_uris: Vec<String>,
    /// Whether the app is a public client.
    pub is_public: bool,
    /// Whether the sign-in must use PKCE.
    pub require_pkce: bool,
    /// Whether the consent screen is skipped.
    pub skip_consent: bool,
    /// Whether redirect URIs may use plain http on any host.
    pub allow_http_redirects: bool,
    /// The access token lifetime, or the default.
    pub access_token_ttl_s: Option<i64>,
    /// The refresh token lifetime, or the default.
    pub refresh_token_ttl_s: Option<i64>,
    /// The roles allowed to use the client; empty means every user.
    pub role_ids: Vec<String>,
}

/// A client secret as listed: never the secret itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretInfo {
    /// The secret's id.
    pub id: String,
    /// The first characters of the secret, to tell secrets apart.
    pub prefix: String,
    /// When the secret was created.
    pub created_at: Timestamp,
    /// When the secret last passed a check, if ever.
    pub last_used_at: Option<Timestamp>,
}

/// A secret just created. The text is shown once and not stored.
#[derive(Clone)]
pub struct NewSecret {
    /// The stored facts about the secret.
    pub info: SecretInfo,
    /// The secret text.
    pub secret: String,
}

impl std::fmt::Debug for NewSecret {
    /// Leaves the secret text out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewSecret")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

/// A client error.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// An input field breaks a rule.
    #[error("{field}: {message}")]
    Invalid {
        /// The JSON name of the field.
        field: &'static str,
        /// What is wrong.
        message: String,
    },
    /// The client does not exist.
    #[error("oidc: client not found")]
    NotFound,
    /// The secret does not exist.
    #[error("oidc: secret not found")]
    SecretNotFound,
    /// A secret was asked of a public client.
    #[error("oidc: a public client has no secrets")]
    PublicClient,
    /// The client already has the most secrets.
    #[error("oidc: a client keeps at most 20 secrets")]
    TooManySecrets,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

impl From<users::Error> for ClientError {
    fn from(e: users::Error) -> Self {
        match e {
            users::Error::Db(e) => ClientError::Db(e),
            other => ClientError::Db(db::Error::Message(other.to_string())),
        }
    }
}

fn invalid(field: &'static str, message: impl Into<String>) -> ClientError {
    ClientError::Invalid {
        field,
        message: message.into(),
    }
}

/// An [`Input`] that passed [`validate`].
struct Normalized {
    name: String,
    redirect_uris: Vec<String>,
    post_logout_redirect_uris: Vec<String>,
    is_public: bool,
    require_pkce: bool,
    skip_consent: bool,
    allow_http_redirects: bool,
    access_token_ttl_s: i64,
    refresh_token_ttl_s: i64,
    role_ids: Vec<String>,
}

/// Checks `input` and returns its stored form. `known_role_ids` are the
/// roles that exist.
fn validate(input: &Input, known_role_ids: &BTreeSet<String>) -> Result<Normalized, ClientError> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(invalid(
            "name",
            format!("must be 1 to {MAX_NAME_CHARS} characters"),
        ));
    }
    let redirect_uris = check_uris(
        "redirect_uris",
        &input.redirect_uris,
        1,
        input.allow_http_redirects,
    )?;
    let post_logout_redirect_uris = check_uris(
        "post_logout_redirect_uris",
        &input.post_logout_redirect_uris,
        0,
        input.allow_http_redirects,
    )?;
    let access_token_ttl_s = ttl(
        "access_token_ttl_s",
        input.access_token_ttl_s,
        DEFAULT_ACCESS_TTL_S,
        MIN_ACCESS_TTL_S,
        MAX_ACCESS_TTL_S,
    )?;
    let refresh_token_ttl_s = ttl(
        "refresh_token_ttl_s",
        input.refresh_token_ttl_s,
        DEFAULT_REFRESH_TTL_S,
        MIN_REFRESH_TTL_S,
        MAX_REFRESH_TTL_S,
    )?;
    let role_ids: BTreeSet<String> = input.role_ids.iter().cloned().collect();
    if let Some(unknown) = role_ids.iter().find(|id| !known_role_ids.contains(*id)) {
        return Err(invalid("role_ids", format!("no role has the id {unknown}")));
    }
    Ok(Normalized {
        name,
        redirect_uris,
        post_logout_redirect_uris,
        is_public: input.is_public,
        require_pkce: input.require_pkce || input.is_public,
        skip_consent: input.skip_consent,
        allow_http_redirects: input.allow_http_redirects,
        access_token_ttl_s,
        refresh_token_ttl_s,
        role_ids: role_ids.into_iter().collect(),
    })
}

fn ttl(
    field: &'static str,
    value: Option<i64>,
    default: i64,
    min: i64,
    max: i64,
) -> Result<i64, ClientError> {
    let value = value.unwrap_or(default);
    if !(min..=max).contains(&value) {
        return Err(invalid(field, format!("must be {min} to {max} seconds")));
    }
    Ok(value)
}

fn check_uris(
    field: &'static str,
    uris: &[String],
    min: usize,
    allow_http: bool,
) -> Result<Vec<String>, ClientError> {
    if uris.len() < min || uris.len() > MAX_URIS {
        return Err(invalid(
            field,
            format!("must hold {min} to {MAX_URIS} URIs"),
        ));
    }
    let mut seen = BTreeSet::new();
    for uri in uris {
        if !seen.insert(uri.as_str()) {
            return Err(invalid(field, format!("{uri} is listed twice")));
        }
        if let Err(why) = check_uri(uri, allow_http) {
            return Err(invalid(field, format!("{uri}: {why}")));
        }
    }
    Ok(uris.to_vec())
}

/// Why `uri` is refused, or `Ok` when it may be a redirect URI.
fn check_uri(uri: &str, allow_http: bool) -> Result<(), String> {
    if uri.len() > MAX_URI_BYTES {
        return Err(format!("longer than {MAX_URI_BYTES} bytes"));
    }
    let url = url::Url::parse(uri).map_err(|e| format!("not a valid URI ({e})"))?;
    if url.fragment().is_some() {
        return Err("must not have a fragment".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not have user info".to_string());
    }
    let scheme = url.scheme();
    match scheme {
        "https" => Ok(()),
        "http" => {
            if allow_http || is_loopback(&url) {
                Ok(())
            } else {
                Err("http is allowed only for localhost and loopback addresses \
                     unless allow_http_redirects is on"
                    .to_string())
            }
        }
        _ => {
            let shaped = scheme.starts_with(|c: char| c.is_ascii_lowercase())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c));
            if FORBIDDEN_SCHEMES.contains(&scheme) || !shaped || !scheme.contains('.') {
                Err(
                    "use https, http on localhost, or a reverse-domain scheme such as \
                     com.example.app:/callback"
                        .to_string(),
                )
            } else {
                Ok(())
            }
        }
    }
}

fn is_loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// A new secret: 32 random bytes as base64url without padding.
fn new_secret(now: Timestamp) -> Result<NewSecret, ClientError> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| db::Error::Message(format!("read secret: {e}")))?;
    let secret = URL_SAFE_NO_PAD.encode(bytes);
    let id = users::new_id(16)?;
    Ok(NewSecret {
        info: SecretInfo {
            id,
            prefix: secret.chars().take(4).collect(),
            created_at: now,
            last_used_at: None,
        },
        secret,
    })
}

/// Stores clients, their secrets and their roles.
pub struct Clients {
    db: Db,
    now: users::Clock,
}

const CLIENT_COLUMNS: &str = "id, name, redirect_uris, post_logout_redirect_uris, is_public, \
     require_pkce, skip_consent, allow_http_redirects, access_token_ttl_s, refresh_token_ttl_s, \
     created_at, updated_at";

impl Clients {
    /// Clients over `db`, reading time from `now`.
    pub fn new(db: Db, now: users::Clock) -> Clients {
        Clients { db, now }
    }

    /// Every client, ordered by name then id.
    pub async fn list(&self) -> Result<Vec<Client>, ClientError> {
        let rows = self
            .db
            .query(&format!(
                "SELECT {CLIENT_COLUMNS} FROM oidc_clients ORDER BY name, id"
            ))
            .fetch_all(&self.db)
            .await?;
        let mut roles: HashMap<String, Vec<String>> = HashMap::new();
        let role_rows = self
            .db
            .query("SELECT client_id, role_id FROM oidc_client_roles ORDER BY role_id")
            .fetch_all(&self.db)
            .await?;
        for row in role_rows {
            roles
                .entry(row.get("client_id")?)
                .or_default()
                .push(row.get("role_id")?);
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.get("id")?;
            let role_ids = roles.remove(&id).unwrap_or_default();
            out.push(scan_client(&row, role_ids)?);
        }
        Ok(out)
    }

    /// The client with `id`, or [`ClientError::NotFound`].
    pub async fn get(&self, id: &str) -> Result<Client, ClientError> {
        let row = self
            .db
            .query(&format!(
                "SELECT {CLIENT_COLUMNS} FROM oidc_clients WHERE id = ?"
            ))
            .bind(id.to_string())
            .fetch_optional(&self.db)
            .await?
            .ok_or(ClientError::NotFound)?;
        let roles = self
            .db
            .query("SELECT role_id FROM oidc_client_roles WHERE client_id = ? ORDER BY role_id")
            .bind(id.to_string())
            .fetch_all(&self.db)
            .await?;
        let mut role_ids = Vec::with_capacity(roles.len());
        for r in roles {
            role_ids.push(r.get("role_id")?);
        }
        scan_client(&row, role_ids)
    }

    async fn known_roles(&self) -> Result<BTreeSet<String>, ClientError> {
        let rows = self
            .db
            .query("SELECT id FROM roles")
            .fetch_all(&self.db)
            .await?;
        let mut out = BTreeSet::new();
        for row in rows {
            out.insert(row.get("id")?);
        }
        Ok(out)
    }

    /// Creates a client. A confidential client also gets its first secret,
    /// returned here once.
    pub async fn create(&self, input: Input) -> Result<(Client, Option<NewSecret>), ClientError> {
        let n = validate(&input, &self.known_roles().await?)?;
        let id = users::new_id(16)?;
        let now = (self.now)();
        let secret = if n.is_public {
            None
        } else {
            Some(new_secret(now)?)
        };
        let mut tx = self.db.begin().await?;
        tx.execute(
            tx.query(
                "INSERT INTO oidc_clients (id, name, redirect_uris, post_logout_redirect_uris, \
                 is_public, require_pkce, skip_consent, allow_http_redirects, \
                 access_token_ttl_s, refresh_token_ttl_s, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id.clone())
            .bind(n.name.clone())
            .bind(json_list(&n.redirect_uris))
            .bind(json_list(&n.post_logout_redirect_uris))
            .bind(n.is_public)
            .bind(n.require_pkce)
            .bind(n.skip_consent)
            .bind(n.allow_http_redirects)
            .bind(n.access_token_ttl_s)
            .bind(n.refresh_token_ttl_s)
            .bind(now.0)
            .bind(now.0),
        )
        .await?;
        for role in &n.role_ids {
            tx.execute(
                tx.query("INSERT INTO oidc_client_roles (client_id, role_id) VALUES (?, ?)")
                    .bind(id.clone())
                    .bind(role.clone()),
            )
            .await?;
        }
        if let Some(secret) = &secret {
            insert_secret(&mut tx, &id, secret).await?;
        }
        tx.commit().await?;
        Ok((self.get(&id).await?, secret))
    }

    /// Replaces every field of client `id`. Becoming public deletes its
    /// secrets.
    pub async fn update(&self, id: &str, input: Input) -> Result<Client, ClientError> {
        let n = validate(&input, &self.known_roles().await?)?;
        let now = (self.now)();
        let mut tx = self.db.begin().await?;
        let changed = tx
            .execute(
                tx.query(
                    "UPDATE oidc_clients SET name = ?, redirect_uris = ?, \
                     post_logout_redirect_uris = ?, is_public = ?, require_pkce = ?, \
                     skip_consent = ?, allow_http_redirects = ?, access_token_ttl_s = ?, \
                     refresh_token_ttl_s = ?, updated_at = ? WHERE id = ?",
                )
                .bind(n.name.clone())
                .bind(json_list(&n.redirect_uris))
                .bind(json_list(&n.post_logout_redirect_uris))
                .bind(n.is_public)
                .bind(n.require_pkce)
                .bind(n.skip_consent)
                .bind(n.allow_http_redirects)
                .bind(n.access_token_ttl_s)
                .bind(n.refresh_token_ttl_s)
                .bind(now.0)
                .bind(id.to_string()),
            )
            .await?;
        if changed == 0 {
            return Err(ClientError::NotFound);
        }
        tx.execute(
            tx.query("DELETE FROM oidc_client_roles WHERE client_id = ?")
                .bind(id.to_string()),
        )
        .await?;
        for role in &n.role_ids {
            tx.execute(
                tx.query("INSERT INTO oidc_client_roles (client_id, role_id) VALUES (?, ?)")
                    .bind(id.to_string())
                    .bind(role.clone()),
            )
            .await?;
        }
        if n.is_public {
            tx.execute(
                tx.query("DELETE FROM oidc_client_secrets WHERE client_id = ?")
                    .bind(id.to_string()),
            )
            .await?;
        }
        // A changed role list can lock users out of the app: end their tokens.
        super::refresh::revoke_unqualified(&mut tx, now.0, None, Some(id)).await?;
        tx.commit().await?;
        self.get(id).await
    }

    /// Deletes client `id` with its secrets, role rows, interactions, consents
    /// authorization codes and refresh tokens.
    pub async fn delete(&self, id: &str) -> Result<(), ClientError> {
        let mut tx = self.db.begin().await?;
        let n = tx
            .execute(
                tx.query("DELETE FROM oidc_clients WHERE id = ?")
                    .bind(id.to_string()),
            )
            .await?;
        if n == 0 {
            return Err(ClientError::NotFound);
        }
        for statement in [
            "DELETE FROM oidc_client_secrets WHERE client_id = ?",
            "DELETE FROM oidc_client_roles WHERE client_id = ?",
            "DELETE FROM oidc_interactions WHERE client_id = ?",
            "DELETE FROM oidc_consents WHERE client_id = ?",
            "DELETE FROM oidc_auth_codes WHERE client_id = ?",
            "DELETE FROM oidc_refresh_tokens WHERE client_id = ?",
        ] {
            tx.execute(tx.query(statement).bind(id.to_string())).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn require_client(&self, id: &str) -> Result<Client, ClientError> {
        self.get(id).await
    }

    /// The secrets of client `id`, oldest first. Never the secret text.
    pub async fn list_secrets(&self, id: &str) -> Result<Vec<SecretInfo>, ClientError> {
        self.require_client(id).await?;
        let rows = self
            .db
            .query(
                "SELECT id, prefix, created_at, last_used_at FROM oidc_client_secrets \
                 WHERE client_id = ? ORDER BY created_at, id",
            )
            .bind(id.to_string())
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(SecretInfo {
                    id: row.get("id")?,
                    prefix: row.get("prefix")?,
                    created_at: Timestamp(row.get("created_at")?),
                    last_used_at: row.get::<Option<i64>>("last_used_at")?.map(Timestamp),
                })
            })
            .collect()
    }

    /// Adds a secret to client `id` and returns it once.
    pub async fn add_secret(&self, id: &str) -> Result<NewSecret, ClientError> {
        let client = self.require_client(id).await?;
        if client.is_public {
            return Err(ClientError::PublicClient);
        }
        if self.list_secrets(id).await?.len() >= MAX_SECRETS {
            return Err(ClientError::TooManySecrets);
        }
        let secret = new_secret((self.now)())?;
        let mut tx = self.db.begin().await?;
        insert_secret(&mut tx, id, &secret).await?;
        tx.commit().await?;
        Ok(secret)
    }

    /// Deletes secret `secret_id` of client `id`.
    pub async fn delete_secret(&self, id: &str, secret_id: &str) -> Result<(), ClientError> {
        self.require_client(id).await?;
        let n = self
            .db
            .query("DELETE FROM oidc_client_secrets WHERE id = ? AND client_id = ?")
            .bind(secret_id.to_string())
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(ClientError::SecretNotFound);
        }
        Ok(())
    }

    /// Whether `secret` is a current secret of client `client_id`. A match
    /// sets the secret's `last_used_at`. An unknown client or secret is
    /// `Ok(false)`.
    pub async fn check_secret(&self, client_id: &str, secret: &str) -> Result<bool, ClientError> {
        let hash = users::hash_token(secret);
        let row = self
            .db
            .query(
                "SELECT id, secret_hash FROM oidc_client_secrets \
                 WHERE secret_hash = ? AND client_id = ?",
            )
            .bind(hash.clone())
            .bind(client_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let stored: String = row.get("secret_hash")?;
        if !bool::from(stored.as_bytes().ct_eq(hash.as_bytes())) {
            return Ok(false);
        }
        let id: String = row.get("id")?;
        self.db
            .query("UPDATE oidc_client_secrets SET last_used_at = ? WHERE id = ?")
            .bind((self.now)().0)
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(true)
    }
}

async fn insert_secret(
    tx: &mut db::Tx,
    client_id: &str,
    secret: &NewSecret,
) -> Result<(), ClientError> {
    tx.execute(
        tx.query(
            "INSERT INTO oidc_client_secrets (id, client_id, secret_hash, prefix, created_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(secret.info.id.clone())
        .bind(client_id.to_string())
        .bind(users::hash_token(&secret.secret))
        .bind(secret.info.prefix.clone())
        .bind(secret.info.created_at.0),
    )
    .await?;
    Ok(())
}

fn json_list(items: &[String]) -> String {
    serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string())
}

fn parse_list(column: &str, text: &str) -> Result<Vec<String>, ClientError> {
    serde_json::from_str(text)
        .map_err(|e| db::Error::Message(format!("oidc_clients.{column}: {e}")).into())
}

fn scan_client(row: &db::Row, role_ids: Vec<String>) -> Result<Client, ClientError> {
    let redirect: String = row.get("redirect_uris")?;
    let post_logout: String = row.get("post_logout_redirect_uris")?;
    Ok(Client {
        id: row.get("id")?,
        name: row.get("name")?,
        redirect_uris: parse_list("redirect_uris", &redirect)?,
        post_logout_redirect_uris: parse_list("post_logout_redirect_uris", &post_logout)?,
        is_public: row.get("is_public")?,
        require_pkce: row.get("require_pkce")?,
        skip_consent: row.get("skip_consent")?,
        allow_http_redirects: row.get("allow_http_redirects")?,
        access_token_ttl_s: row.get("access_token_ttl_s")?,
        refresh_token_ttl_s: row.get("refresh_token_ttl_s")?,
        role_ids,
        created_at: Timestamp(row.get("created_at")?),
        updated_at: Timestamp(row.get("updated_at")?),
    })
}

#[cfg(test)]
#[path = "clients_tests.rs"]
mod clients_tests;
