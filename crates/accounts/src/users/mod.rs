//! Local accounts: the user rows, their argon2id password credentials and their
//! login sessions. A session holds only the hash of the token handed to the
//! client. Port of `internal/accounts/users`.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::{GeneralPurpose, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::ways_in::Ways;
use moss_platform::db::{self, Db};
use moss_platform::identity::SessionEnd;
use moss_platform::random;
use moss_platform::timestamp::Timestamp;

// --- model -------------------------------------------------------------

/// An account that can sign in to moss.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct User {
    /// The user id.
    pub id: String,
    /// The sign-in name.
    pub username: String,
    /// The name shown in the UI.
    pub display_name: String,
    /// Whether the user is an administrator.
    pub is_admin: bool,
    /// Whether the account is disabled.
    pub disabled: bool,
    /// When the account was created.
    pub created_at: Timestamp,
    /// When the account last changed.
    pub updated_at: Timestamp,
    /// The email address, normalised, or `None`.
    pub email: Option<String>,
    /// Whether an administrator has verified the email address.
    pub email_verified: bool,
}

/// One login token issued to a user. The token itself is never stored, only
/// its hash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthSession {
    /// The session id.
    pub id: String,
    /// The user the session belongs to.
    pub user_id: String,
    /// When the session was issued.
    pub created_at: Timestamp,
    /// When the session was last used.
    pub last_seen_at: Timestamp,
    /// When the session expires without activity.
    pub expires_at: Timestamp,
    /// When the session was revoked, if it was.
    pub revoked_at: Option<Timestamp>,
    /// When the user last proved who they are on this session: the sign-in
    /// that issued it, or a later [`Service::confirm_sign_in`].
    pub signed_in_at: Timestamp,
    /// The id an app gave for the device it runs on; `None` for a sign-in
    /// that names no device. A user has one open session per device.
    pub device_id: Option<String>,
}

/// A users error.
#[derive(Debug, Error)]
pub enum Error {
    /// A user or session that does not exist.
    #[error("users: not found")]
    NotFound,
    /// A username another account already uses.
    #[error("users: username taken")]
    UsernameTaken,
    /// A username outside the allowed shape.
    #[error("users: invalid username: {0}")]
    InvalidUsername(String),
    /// A password too short or too long.
    #[error("users: invalid password: {0}")]
    InvalidPassword(String),
    /// A display name that is empty or too long.
    #[error("users: invalid display name: {0}")]
    InvalidDisplayName(String),
    /// An email address that is malformed, or a verify with no email.
    #[error("users: invalid email: {0}")]
    InvalidEmail(String),
    /// An email address another account already uses.
    #[error("users: email taken")]
    EmailTaken,
    /// A change that would leave no enabled administrator who can sign in.
    #[error("users: last enabled administrator who can sign in")]
    LastAdmin,
    /// A change that needs a recent sign-in, from a caller whose sign-in is
    /// not recent ([`Update::stale_sign_in`]).
    #[error("users: {0:?} needs a recent sign-in")]
    RecentSignInRequired(SensitiveChange),
    /// A failed sign-in. It covers an unknown user, a wrong password and a
    /// disabled account alike, so a caller cannot tell them apart.
    #[error("users: invalid credentials")]
    InvalidCredentials,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
    /// Anything else.
    #[error("users: {0}")]
    Message(String),
}

/// The result of a users operation.
pub type Result<T> = std::result::Result<T, Error>;

const MIN_USERNAME_CHARS: usize = 3;
const MAX_USERNAME_CHARS: usize = 32;
const MIN_PASSWORD_RUNES: usize = 12;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_DISPLAY_NAME_RUNES: usize = 100;

/// Whether `s` is 3-32 characters of `[a-z0-9._-]`. It does not normalise: an
/// uppercase letter is rejected, not folded.
pub fn validate_username(s: &str) -> Result<()> {
    let bytes = s.as_bytes();
    let ok = (MIN_USERNAME_CHARS..=MAX_USERNAME_CHARS).contains(&bytes.len())
        && bytes.iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'.' || *b == b'_' || *b == b'-'
        });
    if ok {
        return Ok(());
    }
    Err(Error::InvalidUsername(format!(
        "{MIN_USERNAME_CHARS}-{MAX_USERNAME_CHARS} characters of a-z, 0-9, dot, underscore or dash"
    )))
}

/// `typed`, a username a person typed to sign in, in the form usernames are
/// stored in. A stored username is lower case ([`validate_username`]), so a
/// username matches in any case, as Jellyfin matches it (Apple TV types the
/// first letter in upper case).
pub fn fold_username(typed: &str) -> String {
    typed.to_ascii_lowercase()
}

const MAX_EMAIL_BYTES: usize = 254;

/// Trims and lowercases an email address and checks its shape: 3 to 254
/// bytes, no whitespace or control characters, one `@` with a local part
/// before it and a domain after it that has a dot inside it.
pub fn normalize_email(s: &str) -> Result<String> {
    let email = s.trim().to_lowercase();
    let bad = |why: &str| Err(Error::InvalidEmail(why.to_string()));
    if !(3..=MAX_EMAIL_BYTES).contains(&email.len()) {
        return bad("3 to 254 bytes");
    }
    if email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return bad("no spaces or control characters");
    }
    if email.matches('@').count() != 1 {
        return bad("exactly one @");
    }
    let (local, domain) = email.split_once('@').unwrap_or_default();
    if local.is_empty() {
        return bad("nothing before the @");
    }
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return bad("the domain needs a dot inside it");
    }
    Ok(email)
}

/// Whether `s` is 1-100 characters once trimmed.
pub fn validate_display_name(s: &str) -> Result<()> {
    let trimmed = s.trim();
    if trimmed.chars().count() < 1 || s.chars().count() > MAX_DISPLAY_NAME_RUNES {
        return Err(Error::InvalidDisplayName(format!(
            "1-{MAX_DISPLAY_NAME_RUNES} characters"
        )));
    }
    Ok(())
}

/// Whether `s` has at least 12 characters. The upper bound counts bytes, so an
/// absurd input cannot be handed to the hash.
pub fn validate_password(s: &str) -> Result<()> {
    if s.chars().count() < MIN_PASSWORD_RUNES {
        return Err(Error::InvalidPassword(format!(
            "at least {MIN_PASSWORD_RUNES} characters"
        )));
    }
    if s.len() > MAX_PASSWORD_BYTES {
        return Err(Error::InvalidPassword(format!(
            "at most {MAX_PASSWORD_BYTES} bytes"
        )));
    }
    Ok(())
}

// --- passwords ---------------------------------------------------------

/// Argon2id settings for new hashes. A stored hash carries its own parameters,
/// so these can change without invalidating old ones.
const ARGON_MEMORY: u32 = 19_456; // KiB
const ARGON_TIME: u32 = 2;
const ARGON_THREADS: u32 = 1;
const ARGON_KEY_LEN: usize = 32;
const ARGON_SALT_LEN: usize = 16;

/// Bounds on parameters read back from a stored hash, so a damaged row cannot
/// make a sign-in attempt expensive.
const MAX_PARSED_MEMORY: u32 = 1 << 20;
const MAX_PARSED_TIME: u32 = 16;
const MAX_PARSED_THREADS: u32 = 16;
const MAX_PARSED_KEY_LEN: usize = 256;

/// The base64 alphabet of a PHC string: standard, no padding.
const PHC_B64: GeneralPurpose = STANDARD_NO_PAD;

/// How many password hashes may run at once. Each one takes
/// [`ARGON_MEMORY`] KiB and about a tenth of a second of one core.
fn hash_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        tokio::sync::Semaphore::new(cores.clamp(1, 4))
    })
}

/// Runs `work` (a password hash) on a blocking thread, when one of the
/// [`hash_slots`] is free. A hash on an async worker thread would stall every
/// request that thread serves, and a burst of sign-ins would stall them all.
async fn off_runtime<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let _slot = hash_slots()
        .acquire()
        .await
        .map_err(|e| Error::Message(format!("password hash: {e}")))?;
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Error::Message(format!("password hash: {e}")))
}

/// [`hash_password`] on a blocking thread.
async fn hash_password_off_runtime(password: &str) -> Result<String> {
    let password = password.to_string();
    off_runtime(move || hash_password(&password)).await?
}

/// [`verify_password`] on a blocking thread. A failure to run it is a
/// mismatch.
async fn verify_password_off_runtime(hash: String, password: &str) -> bool {
    let password = password.to_string();
    off_runtime(move || verify_password(&hash, &password))
        .await
        .unwrap_or(false)
}

/// Returns a PHC-formatted argon2id hash of `password`.
pub fn hash_password(password: &str) -> Result<String> {
    let salt = random::bytes::<ARGON_SALT_LEN>();
    let key = argon_key(
        password.as_bytes(),
        &salt,
        ARGON_TIME,
        ARGON_MEMORY,
        ARGON_THREADS,
        ARGON_KEY_LEN,
    )
    .map_err(|e| Error::Message(format!("hash password: {e}")))?;
    Ok(format!(
        "$argon2id$v={}$m={},t={},p={}${}${}",
        argon2::Version::V0x13 as u32,
        ARGON_MEMORY,
        ARGON_TIME,
        ARGON_THREADS,
        PHC_B64.encode(salt),
        PHC_B64.encode(key),
    ))
}

fn argon_key(
    password: &[u8],
    salt: &[u8],
    time: u32,
    memory: u32,
    threads: u32,
    key_len: usize,
) -> std::result::Result<Vec<u8>, argon2::Error> {
    let params = Params::new(memory, time, threads, Some(key_len))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = vec![0u8; key_len];
    argon.hash_password_into(password, salt, &mut out)?;
    Ok(out)
}

/// Whether `password` matches `hash`. The parameters come from `hash`, so
/// hashes written with other settings still verify; a malformed hash verifies
/// nothing.
pub fn verify_password(hash: &str, password: &str) -> bool {
    let Some(params) = parse_password_hash(hash) else {
        return false;
    };
    let key_len = params.key.len();
    let Ok(got) = argon_key(
        password.as_bytes(),
        &params.salt,
        params.time,
        params.memory,
        params.threads,
        key_len,
    ) else {
        return false;
    };
    got.ct_eq(&params.key).into()
}

/// The settings a stored hash was written with.
struct ArgonParams {
    memory: u32,
    time: u32,
    threads: u32,
    salt: Vec<u8>,
    key: Vec<u8>,
}

/// Splits a PHC argon2id hash and rejects settings outside the bounds above.
fn parse_password_hash(hash: &str) -> Option<ArgonParams> {
    let parts: Vec<&str> = hash.split('$').collect();
    if parts.len() != 6 || !parts[0].is_empty() || parts[1] != "argon2id" {
        return None;
    }
    if parts[2] != format!("v={}", Version::V0x13 as u32) {
        return None;
    }
    let mut params = ArgonParams {
        memory: 0,
        time: 0,
        threads: 0,
        salt: Vec::new(),
        key: Vec::new(),
    };
    let fields: Vec<&str> = parts[3].split(',').collect();
    if fields.len() != 3 {
        return None;
    }
    for field in fields {
        let (name, value) = field.split_once('=')?;
        match name {
            "m" => params.memory = value.parse::<u32>().ok()?,
            "t" => params.time = value.parse::<u32>().ok()?,
            "p" => {
                // Go parses p as 8 bits, so 256 and above are malformed.
                params.threads = value.parse::<u8>().ok()? as u32;
            }
            _ => return None,
        }
    }
    if !(8..=MAX_PARSED_MEMORY).contains(&params.memory) {
        return None;
    }
    if !(1..=MAX_PARSED_TIME).contains(&params.time) {
        return None;
    }
    if !(1..=MAX_PARSED_THREADS).contains(&params.threads) {
        return None;
    }
    params.salt = PHC_B64.decode(parts[4]).ok()?;
    params.key = PHC_B64.decode(parts[5]).ok()?;
    if params.salt.is_empty() || params.key.is_empty() || params.key.len() > MAX_PARSED_KEY_LEN {
        return None;
    }
    Some(params)
}

// --- store -------------------------------------------------------------

const USER_COLUMNS: &str =
    "id, username, display_name, is_admin, disabled, created_at, updated_at, email, email_verified";
const SESSION_COLUMNS: &str =
    "id, user_id, created_at, last_seen_at, expires_at, revoked_at, signed_in_at, device_id";

/// A flag column of `users` that [`Store::set_admin`] and
/// [`Store::set_disabled`] write.
#[derive(Debug, Clone, Copy)]
enum UserFlag {
    Admin,
    Disabled,
}

impl UserFlag {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Admin => "is_admin",
            Self::Disabled => "disabled",
        }
    }
}

/// Keeps users, credentials and auth sessions.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// Inserts `user` and its password hash in one transaction, so a user never
    /// exists without credentials. A taken username reports
    /// [`Error::UsernameTaken`].
    pub async fn create_user(&self, user: &User, password_hash: &str) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let existing = tx
            .fetch_optional(
                tx.query("SELECT 1 FROM users WHERE username = ?")
                    .bind(user.username.clone()),
            )
            .await?;
        if existing.is_some() {
            return Err(Error::UsernameTaken);
        }
        let insert = const_format_insert();
        let result = tx
            .execute(
                tx.query(insert)
                    .bind(user.id.clone())
                    .bind(user.username.clone())
                    .bind(user.display_name.clone())
                    .bind(user.is_admin)
                    .bind(user.disabled)
                    .bind(user.created_at.0)
                    .bind(user.updated_at.0)
                    .bind(user.email.clone())
                    .bind(user.email_verified),
            )
            .await;
        match result {
            // SQLite names the column and Postgres the index; both say "email".
            Err(e) if is_unique_violation(&e) && e.to_string().contains("email") => {
                return Err(Error::EmailTaken);
            }
            Err(e) if is_unique_violation(&e) => return Err(Error::UsernameTaken),
            Err(e) => return Err(Error::Db(e)),
            Ok(_) => {}
        }
        tx.execute(
            tx.query(
                "INSERT INTO credentials (user_id, password_hash, updated_at) VALUES (?, ?, ?)",
            )
            .bind(user.id.clone())
            .bind(password_hash.to_string())
            .bind(user.updated_at.0),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Inserts `user` with no password, inside `tx`: a sign-in provider made
    /// it, and the person signs in through that provider. With
    /// `approval_requested_at` it waits for an admin (it should be disabled).
    /// False, with nothing written, when the username or email is taken: on
    /// Postgres a unique violation would end the transaction, so the caller
    /// could not try another name.
    pub async fn insert_without_password_on(
        tx: &mut moss_platform::db::Tx,
        user: &User,
        approval_requested_at: Option<Timestamp>,
    ) -> Result<bool> {
        let n = tx
            .execute(
                tx.query(
                    "INSERT INTO users (id, username, display_name, is_admin, disabled, created_at, \
                     updated_at, email, email_verified, approval_requested_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
                )
                .bind(user.id.clone())
                .bind(user.username.clone())
                .bind(user.display_name.clone())
                .bind(user.is_admin)
                .bind(user.disabled)
                .bind(user.created_at.0)
                .bind(user.updated_at.0)
                .bind(user.email.clone())
                .bind(user.email_verified)
                .bind(approval_requested_at.map(|t| t.0)),
            )
            .await?;
        Ok(n == 1)
    }

    /// The user with `id`, or [`Error::NotFound`].
    pub async fn user_by_id(&self, id: &str) -> Result<User> {
        self.user_by_id_on(&mut moss_platform::db::DbRef::Db(&self.db), id)
            .await
    }

    /// As [`Store::user_by_id`], on one held connection.
    pub(crate) async fn user_by_id_on(
        &self,
        db: &mut moss_platform::db::DbRef<'_>,
        id: &str,
    ) -> Result<User> {
        let query = format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?");
        let row = db
            .query(&query)
            .bind(id.to_string())
            .fetch_optional_on(db)
            .await?;
        match row {
            Some(row) => scan_user(&row),
            None => Err(Error::NotFound),
        }
    }

    /// The user with `username`, or [`Error::NotFound`].
    pub async fn user_by_username(&self, username: &str) -> Result<User> {
        let query = format!("SELECT {USER_COLUMNS} FROM users WHERE username = ?");
        let row = self
            .db
            .query(&query)
            .bind(username.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(row) => scan_user(&row),
            None => Err(Error::NotFound),
        }
    }

    /// Every user, ordered by username.
    pub async fn list_users(&self) -> Result<Vec<User>> {
        let rows = self
            .db
            .query(&format!(
                "SELECT {USER_COLUMNS} FROM users ORDER BY username"
            ))
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan_user).collect()
    }

    /// Up to `limit` users whose username sorts after `after_username`, ordered
    /// by username.
    pub async fn list_users_page(&self, after_username: &str, limit: i64) -> Result<Vec<User>> {
        let rows = self
            .db
            .query(&format!(
                "SELECT {USER_COLUMNS} FROM users WHERE username > ? ORDER BY username LIMIT ?"
            ))
            .bind(after_username.to_string())
            .bind(limit)
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan_user).collect()
    }

    /// Per user id, the newest `last_seen_at` of that user's sessions, revoked
    /// ones included.
    pub async fn last_seen_by_user(&self) -> Result<HashMap<String, Timestamp>> {
        let rows = self
            .db
            .query("SELECT user_id, MAX(last_seen_at) AS last_seen FROM auth_sessions GROUP BY user_id")
            .fetch_all(&self.db)
            .await?;
        let mut out = HashMap::new();
        for row in &rows {
            out.insert(
                row.get::<String>("user_id")?,
                Timestamp(row.get::<i64>("last_seen")?),
            );
        }
        Ok(out)
    }

    /// The ids of the users that have a password.
    pub async fn ids_with_password(&self) -> Result<std::collections::HashSet<String>> {
        let rows = self
            .db
            .query("SELECT user_id FROM credentials")
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| Ok(row.get::<String>("user_id")?))
            .collect()
    }

    /// Sets the display name of `id` and bumps `updated_at`.
    pub async fn set_display_name(&self, id: &str, name: &str) -> Result<()> {
        let n = self
            .db
            .query("UPDATE users SET display_name = ?, updated_at = ? WHERE id = ?")
            .bind(name.to_string())
            .bind(Timestamp::now().0)
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// How many users exist.
    pub async fn count_users(&self) -> Result<i64> {
        let row = self
            .db
            .query("SELECT COUNT(*) AS n FROM users")
            .fetch_one(&self.db)
            .await?;
        Ok(row.get::<i64>("n")?)
    }

    /// The stored hash for `user_id`, or [`Error::NotFound`].
    pub async fn password_hash(&self, user_id: &str) -> Result<String> {
        let row = self
            .db
            .query("SELECT password_hash FROM credentials WHERE user_id = ?")
            .bind(user_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(row) => Ok(row.get::<String>("password_hash")?),
            None => Err(Error::NotFound),
        }
    }

    /// Stores `hash` for `user_id`, creating the credentials row when the user
    /// has none yet, and bumps the user's `updated_at`.
    pub async fn set_password_hash(&self, user_id: &str, hash: &str) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let now = Timestamp::now().0;
        let n = tx
            .execute(
                tx.query("UPDATE users SET updated_at = ? WHERE id = ?")
                    .bind(now)
                    .bind(user_id.to_string()),
            )
            .await?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        tx.execute(
            tx.query(
                "INSERT INTO credentials (user_id, password_hash, updated_at) VALUES (?, ?, ?) \
                 ON CONFLICT (user_id) DO UPDATE SET password_hash = excluded.password_hash, \
                 updated_at = excluded.updated_at",
            )
            .bind(user_id.to_string())
            .bind(hash.to_string())
            .bind(now),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Sets the email and its verified flag of `id` and bumps `updated_at`. A
    /// taken address reports [`Error::EmailTaken`].
    pub async fn set_email(&self, id: &str, email: Option<&str>, verified: bool) -> Result<()> {
        let result = self
            .db
            .query("UPDATE users SET email = ?, email_verified = ?, updated_at = ? WHERE id = ?")
            .bind(email.map(str::to_string))
            .bind(verified)
            .bind(Timestamp::now().0)
            .bind(id.to_string())
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::EmailTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(0) => Err(Error::NotFound),
            Ok(_) => Ok(()),
        }
    }

    /// Sets the admin flag of `id` and bumps `updated_at`.
    pub async fn set_admin(&self, id: &str, admin: bool) -> Result<()> {
        self.set_flag(UserFlag::Admin, id, admin).await
    }

    /// Sets the disabled flag of `id` and bumps `updated_at`. Only the flag:
    /// [`Service::update`] ends the user's sessions and other sign-ins.
    pub async fn set_disabled(&self, id: &str, disabled: bool) -> Result<()> {
        if !disabled {
            // An account that waited for approval is approved when it is
            // turned on, by any route.
            self.db
                .query("UPDATE users SET approval_requested_at = NULL WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.db)
                .await?;
        }
        self.set_flag(UserFlag::Disabled, id, disabled).await
    }

    async fn set_flag(&self, flag: UserFlag, id: &str, value: bool) -> Result<()> {
        let query = format!(
            "UPDATE users SET {} = ?, updated_at = ? WHERE id = ?",
            flag.as_sql()
        );
        let n = self
            .db
            .query(&query)
            .bind(value)
            .bind(Timestamp::now().0)
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        // The admin or the disabled flag can change which libraries the user
        // may see; the exports listen for it.
        self.db
            .announce(vec![moss_platform::changes::Change::access()]);
        Ok(())
    }

    /// Inserts `session`, storing only `token_hash`. It is
    /// [`Store::create_session_checked`] with no password to check.
    pub async fn create_session(
        &self,
        session: &AuthSession,
        token_hash: &str,
        signin_link_id: Option<&str>,
    ) -> Result<()> {
        self.create_session_checked(session, token_hash, signin_link_id, None)
            .await
    }

    /// Inserts `session` when its user may still sign in: the user exists
    /// and is enabled and, for a password sign-in, `verified_hash` (the hash
    /// the password was checked against) is still the stored one. Otherwise
    /// [`Error::InvalidCredentials`].
    ///
    /// The check and the insert are one transaction that first holds the
    /// user's row. A password change and a disable write that row before
    /// they revoke the user's sessions, so each one either runs first, and
    /// the check here refuses, or runs after, and revokes this session. A
    /// sign-in checked against the old password can therefore not open a
    /// session that outlives the change (`NoSessionFromOldProof` in
    /// `docs/tla/SignInSessions.tla`).
    pub async fn create_session_checked(
        &self,
        session: &AuthSession,
        token_hash: &str,
        signin_link_id: Option<&str>,
        verified_hash: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.db.begin().await?;
        self.check_may_sign_in(&mut tx, &session.user_id, verified_hash)
            .await?;
        tx.execute(
            tx.query(
                "INSERT INTO auth_sessions (id, user_id, token_hash, created_at, last_seen_at, expires_at, revoked_at, signed_in_at, signin_link_id, device_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(session.id.clone())
            .bind(session.user_id.clone())
            .bind(token_hash.to_string())
            .bind(session.created_at.0)
            .bind(session.last_seen_at.0)
            .bind(session.expires_at.0)
            .bind(session.revoked_at.map(|t| t.0))
            .bind(session.signed_in_at.0)
            .bind(signin_link_id.map(str::to_string))
            .bind(session.device_id.clone()),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// In `tx`: holds the row of `user_id`, then refuses with
    /// [`Error::InvalidCredentials`] unless the user exists, is enabled and,
    /// when `verified_hash` is given, still has that password hash.
    async fn check_may_sign_in(
        &self,
        tx: &mut moss_platform::db::Tx,
        user_id: &str,
        verified_hash: Option<&str>,
    ) -> Result<()> {
        crate::ways_in::lock_user(tx, user_id).await?;
        let user = tx
            .fetch_optional(
                tx.query("SELECT disabled FROM users WHERE id = ?")
                    .bind(user_id.to_string()),
            )
            .await?;
        let enabled = match user {
            Some(row) => !row.get::<bool>("disabled")?,
            None => false,
        };
        if !enabled {
            return Err(Error::InvalidCredentials);
        }
        if let Some(verified) = verified_hash {
            let stored = tx
                .fetch_optional(
                    tx.query("SELECT password_hash FROM credentials WHERE user_id = ?")
                        .bind(user_id.to_string()),
                )
                .await?
                .map(|row| row.get::<String>("password_hash"))
                .transpose()?;
            if stored.as_deref() != Some(verified) {
                return Err(Error::InvalidCredentials);
            }
        }
        Ok(())
    }

    /// Whether `user_id` has a session from device `device_id` that is open at
    /// `now`.
    pub async fn device_session_open(
        &self,
        user_id: &str,
        device_id: &str,
        now: Timestamp,
    ) -> Result<bool> {
        let row = self
            .db
            .query(
                "SELECT 1 FROM auth_sessions \
                 WHERE user_id = ? AND device_id = ? AND revoked_at IS NULL AND expires_at > ?",
            )
            .bind(user_id.to_string())
            .bind(device_id.to_string())
            .bind(now.0)
            .fetch_optional(&self.db)
            .await?;
        Ok(row.is_some())
    }

    /// Stores `session`, a session from a device, when its user may sign in
    /// ([`Store::create_session_checked`]), and in the same transaction
    /// revokes at `session.created_at` the other open sessions of its user
    /// from that device. It answers the ids it revoked.
    pub async fn replace_device_session(
        &self,
        session: &AuthSession,
        token_hash: &str,
        verified_hash: Option<&str>,
    ) -> Result<Vec<String>> {
        let device_id = session
            .device_id
            .clone()
            .ok_or_else(|| Error::Message("a device session needs a device id".to_string()))?;
        let mut tx = self.db.begin().await?;
        self.check_may_sign_in(&mut tx, &session.user_id, verified_hash)
            .await?;
        let rows = tx
            .fetch_all(
                tx.query(
                    "SELECT id FROM auth_sessions \
                     WHERE user_id = ? AND device_id = ? AND revoked_at IS NULL",
                )
                .bind(session.user_id.clone())
                .bind(device_id.clone()),
            )
            .await?;
        let mut revoked = Vec::with_capacity(rows.len());
        for row in rows {
            revoked.push(row.get::<String>("id")?);
        }
        tx.execute(
            tx.query(
                "UPDATE auth_sessions SET revoked_at = ? \
                 WHERE user_id = ? AND device_id = ? AND revoked_at IS NULL",
            )
            .bind(session.created_at.0)
            .bind(session.user_id.clone())
            .bind(device_id),
        )
        .await?;
        tx.execute(
            tx.query(
                "INSERT INTO auth_sessions (id, user_id, token_hash, created_at, last_seen_at, expires_at, revoked_at, signed_in_at, signin_link_id, device_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?)",
            )
            .bind(session.id.clone())
            .bind(session.user_id.clone())
            .bind(token_hash.to_string())
            .bind(session.created_at.0)
            .bind(session.last_seen_at.0)
            .bind(session.expires_at.0)
            .bind(session.revoked_at.map(|t| t.0))
            .bind(session.signed_in_at.0)
            .bind(session.device_id.clone()),
        )
        .await?;
        tx.commit().await?;
        Ok(revoked)
    }

    /// Sets `signed_in_at` of an open session. A revoked or unknown id
    /// reports [`Error::NotFound`].
    pub async fn confirm_sign_in(&self, id: &str, at: Timestamp) -> Result<()> {
        let changed = self
            .db
            .query("UPDATE auth_sessions SET signed_in_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(at.0)
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// The session with `token_hash`, revoked or expired ones included, so the
    /// caller decides what state means.
    pub async fn session_by_token_hash(&self, token_hash: &str) -> Result<AuthSession> {
        let query = format!("SELECT {SESSION_COLUMNS} FROM auth_sessions WHERE token_hash = ?");
        let row = self
            .db
            .query(&query)
            .bind(token_hash.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(row) => scan_session(&row),
            None => Err(Error::NotFound),
        }
    }

    /// Whether session `id` exists, is not revoked, has not expired at `now`,
    /// and belongs to an enabled user.
    pub async fn session_open(&self, id: &str, now: Timestamp) -> Result<bool> {
        let row = self
            .db
            .query(
                "SELECT 1 FROM auth_sessions s JOIN users u ON u.id = s.user_id \
                 WHERE s.id = ? AND s.revoked_at IS NULL AND s.expires_at > ? AND u.disabled = ?",
            )
            .bind(id.to_string())
            .bind(now.0)
            .bind(false)
            .fetch_optional(&self.db)
            .await?;
        Ok(row.is_some())
    }

    /// The user of session `id` when it is open at `now` (as
    /// [`Store::session_open`]).
    pub async fn session_owner(&self, id: &str, now: Timestamp) -> Result<Option<String>> {
        let row = self
            .db
            .query(
                "SELECT s.user_id FROM auth_sessions s JOIN users u ON u.id = s.user_id \
                 WHERE s.id = ? AND s.revoked_at IS NULL AND s.expires_at > ? AND u.disabled = ?",
            )
            .bind(id.to_string())
            .bind(now.0)
            .bind(false)
            .fetch_optional(&self.db)
            .await?;
        Ok(match row {
            Some(row) => Some(row.get("user_id")?),
            None => None,
        })
    }

    /// Marks session `id` revoked at `at`. Revoking an already revoked session
    /// is not an error; an unknown id reports [`Error::NotFound`].
    pub async fn revoke_session(&self, id: &str, at: Timestamp) -> Result<()> {
        let n = self
            .db
            .query("UPDATE auth_sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(at.0)
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        if n > 0 {
            return Ok(());
        }
        let row = self
            .db
            .query("SELECT 1 FROM auth_sessions WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(_) => Ok(()),
            None => Err(Error::NotFound),
        }
    }

    /// Marks every open session of `user_id` revoked at `at`.
    pub async fn revoke_user_sessions(&self, user_id: &str, at: Timestamp) -> Result<()> {
        self.db
            .query(
                "UPDATE auth_sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL",
            )
            .bind(at.0)
            .bind(user_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Marks every open session of `user_id` except `keep_id` revoked.
    pub async fn revoke_other_sessions(
        &self,
        user_id: &str,
        keep_id: &str,
        at: Timestamp,
    ) -> Result<()> {
        self.db
            .query(
                "UPDATE auth_sessions SET revoked_at = ? WHERE user_id = ? AND id <> ? AND revoked_at IS NULL",
            )
            .bind(at.0)
            .bind(user_id.to_string())
            .bind(keep_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Sets `last_seen_at` and `expires_at` of an open session. A revoked or
    /// unknown id changes nothing and is not an error.
    pub async fn update_session(
        &self,
        id: &str,
        last_seen: Timestamp,
        expires: Timestamp,
    ) -> Result<()> {
        self.db
            .query("UPDATE auth_sessions SET last_seen_at = ?, expires_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(last_seen.0)
            .bind(expires.0)
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

fn scan_user(row: &db::Row) -> Result<User> {
    Ok(User {
        id: row.get("id")?,
        username: row.get("username")?,
        display_name: row.get("display_name")?,
        is_admin: row.get("is_admin")?,
        disabled: row.get("disabled")?,
        created_at: Timestamp(row.get("created_at")?),
        updated_at: Timestamp(row.get("updated_at")?),
        email: row.get("email")?,
        email_verified: row.get("email_verified")?,
    })
}

fn scan_session(row: &db::Row) -> Result<AuthSession> {
    Ok(AuthSession {
        id: row.get("id")?,
        user_id: row.get("user_id")?,
        created_at: Timestamp(row.get("created_at")?),
        last_seen_at: Timestamp(row.get("last_seen_at")?),
        expires_at: Timestamp(row.get("expires_at")?),
        revoked_at: row.get::<Option<i64>>("revoked_at")?.map(Timestamp),
        signed_in_at: Timestamp(row.get("signed_in_at")?),
        device_id: row.get("device_id")?,
    })
}

fn const_format_insert() -> &'static str {
    "INSERT INTO users (id, username, display_name, is_admin, disabled, created_at, updated_at, \
     email, email_verified) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"
}

/// Whether `err` is a duplicate key, which SQLite and Postgres word differently.
fn is_unique_violation(err: &db::Error) -> bool {
    let message = err.to_string();
    message.contains("UNIQUE") || message.contains("duplicate key")
}

// --- service -----------------------------------------------------------

/// How long a session lookup is reused. Every write that changes what a lookup
/// returns evicts the entry at once, so on this instance the bound only covers
/// writes made by another process.
const SESSION_CACHE_TTL_MS: i64 = 30_000;
/// Past this many cached sessions, an insert first drops the stale ones.
const SESSION_CACHE_PRUNE_AT: usize = 1024;

const USER_ID_BYTES: usize = 16;
const SESSION_ID_BYTES: usize = 16;
const TOKEN_BYTES: usize = 32;

/// The clock the service reads.
pub type Clock = std::sync::Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Applies the account rules over a [`Store`]: it validates input, hashes
/// passwords, issues session tokens and checks a sign-in.
pub struct Service {
    store: Store,
    now: Clock,
    /// Verified against when there is no real hash to check, so an unknown user
    /// costs the same time as a wrong password.
    dummy_hash: String,
    /// Held by every change that can take an administrator's way in, here and
    /// in the passkeys, outside sign-in and settings services, so a check and
    /// its write cannot interleave with another's.
    ways: std::sync::Arc<Ways>,
    /// Serialises sign-ins from devices, so two at the same time cannot each
    /// end the other's session.
    device_mu: tokio::sync::Mutex<()>,
    cache: SessionCache,
    /// Told whenever sessions end, for connections that outlive a request.
    ended: tokio::sync::broadcast::Sender<SessionEnd>,
    /// Run whenever every session of a user is revoked.
    revoked: std::sync::RwLock<Vec<std::sync::Arc<dyn SessionsRevoked>>>,
}

/// Work that must be done before a revocation of every session of a user
/// reports success: a password change or reset, sign out everywhere, a
/// disabled or demoted user. Other sign-ins the user holds (the refresh
/// tokens of other apps) end with the sessions.
#[async_trait::async_trait]
pub trait SessionsRevoked: Send + Sync {
    /// Every session of `user_id` was revoked.
    async fn sessions_revoked(&self, user_id: &str) -> Result<()>;
}

#[derive(Clone)]
struct CachedSession {
    session: AuthSession,
    user: User,
    cached_at: Timestamp,
}

/// The resolved sessions, by token hash, each reused for
/// [`SESSION_CACHE_TTL_MS`].
///
/// A lookup that misses reads the database and then inserts what it read. A
/// revocation can run between the two: its write lands after the read and
/// its eviction before the insert, and the insert would then put the ended
/// session back for the whole TTL. So the cache counts evictions: a miss
/// carries the count ([`Miss`]) and [`SessionCache::insert`] keeps the entry
/// only when the count has not moved (`NoAuthAfterEnd` in
/// `docs/tla/SignInSessions.tla`).
#[derive(Default)]
struct SessionCache(Mutex<CacheState>);

#[derive(Default)]
struct CacheState {
    entries: HashMap<String, CachedSession>,
    evictions: u64,
}

/// A cache miss: the eviction count when the lookup began.
struct Miss(u64);

impl SessionCache {
    fn state(&self) -> MutexGuard<'_, CacheState> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The fresh entry of `hash` at `now`, or the [`Miss`] to insert with.
    fn get(&self, hash: &str, now: Timestamp) -> std::result::Result<(AuthSession, User), Miss> {
        let state = self.state();
        if let Some(hit) = state.entries.get(hash) {
            if now.0 - hit.cached_at.0 < SESSION_CACHE_TTL_MS && hit.session.expires_at > now {
                return Ok((hit.session.clone(), hit.user.clone()));
            }
        }
        Err(Miss(state.evictions))
    }

    /// Stores what a lookup read after `miss`, unless anything was evicted
    /// since: the read may be older than the write that evicted.
    fn insert(&self, miss: Miss, hash: String, session: AuthSession, user: User, now: Timestamp) {
        let mut state = self.state();
        if state.evictions != miss.0 {
            return;
        }
        if state.entries.len() > SESSION_CACHE_PRUNE_AT {
            state
                .entries
                .retain(|_, hit| now.since_ms(hit.cached_at) < SESSION_CACHE_TTL_MS);
        }
        state.entries.insert(
            hash,
            CachedSession {
                session,
                user,
                cached_at: now,
            },
        );
    }

    /// Drops the entries `gone` matches and counts the eviction, also when
    /// nothing matched: a lookup may be between its read and its insert.
    fn evict(&self, gone: impl Fn(&CachedSession) -> bool) {
        let mut state = self.state();
        state.evictions = state.evictions.wrapping_add(1);
        state.entries.retain(|_, c| !gone(c));
    }

    /// Drops the entry of `hash` without counting an eviction.
    fn forget(&self, hash: &str) {
        self.state().entries.remove(hash);
    }

    /// Changes the cached copy of session `id` after the same change was
    /// written to its row.
    fn update(&self, id: &str, change: impl Fn(&mut AuthSession)) {
        for c in self.state().entries.values_mut() {
            if c.session.id == id {
                change(&mut c.session);
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state().entries.len()
    }
}

impl Service {
    /// A service over `store` that reads the system clock.
    pub fn new(store: Store) -> Service {
        Service::with_clock(store, std::sync::Arc::new(Timestamp::now) as Clock)
    }

    /// A service that reads the clock through `now`. Tests use it to control
    /// expiry without sleeping.
    pub fn with_clock(store: Store, now: Clock) -> Service {
        Service {
            store,
            now,
            dummy_hash: hash_password("dummy-password-for-timing").unwrap_or_default(),
            ways: std::sync::Arc::default(),
            device_mu: tokio::sync::Mutex::new(()),
            cache: SessionCache::default(),
            ended: tokio::sync::broadcast::channel(256).0,
            revoked: std::sync::RwLock::new(Vec::new()),
        }
    }

    /// The ways in that are open and the lock of every change that can take one.
    pub fn ways(&self) -> std::sync::Arc<Ways> {
        std::sync::Arc::clone(&self.ways)
    }

    /// Runs `hook` after every revocation of all of a user's sessions; its
    /// error is the revocation's error.
    pub fn on_sessions_revoked(&self, hook: std::sync::Arc<dyn SessionsRevoked>) {
        self.revoked
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(hook);
    }

    async fn sessions_revoked(&self, user_id: &str) -> Result<()> {
        let hooks = self
            .revoked
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for hook in hooks {
            hook.sessions_revoked(user_id).await?;
        }
        Ok(())
    }

    /// Reports every session that ends from now on (sign-out, revocation, a
    /// password change, a disabled or demoted user). A receiver that lags
    /// loses events, so it also checks [`Service::session_open`] now and then.
    pub fn subscribe_ended(&self) -> tokio::sync::broadcast::Receiver<SessionEnd> {
        self.ended.subscribe()
    }

    fn announce(&self, end: SessionEnd) {
        // No receiver is not an error.
        let _ = self.ended.send(end);
    }

    /// Whether session `id` is open: not revoked, not expired, and its user
    /// not disabled.
    pub async fn session_open(&self, id: &str) -> Result<bool> {
        self.store.session_open(id, (self.now)()).await
    }

    /// The user of session `id` when it is open.
    pub async fn session_owner(&self, id: &str) -> Result<Option<String>> {
        self.store.session_owner(id, (self.now)()).await
    }

    /// The store, for callers that need a read the service does not offer.
    pub fn store(&self) -> &Store {
        &self.store
    }

    #[cfg(test)]
    fn cached_sessions(&self) -> usize {
        self.cache.len()
    }

    /// Validates `username` and `password`, hashes the password and inserts the
    /// user. An empty `display_name` falls back to the username.
    pub async fn create(
        &self,
        username: &str,
        display_name: &str,
        password: &str,
        is_admin: bool,
    ) -> Result<User> {
        self.create_with_email(username, display_name, password, is_admin, None)
            .await
    }

    /// As [`Service::create`], with an optional email address, which is
    /// normalised and starts unverified.
    pub async fn create_with_email(
        &self,
        username: &str,
        display_name: &str,
        password: &str,
        is_admin: bool,
        email: Option<&str>,
    ) -> Result<User> {
        validate_username(username)?;
        let email = email.map(normalize_email).transpose()?;
        validate_password(password)?;
        if !display_name.is_empty() {
            validate_display_name(display_name)?;
        }
        let hash = hash_password_off_runtime(password).await?;
        let id = random::hex(USER_ID_BYTES);
        let display_name = if display_name.is_empty() {
            username.to_string()
        } else {
            display_name.to_string()
        };
        let now = (self.now)();
        let user = User {
            id,
            username: username.to_string(),
            display_name,
            is_admin,
            disabled: false,
            created_at: now,
            updated_at: now,
            email,
            email_verified: false,
        };
        self.store.create_user(&user, &hash).await?;
        Ok(user)
    }

    /// The user with `id`, or [`Error::NotFound`].
    pub async fn by_id(&self, id: &str) -> Result<User> {
        self.store.user_by_id(id).await
    }

    /// As [`Service::by_id`], on one held connection.
    pub(crate) async fn by_id_on(
        &self,
        db: &mut moss_platform::db::DbRef<'_>,
        id: &str,
    ) -> Result<User> {
        self.store.user_by_id_on(db, id).await
    }

    /// The user with `username` in any case, or [`Error::NotFound`].
    pub async fn by_username(&self, username: &str) -> Result<User> {
        self.store.user_by_username(&fold_username(username)).await
    }

    /// Every user, ordered by username.
    pub async fn list(&self) -> Result<Vec<User>> {
        self.store.list_users().await
    }

    /// How many users exist.
    pub async fn count(&self) -> Result<i64> {
        self.store.count_users().await
    }

    /// The ids of the users that have a password.
    pub async fn ids_with_password(&self) -> Result<std::collections::HashSet<String>> {
        self.store.ids_with_password().await
    }

    /// Per user id, when that user last used a session.
    pub async fn last_seen(&self) -> Result<HashMap<String, Timestamp>> {
        self.store.last_seen_by_user().await
    }

    /// Up to `limit` users after `after_username`.
    pub async fn list_page(&self, after_username: &str, limit: i64) -> Result<Vec<User>> {
        self.store.list_users_page(after_username, limit).await
    }

    /// Validates and applies `update` to `id` and returns the result.
    pub async fn update(&self, id: &str, update: Update) -> Result<User> {
        if let Some(name) = &update.display_name {
            validate_display_name(name)?;
        }
        if let Some(password) = &update.password {
            validate_password(password)?;
        }
        let new_email = match &update.email {
            Some(Some(email)) => Some(Some(normalize_email(email)?)),
            Some(None) => Some(None),
            None => None,
        };
        let held = self.ways.hold().await;

        let user = self.store.user_by_id(id).await?;
        let was_enabled_admin = user.is_admin && !user.disabled;
        let mut will_be_enabled_admin = was_enabled_admin;
        if update.is_admin.is_some() || update.disabled.is_some() {
            let is_admin = update.is_admin.unwrap_or(user.is_admin);
            let disabled = update.disabled.unwrap_or(user.disabled);
            will_be_enabled_admin = is_admin && !disabled;
        }
        // Checked under `held` against the row read here, before any write.
        if update.stale_sign_in {
            if let Some(change) = sensitive_change(
                &user,
                was_enabled_admin,
                will_be_enabled_admin,
                &update,
                new_email.as_ref(),
            ) {
                return Err(Error::RecentSignInRequired(change));
            }
        }
        if was_enabled_admin && !will_be_enabled_admin {
            let mut tx = self.store.db.begin().await?;
            let another = held.an_admin_can_sign_in(&mut tx, Some(id)).await?;
            tx.rollback().await?;
            if !another {
                return Err(Error::LastAdmin);
            }
        }
        let final_email = match &new_email {
            Some(email) => email.clone(),
            None => user.email.clone(),
        };
        if update.email_verified == Some(true) && final_email.is_none() {
            return Err(Error::InvalidEmail("no email to verify".to_string()));
        }
        if let Some(name) = &update.display_name {
            self.store.set_display_name(id, name.trim()).await?;
        }
        if let Some(email) = &new_email {
            let verified = match update.email_verified {
                Some(v) => v,
                None => *email == user.email && user.email_verified,
            };
            self.store.set_email(id, email.as_deref(), verified).await?;
        } else if let Some(verified) = update.email_verified {
            self.store
                .set_email(id, user.email.as_deref(), verified)
                .await?;
        }
        if let Some(admin) = update.is_admin {
            self.store.set_admin(id, admin).await?;
        }
        if let Some(disabled) = update.disabled {
            self.store.set_disabled(id, disabled).await?;
        }
        // Demoting an administrator signs them out everywhere, so no session
        // keeps the admin flag it was opened with (search decision Q9).
        let mut revoke =
            update.disabled == Some(true) || (update.is_admin == Some(false) && user.is_admin);
        if let Some(password) = &update.password {
            let hash = hash_password_off_runtime(password).await?;
            self.store.set_password_hash(id, &hash).await?;
            revoke = true;
        }
        if revoke {
            self.store.revoke_user_sessions(id, (self.now)()).await?;
        }
        self.evict_user(id);
        if revoke {
            self.announce(SessionEnd::User {
                user_id: id.to_string(),
                keep: None,
            });
            self.sessions_revoked(id).await?;
        }
        self.store.user_by_id(id).await
    }

    /// Replaces the password of `id` and revokes every session except
    /// `keep_session_id`. The caller has already checked the old password.
    pub async fn change_password(
        &self,
        id: &str,
        password: &str,
        keep_session_id: &str,
    ) -> Result<()> {
        validate_password(password)?;
        let hash = hash_password_off_runtime(password).await?;
        self.store.set_password_hash(id, &hash).await?;
        let result = self
            .store
            .revoke_other_sessions(id, keep_session_id, (self.now)())
            .await;
        self.evict_user(id);
        self.announce(SessionEnd::User {
            user_id: id.to_string(),
            keep: Some(keep_session_id.to_string()),
        });
        result?;
        self.sessions_revoked(id).await
    }

    /// Validates `password` and replaces the stored hash of `id`.
    pub async fn set_password(&self, id: &str, password: &str) -> Result<()> {
        validate_password(password)?;
        let hash = hash_password_off_runtime(password).await?;
        let result = self.store.set_password_hash(id, &hash).await;
        self.evict_user(id);
        result
    }

    /// Sets the admin flag of `id` through [`Service::update`]: the last
    /// administrator cannot be demoted, and a demoted one is signed out
    /// everywhere.
    pub async fn set_admin(&self, id: &str, admin: bool) -> Result<()> {
        let update = Update {
            is_admin: Some(admin),
            ..Update::default()
        };
        self.update(id, update).await.map(drop)
    }

    /// Sets the disabled flag of `id` through [`Service::update`]: the last
    /// administrator cannot be disabled, and a disabled user loses every
    /// session and every app's refresh token (the [`SessionsRevoked`] hooks).
    pub async fn set_disabled(&self, id: &str, disabled: bool) -> Result<()> {
        let update = Update {
            disabled: Some(disabled),
            ..Update::default()
        };
        self.update(id, update).await.map(drop)
    }

    /// Checks a username and password and returns the user. It is
    /// [`Service::verify_password`] without the proof.
    pub async fn verify(&self, username: &str, password: &str) -> Result<User> {
        Ok(self.verify_password(username, password).await?.user)
    }

    /// Checks a username (in any case) and password. An unknown user, a wrong
    /// password and a disabled account all report
    /// [`Error::InvalidCredentials`], and all spend one hash verification.
    pub async fn verify_password(&self, username: &str, password: &str) -> Result<Verified> {
        let user = match self.store.user_by_username(&fold_username(username)).await {
            Ok(user) => user,
            Err(Error::NotFound) => {
                self.spend_dummy_hash(password).await;
                return Err(Error::InvalidCredentials);
            }
            Err(e) => return Err(e),
        };
        let hash = match self.store.password_hash(&user.id).await {
            Ok(hash) => hash,
            Err(Error::NotFound) => {
                self.spend_dummy_hash(password).await;
                return Err(Error::InvalidCredentials);
            }
            Err(e) => return Err(e),
        };
        if password.len() > MAX_PASSWORD_BYTES
            || !verify_password_off_runtime(hash.clone(), password).await
            || user.disabled
        {
            return Err(Error::InvalidCredentials);
        }
        Ok(Verified {
            user,
            password_hash: hash,
        })
    }

    /// Runs one hash verification that decides nothing, so a caller cannot time
    /// an unknown user against a known one.
    async fn spend_dummy_hash(&self, password: &str) {
        let _ = verify_password_off_runtime(self.dummy_hash.clone(), password).await;
    }

    /// Issues a token for `user_id` that expires after `ttl`. Only the token's
    /// hash is stored.
    pub async fn create_session(
        &self,
        user_id: &str,
        ttl: moss_platform::timestamp::Duration,
    ) -> Result<NewSession> {
        self.create_session_through(user_id, ttl, None).await
    }

    /// Like [`Service::create_session`], for a sign-in through the outside
    /// account link `signin_link_id` when it is set.
    pub async fn create_session_through(
        &self,
        user_id: &str,
        ttl: moss_platform::timestamp::Duration,
        signin_link_id: Option<&str>,
    ) -> Result<NewSession> {
        self.create_session_for(user_id, ttl, signin_link_id, None)
            .await
    }

    /// Issues a token for `user_id` after a sign-in. `proof` is what a
    /// password sign-in verified; the session is refused with
    /// [`Error::InvalidCredentials`] when the password has changed since, or
    /// when the user is disabled or gone (see
    /// [`Store::create_session_checked`]).
    pub async fn create_session_for(
        &self,
        user_id: &str,
        ttl: moss_platform::timestamp::Duration,
        signin_link_id: Option<&str>,
        proof: Option<&Verified>,
    ) -> Result<NewSession> {
        let token = URL_SAFE_NO_PAD.encode(random::bytes::<TOKEN_BYTES>());
        let id = random::hex(SESSION_ID_BYTES);
        let now = (self.now)();
        let session = AuthSession {
            id,
            user_id: user_id.to_string(),
            created_at: now,
            last_seen_at: now,
            expires_at: now.add(ttl),
            revoked_at: None,
            signed_in_at: now,
            device_id: None,
        };
        self.store
            .create_session_checked(
                &session,
                &hash_token(&token),
                signin_link_id,
                proof.map(|verified| verified.password_hash.as_str()),
            )
            .await?;
        Ok(NewSession { token, session })
    }

    /// Issues a token for `user_id` from device `device_id` that expires after
    /// `ttl`, and ends the user's other sessions from that device: a user has
    /// one open session per device. Sign-ins from one device run one at a
    /// time, so sign-ins sent at the same time leave exactly one open session.
    /// `proof` is as in [`Service::create_session_for`].
    pub async fn create_device_session(
        &self,
        user_id: &str,
        ttl: moss_platform::timestamp::Duration,
        device_id: &str,
        proof: Option<&Verified>,
    ) -> Result<NewSession> {
        let token = URL_SAFE_NO_PAD.encode(random::bytes::<TOKEN_BYTES>());
        let _one_at_a_time = self.device_mu.lock().await;
        let now = (self.now)();
        let session = AuthSession {
            id: random::hex(SESSION_ID_BYTES),
            user_id: user_id.to_string(),
            created_at: now,
            last_seen_at: now,
            expires_at: now.add(ttl),
            revoked_at: None,
            signed_in_at: now,
            device_id: Some(device_id.to_string()),
        };
        let revoked = self
            .store
            .replace_device_session(
                &session,
                &hash_token(&token),
                proof.map(|verified| verified.password_hash.as_str()),
            )
            .await?;
        self.sessions_ended(revoked);
        Ok(NewSession { token, session })
    }

    /// Whether `user_id` has an open session from device `device_id`.
    pub async fn device_session_open(&self, user_id: &str, device_id: &str) -> Result<bool> {
        self.store
            .device_session_open(user_id, device_id, (self.now)())
            .await
    }

    /// Whether `user_id` has a password: a user who signs in only with a
    /// passkey or an outside account has none.
    pub async fn has_password(&self, user_id: &str) -> Result<bool> {
        match self.store.password_hash(user_id).await {
            Ok(_) => Ok(true),
            Err(Error::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The session and user a token belongs to. An unknown, revoked or expired
    /// token, and a disabled or missing user, all report [`Error::NotFound`].
    pub async fn lookup_session(&self, token: &str) -> Result<(AuthSession, User)> {
        let hash = hash_token(token);
        let now = (self.now)();
        let miss = match self.cache.get(&hash, now) {
            Ok(hit) => return Ok(hit),
            Err(miss) => miss,
        };
        let session = self.store.session_by_token_hash(&hash).await?;
        if session.revoked_at.is_some() || session.expires_at <= now {
            self.evict_token(&hash);
            return Err(Error::NotFound);
        }
        let user = match self.store.user_by_id(&session.user_id).await {
            Ok(user) => user,
            Err(Error::NotFound) => return Err(Error::NotFound),
            Err(e) => return Err(e),
        };
        if user.disabled {
            self.evict_token(&hash);
            return Err(Error::NotFound);
        }
        self.cache
            .insert(miss, hash, session.clone(), user.clone(), now);
        Ok((session, user))
    }

    /// Drops the entry of a token whose lookup found it ended. Nothing was
    /// written here, so it is not counted as an eviction: the write that
    /// ended the session counts its own.
    fn evict_token(&self, hash: &str) {
        self.cache.forget(hash);
    }

    fn evict_session(&self, id: &str) {
        self.cache.evict(|c| c.session.id == id);
    }

    fn evict_user(&self, id: &str) {
        self.cache.evict(|c| c.user.id == id);
    }

    /// Records that the user of session `id` proved who they are just now.
    pub async fn confirm_sign_in(&self, id: &str) -> Result<()> {
        let now = (self.now)();
        if let Err(e) = self.store.confirm_sign_in(id, now).await {
            self.evict_session(id);
            return Err(e);
        }
        self.cache.update(id, |session| session.signed_in_at = now);
        Ok(())
    }

    /// Revokes one session. Revoking it again is not an error; an unknown id
    /// reports [`Error::NotFound`].
    pub async fn revoke_session(&self, id: &str) -> Result<()> {
        let result = self.store.revoke_session(id, (self.now)()).await;
        self.evict_session(id);
        self.announce(SessionEnd::Session(id.to_string()));
        result
    }

    /// Drops sessions revoked in a transaction (see
    /// [`revoke_link_sessions_on`]) from the cache and announces their end,
    /// once that transaction committed.
    pub fn sessions_ended(&self, ids: Vec<String>) {
        for id in ids {
            self.evict_session(&id);
            self.announce(SessionEnd::Session(id));
        }
    }

    /// Ends what an outside account link gave, once the transaction that
    /// removed the link committed: the sessions `session_ids` that signed in
    /// through it ([`Service::sessions_ended`]), and for each of `user_ids`
    /// (the users the links belonged to) the other sign-ins the
    /// [`SessionsRevoked`] hooks end, which are the refresh tokens of apps.
    /// A refresh token does not record the session that made it, so every
    /// one of the user's ends: a link an administrator no longer trusts may
    /// have made any of them.
    pub async fn link_ended(&self, session_ids: Vec<String>, user_ids: &[String]) -> Result<()> {
        self.sessions_ended(session_ids);
        for user_id in user_ids {
            self.sessions_revoked(user_id).await?;
        }
        Ok(())
    }

    /// Revokes every session of `user_id` that is still open.
    pub async fn revoke_user_sessions(&self, user_id: &str) -> Result<()> {
        let result = self.store.revoke_user_sessions(user_id, (self.now)()).await;
        self.evict_user(user_id);
        self.announce(SessionEnd::User {
            user_id: user_id.to_string(),
            keep: None,
        });
        result?;
        self.sessions_revoked(user_id).await
    }

    /// Records activity on session `id`.
    pub async fn update_session(
        &self,
        id: &str,
        last_seen: Timestamp,
        expires: Timestamp,
    ) -> Result<()> {
        if let Err(e) = self.store.update_session(id, last_seen, expires).await {
            self.evict_session(id);
            return Err(e);
        }
        self.cache.update(id, |session| {
            session.last_seen_at = last_seen;
            session.expires_at = expires;
        });
        Ok(())
    }
}

/// A partial change to a user; `None` fields are left alone.
#[derive(Debug, Default, Clone)]
pub struct Update {
    /// A new display name.
    pub display_name: Option<String>,
    /// A new admin flag.
    pub is_admin: Option<bool>,
    /// A new disabled flag.
    pub disabled: Option<bool>,
    /// A new email address; `Some(None)` clears it.
    pub email: Option<Option<String>>,
    /// A new verified flag. Without it a changed email becomes unverified.
    pub email_verified: Option<bool>,
    /// A new password.
    pub password: Option<String>,
    /// The caller's sign-in is not recent: refuse a [`SensitiveChange`] with
    /// [`Error::RecentSignInRequired`]. The admin API sets it; in-process
    /// callers leave it off.
    pub stale_sign_in: bool,
}

/// A change to a user that gives a way into the account or more power, so a
/// stolen session must not make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitiveChange {
    /// Makes the user an enabled administrator (admin flag set, or an admin
    /// enabled again).
    Promotion,
    /// Sets a password: whoever sets it can sign in with it.
    Password,
    /// Changes the email address or marks it verified: apps that sign in
    /// through kownip read it, and one that links accounts by verified email
    /// would hand the account to whoever owns the address.
    Email,
}

/// The first change in `update` that needs a recent sign-in, if any.
/// `new_email` is the normalized address the update sets.
fn sensitive_change(
    user: &User,
    was_enabled_admin: bool,
    will_be_enabled_admin: bool,
    update: &Update,
    new_email: Option<&Option<String>>,
) -> Option<SensitiveChange> {
    if !was_enabled_admin && will_be_enabled_admin {
        return Some(SensitiveChange::Promotion);
    }
    if update.password.is_some() {
        return Some(SensitiveChange::Password);
    }
    let email_changes = new_email.is_some_and(|email| *email != user.email);
    let verifies = update.email_verified == Some(true) && !user.email_verified;
    if email_changes || verifies {
        return Some(SensitiveChange::Email);
    }
    None
}

/// A checked password sign-in: the user, and the stored hash the password
/// matched, so the session can be refused when the password changed between
/// the check and the insert.
#[derive(Debug, Clone)]
pub struct Verified {
    /// The user who signed in.
    pub user: User,
    password_hash: String,
}

/// A freshly issued login: the token handed to the client and the session row
/// that was stored for it.
#[derive(Debug, Clone)]
pub struct NewSession {
    /// The token to hand the client.
    pub token: String,
    /// The stored session.
    pub session: AuthSession,
}

/// The stored form of a session token: hex of its SHA-256.
pub fn hash_token(token: &str) -> String {
    use sha2::Digest as _;
    let sum = sha2::Sha256::digest(token.as_bytes());
    hex::encode(sum)
}

#[cfg(test)]
mod tests;

/// Revokes at `at`, in `tx`, the open sessions that signed in through any of
/// the outside account links `link_ids`, and answers their ids. The caller
/// deletes the links in the same transaction and, after it commits, ends
/// the sessions with [`Service::sessions_ended`].
pub async fn revoke_link_sessions_on(
    tx: &mut db::Tx,
    link_ids: &[String],
    at: Timestamp,
) -> std::result::Result<Vec<String>, db::Error> {
    if link_ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; link_ids.len()].join(", ");
    let mut select = tx.query(&format!(
        "SELECT id FROM auth_sessions WHERE signin_link_id IN ({marks}) AND revoked_at IS NULL"
    ));
    for id in link_ids {
        select = select.bind(id.clone());
    }
    let ids = tx
        .fetch_all(select)
        .await?
        .iter()
        .map(|row| row.get("id"))
        .collect::<std::result::Result<Vec<String>, _>>()?;
    let mut update = tx
        .query(&format!(
            "UPDATE auth_sessions SET revoked_at = ? \
             WHERE signin_link_id IN ({marks}) AND revoked_at IS NULL"
        ))
        .bind(at.0);
    for id in link_ids {
        update = update.bind(id.clone());
    }
    tx.execute(update).await?;
    Ok(ids)
}

/// Clears, in `tx`, the link of sessions that signed in through link
/// `link_id`, which the caller deletes while keeping those sessions open: no
/// session points at a link that is gone.
pub async fn forget_link_on(tx: &mut db::Tx, link_id: &str) -> std::result::Result<(), db::Error> {
    tx.execute(
        tx.query("UPDATE auth_sessions SET signin_link_id = NULL WHERE signin_link_id = ?")
            .bind(link_id.to_string()),
    )
    .await?;
    Ok(())
}
