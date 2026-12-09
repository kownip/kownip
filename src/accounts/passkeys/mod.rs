//! Passkeys: WebAuthn credentials a user signs in with instead of a password.
//! The service stores each credential, runs the registration and the
//! username-less (discoverable) sign-in ceremonies, and lists, renames and
//! deletes passkeys. HTTP routes sit on top of it elsewhere.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};
use webauthn_rs_proto::ResidentKeyRequirement;

use super::{auth, users};
use crate::platform::config::publicurl::PublicUrl;
use crate::platform::db::{self, Db, Row};
use crate::platform::random;
use crate::platform::ratelimit::SlidingWindow;
use crate::timestamp::Timestamp;

/// The longest passkey name, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// How long a started ceremony stays valid, in milliseconds.
pub const CEREMONY_TTL_MS: i64 = 5 * 60 * 1000;
/// How many ceremonies of one kind, registration or sign-in, may be in
/// progress at once.
pub const MAX_CEREMONIES: usize = 10_000;
/// How many sign-ins one client address may start per [`LOGIN_START_WINDOW`].
pub const LOGIN_STARTS_PER_WINDOW: usize = 20;
/// The window of [`LOGIN_STARTS_PER_WINDOW`].
pub const LOGIN_START_WINDOW: Duration = Duration::from_secs(60);

/// A stored passkey as clients see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The passkey id.
    pub id: String,
    /// The owning user.
    pub user_id: String,
    /// The name the user gave it.
    pub name: String,
    /// When it was registered.
    pub created_at: Timestamp,
    /// When it last signed in, if it ever did.
    pub last_used_at: Option<Timestamp>,
    /// Whether the credential may be synced between devices.
    pub backup_eligible: bool,
    /// Whether the credential is currently backed up.
    pub backup_state: bool,
}

/// A passkeys error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server has no usable public address, so passkeys are off.
    #[error(
        "passkeys: unavailable; KOWNIP_SERVER_PUBLIC_URL must be an https address with a host name"
    )]
    Unavailable,
    /// A name that is empty or too long.
    #[error("passkeys: the name must be 1 to 64 characters")]
    InvalidName,
    /// A ceremony that never existed, ran out of time, or was already used.
    #[error("passkeys: unknown or expired ceremony")]
    UnknownCeremony,
    /// Too many ceremonies are in progress.
    #[error("passkeys: too many sign-in attempts in progress")]
    Busy,
    /// The client address started too many sign-ins; it may start one again
    /// after the wait.
    #[error("passkeys: too many sign-ins started from this address")]
    RateLimited(Duration),
    /// The authenticator response failed verification.
    #[error("passkeys: the authenticator response was rejected: {0}")]
    Rejected(String),
    /// The credential is already registered.
    #[error("passkeys: this passkey is already registered")]
    Exists,
    /// The change would leave the user with no way to sign in.
    #[error("passkeys: it is the last way to sign in")]
    LastSignInMethod,
    /// A passkey that does not exist or belongs to someone else.
    #[error("passkeys: not found")]
    NotFound,
    /// A users error.
    #[error(transparent)]
    Users(#[from] users::Error),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// The result of a passkeys operation.
pub type Result<T> = std::result::Result<T, Error>;

struct Registration {
    user_id: String,
    state: PasskeyRegistration,
}

struct Ceremony<T> {
    pending: T,
    expires_at: i64,
}

/// The started ceremonies of one kind, by id.
struct Ceremonies<T>(Mutex<HashMap<String, Ceremony<T>>>);

impl<T> Ceremonies<T> {
    fn new() -> Ceremonies<T> {
        Ceremonies(Mutex::new(HashMap::new()))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Ceremony<T>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stores a started ceremony and returns its id. Expired ones go first; a
    /// full store reports [`Error::Busy`].
    fn insert(&self, now: i64, pending: T) -> Result<String> {
        let mut map = self.lock();
        map.retain(|_, c| c.expires_at > now);
        if map.len() >= MAX_CEREMONIES {
            return Err(Error::Busy);
        }
        let id = random::hex(16);
        map.insert(
            id.clone(),
            Ceremony {
                pending,
                expires_at: now + CEREMONY_TTL_MS,
            },
        );
        Ok(id)
    }

    /// Removes a ceremony, so it works once, and returns it if it has not
    /// expired.
    fn take(&self, now: i64, id: &str) -> Option<T> {
        let ceremony = self.lock().remove(id)?;
        (ceremony.expires_at > now).then_some(ceremony.pending)
    }
}

/// Runs the passkey ceremonies and keeps the stored credentials.
pub struct Service {
    signin: Arc<super::signin::SignIn>,
    db: Db,
    users: Arc<users::Service>,
    registrations: Ceremonies<Registration>,
    logins: Ceremonies<DiscoverableAuthentication>,
    login_starts: SlidingWindow<String>,
    now: users::Clock,
}

const COLUMNS: &str = "id, user_id, name, credential_id, passkey, created_at, last_used_at";

impl Service {
    /// A service over `db`. Ceremonies work only while `signin` has passkeys
    /// on; list, rename and delete work either way.
    pub fn new(
        db: Db,
        users: Arc<users::Service>,
        signin: Arc<super::signin::SignIn>,
        now: users::Clock,
    ) -> Service {
        Service {
            signin,
            db,
            users,
            registrations: Ceremonies::new(),
            logins: Ceremonies::new(),
            login_starts: SlidingWindow::with_clock(
                LOGIN_START_WINDOW,
                MAX_CEREMONIES,
                Arc::clone(&now),
            ),
            now,
        }
    }

    /// Whether the registration and sign-in ceremonies can run.
    pub fn available(&self) -> bool {
        self.signin.webauthn().is_some()
    }

    /// The relying party in effect. A ceremony started before a settings
    /// change fails at its finish step, because the relying party changed.
    fn webauthn(&self) -> Result<Arc<Webauthn>> {
        self.signin.webauthn().ok_or(Error::Unavailable)
    }

    fn now_ms(&self) -> i64 {
        (self.now)().0
    }

    // --- registration --------------------------------------------------

    /// Starts registering a passkey for `user`. Returns the ceremony id and the
    /// creation options for the browser.
    pub async fn start_registration(
        &self,
        user: &users::User,
    ) -> Result<(String, serde_json::Value)> {
        let webauthn = self.webauthn()?;
        let handle = self.handle_for(&user.id).await?;
        let handle = Uuid::parse_str(&handle)
            .map_err(|e| Error::Rejected(format!("stored user handle: {e}")))?;
        let rows = self
            .db
            .query("SELECT passkey FROM passkeys WHERE user_id = ?")
            .bind(user.id.clone())
            .fetch_all(&self.db)
            .await?;
        let mut exclude = Vec::with_capacity(rows.len());
        for row in &rows {
            let passkey: Passkey = parse_passkey(&row.get::<String>("passkey")?)?;
            exclude.push(passkey.cred_id().clone());
        }
        let (mut ccr, state) = webauthn
            .start_passkey_registration(handle, &user.username, &user.display_name, Some(exclude))
            .map_err(rejected)?;
        // Sign-in is discoverable only (no username first), so the passkey must
        // be stored on the authenticator. webauthn-rs asks for the opposite by
        // default; a passkey made that way could never sign in.
        let selection = ccr
            .public_key
            .authenticator_selection
            .get_or_insert_with(Default::default);
        selection.resident_key = Some(ResidentKeyRequirement::Required);
        selection.require_resident_key = true;
        let ceremony = self.registrations.insert(
            self.now_ms(),
            Registration {
                user_id: user.id.clone(),
                state,
            },
        )?;
        Ok((ceremony, to_json(&ccr)?))
    }

    /// Finishes a registration with the browser's `credential` and stores the
    /// new passkey under `name`.
    pub async fn finish_registration(
        &self,
        user: &users::User,
        ceremony_id: &str,
        name: &str,
        credential: serde_json::Value,
    ) -> Result<Info> {
        let webauthn = self.webauthn()?;
        let name = clean_name(name)?;
        let state = match self.registrations.take(self.now_ms(), ceremony_id) {
            Some(Registration { user_id, state }) if user_id == user.id => state,
            _ => return Err(Error::UnknownCeremony),
        };
        let credential: RegisterPublicKeyCredential =
            serde_json::from_value(credential).map_err(rejected)?;
        let passkey = webauthn
            .finish_passkey_registration(&credential, &state)
            .map_err(rejected)?;
        let credential_id = URL_SAFE_NO_PAD.encode(passkey.cred_id().as_ref() as &[u8]);
        let json = serde_json::to_string(&passkey).map_err(rejected)?;
        let id = random::hex(16);
        let created_at = self.now_ms();
        let result = self
            .db
            .query(
                "INSERT INTO passkeys (id, user_id, name, credential_id, passkey, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id.clone())
            .bind(user.id.clone())
            .bind(name.clone())
            .bind(credential_id)
            .bind(json.clone())
            .bind(created_at)
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => return Err(Error::Exists),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        let (backup_eligible, backup_state) = backup_flags(&json);
        Ok(Info {
            id,
            user_id: user.id.clone(),
            name,
            created_at: Timestamp(created_at),
            last_used_at: None,
            backup_eligible,
            backup_state,
        })
    }

    // --- sign-in -------------------------------------------------------

    /// Starts a username-less sign-in for the client at `client`. Returns the
    /// ceremony id and the request options for the browser. One address may
    /// start [`LOGIN_STARTS_PER_WINDOW`] sign-ins per [`LOGIN_START_WINDOW`];
    /// past that it gets [`Error::RateLimited`].
    pub async fn start_login(&self, client: Option<IpAddr>) -> Result<(String, serde_json::Value)> {
        let webauthn = self.webauthn()?;
        if let Some(ip) = client {
            self.login_starts
                .take(&auth::address_key(ip), LOGIN_STARTS_PER_WINDOW)
                .map_err(Error::RateLimited)?;
        }
        let (rcr, state) = webauthn
            .start_discoverable_authentication()
            .map_err(rejected)?;
        let ceremony = self.logins.insert(self.now_ms(), state)?;
        Ok((ceremony, to_json(&rcr)?))
    }

    /// Finishes a sign-in with the browser's `credential` and returns the user
    /// it belongs to.
    pub async fn finish_login(
        &self,
        ceremony_id: &str,
        credential: serde_json::Value,
    ) -> Result<users::User> {
        let webauthn = self.webauthn()?;
        let Some(state) = self.logins.take(self.now_ms(), ceremony_id) else {
            return Err(Error::UnknownCeremony);
        };
        let pkc: PublicKeyCredential = serde_json::from_value(credential).map_err(rejected)?;
        let (handle, cred_id) = webauthn
            .identify_discoverable_authentication(&pkc)
            .map_err(rejected)?;
        let credential_id = URL_SAFE_NO_PAD.encode(cred_id);
        let row = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM passkeys WHERE credential_id = ?"
            ))
            .bind(credential_id)
            .fetch_optional(&self.db)
            .await?
            .ok_or_else(|| Error::Rejected("unknown credential".into()))?;
        let id: String = row.get("id")?;
        let user_id: String = row.get("user_id")?;
        let stored_handle = self
            .db
            .query("SELECT handle FROM passkey_users WHERE user_id = ?")
            .bind(user_id.clone())
            .fetch_optional(&self.db)
            .await?
            .map(|r| r.get::<String>("handle"))
            .transpose()?;
        if stored_handle.and_then(|h| Uuid::parse_str(&h).ok()) != Some(handle) {
            return Err(Error::Rejected("user handle does not match".into()));
        }
        let user = self.users.by_id(&user_id).await?;
        if user.disabled {
            return Err(Error::Rejected("account disabled".into()));
        }
        let mut passkey = parse_passkey(&row.get::<String>("passkey")?)?;
        let result = webauthn
            .finish_discoverable_authentication_v2(&pkc, state, &passkey)
            .map_err(rejected)?;
        let changed = passkey.update_credential(&result) == Some(true);
        let now = self.now_ms();
        if changed {
            let json = serde_json::to_string(&passkey).map_err(rejected)?;
            self.db
                .query("UPDATE passkeys SET passkey = ?, last_used_at = ? WHERE id = ?")
                .bind(json)
                .bind(now)
                .bind(id)
                .execute(&self.db)
                .await?;
        } else {
            self.db
                .query("UPDATE passkeys SET last_used_at = ? WHERE id = ?")
                .bind(now)
                .bind(id)
                .execute(&self.db)
                .await?;
        }
        Ok(user)
    }

    // --- management ----------------------------------------------------

    /// The passkeys of `user_id`, oldest first.
    pub async fn list(&self, user_id: &str) -> Result<Vec<Info>> {
        let rows = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM passkeys WHERE user_id = ? ORDER BY created_at, id"
            ))
            .bind(user_id.to_string())
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan_info).collect()
    }

    /// Renames a passkey of `user_id`.
    pub async fn rename(&self, user_id: &str, id: &str, name: &str) -> Result<Info> {
        let name = clean_name(name)?;
        let changed = self
            .db
            .query("UPDATE passkeys SET name = ? WHERE id = ? AND user_id = ?")
            .bind(name)
            .bind(id.to_string())
            .bind(user_id.to_string())
            .execute(&self.db)
            .await?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        let row = self
            .db
            .query(&format!("SELECT {COLUMNS} FROM passkeys WHERE id = ?"))
            .bind(id.to_string())
            .fetch_optional(&self.db)
            .await?
            .ok_or(Error::NotFound)?;
        scan_info(&row)
    }

    /// Deletes a passkey of `user_id`. The user's last passkey stays when the
    /// user has no password.
    pub async fn delete(&self, user_id: &str, id: &str) -> Result<()> {
        self.delete_checked(user_id, id, true).await
    }

    /// Deletes a passkey of `user_id` for an administrator, who can still set
    /// a password afterwards, so there is no last-method check.
    pub async fn admin_delete(&self, user_id: &str, id: &str) -> Result<()> {
        self.delete_checked(user_id, id, false).await
    }

    async fn delete_checked(&self, user_id: &str, id: &str, keep_last_method: bool) -> Result<()> {
        let mut tx = self.db.begin().await?;
        if keep_last_method {
            self.lock_user(&mut tx, user_id).await?;
        }
        let found = tx
            .fetch_optional(
                tx.query("SELECT 1 FROM passkeys WHERE id = ? AND user_id = ?")
                    .bind(id.to_string())
                    .bind(user_id.to_string()),
            )
            .await?;
        if found.is_none() {
            return Err(Error::NotFound);
        }
        if keep_last_method {
            let count: i64 = tx
                .fetch_one(
                    tx.query("SELECT COUNT(*) AS n FROM passkeys WHERE user_id = ?")
                        .bind(user_id.to_string()),
                )
                .await?
                .get("n")?;
            let password = tx
                .fetch_optional(
                    tx.query("SELECT 1 FROM credentials WHERE user_id = ?")
                        .bind(user_id.to_string()),
                )
                .await?;
            if count <= 1 && password.is_none() {
                return Err(Error::LastSignInMethod);
            }
        }
        tx.execute(
            tx.query("DELETE FROM passkeys WHERE id = ? AND user_id = ?")
                .bind(id.to_string())
                .bind(user_id.to_string()),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether `user_id` has a password.
    pub async fn has_password(&self, user_id: &str) -> Result<bool> {
        let row = self
            .db
            .query("SELECT 1 FROM credentials WHERE user_id = ?")
            .bind(user_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        Ok(row.is_some())
    }

    /// Removes the password of `user_id`. It needs at least one passkey.
    pub async fn remove_password(&self, user_id: &str) -> Result<()> {
        let mut tx = self.db.begin().await?;
        self.lock_user(&mut tx, user_id).await?;
        let passkey = tx
            .fetch_optional(
                tx.query("SELECT 1 FROM passkeys WHERE user_id = ?")
                    .bind(user_id.to_string()),
            )
            .await?;
        if passkey.is_none() {
            return Err(Error::LastSignInMethod);
        }
        tx.execute(
            tx.query("DELETE FROM credentials WHERE user_id = ?")
                .bind(user_id.to_string()),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    // --- helpers -------------------------------------------------------

    /// Holds the row of `user_id` until `tx` ends, before a check that the
    /// user keeps a way to sign in. Two removals at once (the last passkey
    /// and the password) would each see the other's way in and both commit,
    /// leaving none. SQLite's `BEGIN IMMEDIATE` already runs them one after
    /// the other; Postgres needs the row lock. `NO KEY UPDATE` still lets
    /// rows that reference the user (a new session, progress) be written.
    async fn lock_user(&self, tx: &mut db::Tx, user_id: &str) -> Result<()> {
        if self.db.is_postgres() {
            tx.fetch_optional(
                tx.query("SELECT id FROM users WHERE id = ? FOR NO KEY UPDATE")
                    .bind(user_id.to_string()),
            )
            .await?;
        }
        Ok(())
    }

    /// The WebAuthn user handle of `user_id`, created on first use.
    async fn handle_for(&self, user_id: &str) -> Result<String> {
        if let Some(handle) = self.read_handle(user_id).await? {
            return Ok(handle);
        }
        let result = self
            .db
            .query("INSERT INTO passkey_users (user_id, handle, created_at) VALUES (?, ?, ?)")
            .bind(user_id.to_string())
            .bind(Uuid::new_v4().to_string())
            .bind(self.now_ms())
            .execute(&self.db)
            .await;
        match result {
            Ok(_) => {}
            Err(e) if is_unique_violation(&e) => {}
            Err(e) => return Err(e.into()),
        }
        self.read_handle(user_id).await?.ok_or_else(|| {
            Error::Users(users::Error::Message("passkey user handle missing".into()))
        })
    }

    async fn read_handle(&self, user_id: &str) -> Result<Option<String>> {
        let row = self
            .db
            .query("SELECT handle FROM passkey_users WHERE user_id = ?")
            .bind(user_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        Ok(row.map(|r| r.get::<String>("handle")).transpose()?)
    }
}

/// The WebAuthn relying party for `url`; None when the URL cannot have one.
pub(crate) fn build_webauthn(url: &PublicUrl) -> Option<Webauthn> {
    let rp_id = url.rp_id()?;
    let origin = match Url::parse(&url.origin()) {
        Ok(origin) => origin,
        Err(e) => {
            tracing::warn!("passkeys: public url origin: {e}");
            return None;
        }
    };
    match WebauthnBuilder::new(rp_id, &origin).map(|b| b.rp_name("kownip").build()) {
        Ok(Ok(w)) => Some(w),
        Ok(Err(e)) | Err(e) => {
            tracing::warn!("passkeys: turned off: {e}");
            None
        }
    }
}

fn rejected(e: impl std::fmt::Display) -> Error {
    Error::Rejected(e.to_string())
}

fn to_json(value: &impl serde::Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(rejected)
}

fn parse_passkey(json: &str) -> Result<Passkey> {
    serde_json::from_str(json).map_err(|e| Error::Rejected(format!("stored passkey: {e}")))
}

/// The backup flags inside a stored passkey. The library keeps its credential
/// private, so this reads them from the JSON.
fn backup_flags(json: &str) -> (bool, bool) {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let flag = |name: &str| value["cred"][name].as_bool().unwrap_or(false);
    (flag("backup_eligible"), flag("backup_state"))
}

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_NAME_CHARS {
        return Err(Error::InvalidName);
    }
    Ok(name.to_string())
}

fn scan_info(row: &Row) -> Result<Info> {
    let (backup_eligible, backup_state) = backup_flags(&row.get::<String>("passkey")?);
    Ok(Info {
        id: row.get("id")?,
        user_id: row.get("user_id")?,
        name: row.get("name")?,
        created_at: Timestamp(row.get("created_at")?),
        last_used_at: row.get::<Option<i64>>("last_used_at")?.map(Timestamp),
        backup_eligible,
        backup_state,
    })
}

/// Whether `err` is a duplicate key, which SQLite and Postgres word differently.
fn is_unique_violation(err: &db::Error) -> bool {
    let message = err.to_string();
    message.contains("UNIQUE") || message.contains("duplicate key")
}

#[cfg(test)]
pub(crate) mod tests;
