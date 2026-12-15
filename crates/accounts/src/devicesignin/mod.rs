//! Device sign-in: a device with no keyboard (a TV app) signs in as a user
//! who approves it from a signed-in session.
//!
//! 1. The device starts a sign-in with its app and device names. It gets a
//!    long random secret, which it keeps, and a six-digit code, which it shows.
//! 2. The user types the code in a signed-in app and approves (or denies) it.
//!    The approval binds the sign-in to that user.
//! 3. The device polls with its secret until the sign-in is approved, then
//!    redeems the secret for a session of that user from the device's id. A
//!    retry of the redeem gives the same session.
//!
//! A sign-in expires [`TTL`] after it starts, but an approval leaves the
//! device at least [`REDEEM_TIME`] to redeem. Only the SHA-256 of the secret
//! is stored. The session token is stored sealed with a key made from the
//! secret, so a retry can return it and a database read alone cannot.

use std::net::IpAddr;
use std::sync::Arc;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use crate::auth::{self, Limiter};
use crate::users;
use moss_platform::db::{self, Db, Row};
use moss_platform::random;
use moss_platform::ratelimit::SlidingWindow;
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};

/// How long a sign-in works after it starts.
pub const TTL: Duration = Duration(10 * MINUTE.0);
/// The shortest time a device has to redeem after the approval. An approval
/// near the end of [`TTL`] moves the expiry out to it.
pub const REDEEM_TIME: Duration = Duration(2 * MINUTE.0);
/// The number of digits in a code.
pub const CODE_DIGITS: usize = 6;
/// The longest device field, in characters.
pub const MAX_FIELD_CHARS: usize = 128;
/// How many sign-ins one client address may start per [`START_WINDOW`].
pub const STARTS_PER_WINDOW: usize = 10;
/// The window of [`STARTS_PER_WINDOW`].
pub const START_WINDOW: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// The most sign-ins that may wait at one time. It keeps the codes sparse, so
/// a typing error is not likely to hit the code of another device.
pub const MAX_WAITING: i64 = 1_000;
/// The longest secret text that is looked up, in bytes.
const MAX_SECRET_BYTES: usize = 128;
/// The bound on the client addresses the start limit keeps.
const MAX_START_KEYS: usize = 10_000;
/// How many new codes a start tries when a code is in use.
const CODE_TRIES: usize = 8;
/// The domain of the key that seals the session token.
const SEAL_DOMAIN: &[u8] = b"kownip device sign-in session seal\n";

/// What a device says about itself when it starts a sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The name of the app, such as "Infuse".
    pub app_name: String,
    /// The version of the app.
    pub app_version: String,
    /// An id the device keeps for itself.
    pub device_id: String,
    /// The name of the device, such as "Living room TV".
    pub device_name: String,
}

/// A started sign-in. The device keeps the secret and shows the code.
#[derive(Debug, Clone)]
pub struct Started {
    /// The secret the device polls and redeems with.
    pub secret: String,
    /// The code the user types.
    pub code: String,
    /// The device, with its fields trimmed.
    pub device: Device,
    /// When it started.
    pub created_at: Timestamp,
    /// When the sign-in stops working.
    pub expires_at: Timestamp,
}

/// Whether a user approved a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nobody approved it yet.
    Pending,
    /// A user approved it.
    Approved,
}

/// A sign-in that has not expired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Whether it is approved.
    pub state: State,
    /// The code the device shows.
    pub code: String,
    /// The device.
    pub device: Device,
    /// When it started.
    pub created_at: Timestamp,
    /// When it stops working.
    pub expires_at: Timestamp,
}

/// A redeemed sign-in: the session of the user who approved it.
#[derive(Debug, Clone)]
pub struct Redeemed {
    /// The session.
    pub session: auth::LoginResult,
    /// The device that signed in.
    pub device: Device,
}

/// A device sign-in error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A device field is empty, too long or has control characters. It
    /// names the field.
    #[error("device sign-in: {0} must be 1 to 128 characters")]
    InvalidDevice(&'static str),
    /// No sign-in has the code or secret: it is unknown, denied or expired,
    /// or its session ended.
    #[error("device sign-in: unknown, denied or expired")]
    NotFound,
    /// The sign-in is approved already.
    #[error("device sign-in: already approved")]
    Approved,
    /// Nobody approved the sign-in yet.
    #[error("device sign-in: not approved yet")]
    Pending,
    /// Too many wrong codes from one user; retry after the wait.
    #[error("device sign-in: too many wrong codes; retry after {0}")]
    TooManyAttempts(Duration),
    /// Too many starts from one client address, or too many sign-ins wait;
    /// retry after the wait.
    #[error("device sign-in: too many sign-ins started; retry after {0:?}")]
    RateLimited(std::time::Duration),
    /// A users error.
    #[error(transparent)]
    Users(#[from] users::Error),
    /// An auth error.
    #[error(transparent)]
    Auth(#[from] auth::Error),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// The result of a device sign-in operation.
pub type Result<T> = std::result::Result<T, Error>;

/// Starts, approves and redeems device sign-ins.
pub struct Service {
    db: Db,
    users: Arc<users::Service>,
    auth: Arc<auth::Service>,
    now: users::Clock,
    /// Starts per client address.
    starts: SlidingWindow<String>,
    /// Wrong codes per user.
    guesses: Limiter,
    /// Lets one redeem at a time issue and seal a session. A redeem ends the
    /// user's other session from the device, so two at the same time would
    /// end each other's session.
    redeem_mu: tokio::sync::Mutex<()>,
}

/// A row of `device_signins`.
struct Entry {
    id: String,
    status: Status,
    user_id: Option<String>,
    session_seal: Option<String>,
}

const COLUMNS: &str = "id, code, app_name, app_version, device_id, device_name, created_at, \
                       expires_at, user_id, session_seal";

impl Service {
    /// A service over `db` that issues sessions with `auth` and reads time
    /// from `now`.
    pub fn new(
        db: Db,
        users: Arc<users::Service>,
        auth: Arc<auth::Service>,
        now: users::Clock,
    ) -> Service {
        Service {
            db,
            users,
            auth,
            starts: SlidingWindow::with_clock(START_WINDOW, MAX_START_KEYS, Arc::clone(&now)),
            guesses: Limiter::new(Arc::clone(&now)),
            redeem_mu: tokio::sync::Mutex::new(()),
            now,
        }
    }

    /// Starts a sign-in for `device` from the client address `client`. One
    /// address may start [`STARTS_PER_WINDOW`] sign-ins per [`START_WINDOW`],
    /// and at most [`MAX_WAITING`] may wait at one time. Expired sign-ins are
    /// deleted here.
    pub async fn start(&self, device: Device, client: Option<IpAddr>) -> Result<Started> {
        let device = clean(device)?;
        if let Some(ip) = client {
            self.starts
                .take(&auth::address_key(ip), STARTS_PER_WINDOW)
                .map_err(Error::RateLimited)?;
        }
        let secret = URL_SAFE_NO_PAD.encode(random::bytes::<32>());
        let now = (self.now)();
        let expires_at = now.add(TTL);

        let mut tx = self.db.begin().await?;
        tx.execute(
            tx.query("DELETE FROM device_signins WHERE expires_at <= ?")
                .bind(now.0),
        )
        .await?;
        let waiting: i64 = tx
            .fetch_one(tx.query("SELECT COUNT(*) AS n FROM device_signins"))
            .await?
            .get("n")?;
        if waiting >= MAX_WAITING {
            return Err(Error::RateLimited(std::time::Duration::from_secs(60)));
        }
        for _ in 0..CODE_TRIES {
            let code = random::code(b"0123456789", CODE_DIGITS);
            let n = tx
                .execute(
                    tx.query(
                        "INSERT INTO device_signins (id, secret_hash, code, app_name, app_version, \
                         device_id, device_name, created_at, expires_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (code) DO NOTHING",
                    )
                    .bind(random::hex(16))
                    .bind(users::hash_token(&secret))
                    .bind(code.clone())
                    .bind(device.app_name.clone())
                    .bind(device.app_version.clone())
                    .bind(device.device_id.clone())
                    .bind(device.device_name.clone())
                    .bind(now.0)
                    .bind(expires_at.0),
                )
                .await?;
            if n == 1 {
                tx.commit().await?;
                return Ok(Started {
                    secret,
                    code,
                    device,
                    created_at: now,
                    expires_at,
                });
            }
        }
        Err(Error::RateLimited(std::time::Duration::from_secs(60)))
    }

    /// The sign-in of `secret`. An unknown, denied or expired one is
    /// [`Error::NotFound`].
    pub async fn poll(&self, secret: &str) -> Result<Status> {
        Ok(self.by_secret(secret).await?.status)
    }

    /// The waiting sign-in with `code`, for user `user_id` to look at before
    /// approving. An unknown code counts as a wrong code of the user.
    pub async fn find(&self, user_id: &str, code: &str) -> Result<Status> {
        let entry = self.by_code_counted(user_id, code).await?;
        if entry.user_id.is_some() {
            return Err(Error::Approved);
        }
        Ok(entry.status)
    }

    /// Approves the sign-in with `code` as user `user_id`: the device can
    /// then redeem it for a session of that user. The sign-in then works for
    /// at least [`REDEEM_TIME`]. An unknown code counts as a wrong code of
    /// the user.
    pub async fn approve(&self, user_id: &str, code: &str) -> Result<Status> {
        let entry = self.by_code_counted(user_id, code).await?;
        let now = (self.now)();
        let expires_at = entry.status.expires_at.max(now.add(REDEEM_TIME));
        let n = self
            .db
            .query(
                "UPDATE device_signins SET user_id = ?, approved_at = ?, expires_at = ? \
                 WHERE id = ? AND user_id IS NULL AND expires_at > ?",
            )
            .bind(user_id.to_string())
            .bind(now.0)
            .bind(expires_at.0)
            .bind(entry.id.clone())
            .bind(now.0)
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(self.gone_or_approved(&entry.id).await?);
        }
        Ok(Status {
            state: State::Approved,
            expires_at,
            ..entry.status
        })
    }

    /// Denies the waiting sign-in with `code`: it is deleted, and the device
    /// gets [`Error::NotFound`]. An unknown code counts as a wrong code of
    /// the user.
    pub async fn deny(&self, user_id: &str, code: &str) -> Result<()> {
        let entry = self.by_code_counted(user_id, code).await?;
        let n = self
            .db
            .query("DELETE FROM device_signins WHERE id = ? AND user_id IS NULL")
            .bind(entry.id.clone())
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(self.gone_or_approved(&entry.id).await?);
        }
        Ok(())
    }

    /// Exchanges the secret of an approved sign-in for a session of the user
    /// who approved it, from the device id the sign-in started with: it ends
    /// the user's other session from that device. A retry gives the same
    /// session while the sign-in has not expired; when that session has
    /// ended, the retry is [`Error::NotFound`]. One sign-in never gives a
    /// second session.
    pub async fn redeem(&self, secret: &str) -> Result<Redeemed> {
        let _one_at_a_time = self.redeem_mu.lock().await;
        let entry = self.by_secret(secret).await?;
        let Some(user_id) = entry.user_id.as_deref() else {
            return Err(Error::Pending);
        };
        if let Some(seal) = entry.session_seal.as_deref() {
            return self.sealed_session(secret, seal, entry.status.device).await;
        }
        let user = match self.users.by_id(user_id).await {
            Ok(user) if !user.disabled => user,
            Ok(_) | Err(users::Error::NotFound) => return Err(Error::NotFound),
            Err(e) => return Err(e.into()),
        };
        let session = self
            .auth
            .issue_device_session(&user, &entry.status.device.device_id)
            .await?;
        let n = self
            .db
            .query(
                "UPDATE device_signins SET session_seal = ? \
                 WHERE id = ? AND session_seal IS NULL",
            )
            .bind(seal(secret, &session.token))
            .bind(entry.id.clone())
            .execute(&self.db)
            .await?;
        if n == 0 {
            // The sign-in was deleted (it expired) while the session was issued.
            self.auth.logout(&session.token).await?;
            return Err(Error::NotFound);
        }
        Ok(Redeemed {
            session,
            device: entry.status.device,
        })
    }

    /// The session sealed in `seal` by an earlier redeem, while it is open.
    async fn sealed_session(&self, secret: &str, seal: &str, device: Device) -> Result<Redeemed> {
        let token = unseal(secret, seal).ok_or(Error::NotFound)?;
        match self.users.lookup_session(&token).await {
            Ok((session, user)) => Ok(Redeemed {
                session: auth::LoginResult {
                    token,
                    expires_at: session.expires_at,
                    user,
                    session,
                },
                device,
            }),
            Err(users::Error::NotFound) => Err(Error::NotFound),
            Err(e) => Err(e.into()),
        }
    }

    /// The sign-in with `code` that has not expired. A miss counts as a wrong
    /// code of `user_id`, and a user with too many is refused first.
    async fn by_code_counted(&self, user_id: &str, code: &str) -> Result<Entry> {
        let slot = self
            .guesses
            .reserve(user_id)
            .map_err(Error::TooManyAttempts)?;
        let entry = if code.len() == CODE_DIGITS && code.bytes().all(|b| b.is_ascii_digit()) {
            self.entry("code", code).await?
        } else {
            None
        };
        match entry {
            Some(entry) => {
                drop(slot);
                Ok(entry)
            }
            None => {
                slot.keep();
                Err(Error::NotFound)
            }
        }
    }

    /// The sign-in of `secret` that has not expired.
    async fn by_secret(&self, secret: &str) -> Result<Entry> {
        if secret.is_empty() || secret.len() > MAX_SECRET_BYTES {
            return Err(Error::NotFound);
        }
        self.entry("secret_hash", &users::hash_token(secret))
            .await?
            .ok_or(Error::NotFound)
    }

    /// Why a change to the sign-in `id` found no row: it is approved, or it
    /// is gone.
    async fn gone_or_approved(&self, id: &str) -> Result<Error> {
        Ok(match self.entry("id", id).await? {
            Some(entry) if entry.user_id.is_some() => Error::Approved,
            _ => Error::NotFound,
        })
    }

    /// The sign-in whose `column` is `value`, if it has not expired.
    async fn entry(&self, column: &'static str, value: &str) -> Result<Option<Entry>> {
        let query =
            format!("SELECT {COLUMNS} FROM device_signins WHERE {column} = ? AND expires_at > ?");
        let row = self
            .db
            .query(&query)
            .bind(value.to_string())
            .bind((self.now)().0)
            .fetch_optional(&self.db)
            .await?;
        row.map(|row| scan(&row)).transpose()
    }
}

fn scan(row: &Row) -> Result<Entry> {
    let user_id: Option<String> = row.get("user_id")?;
    Ok(Entry {
        id: row.get("id")?,
        status: Status {
            state: if user_id.is_some() {
                State::Approved
            } else {
                State::Pending
            },
            code: row.get("code")?,
            device: Device {
                app_name: row.get("app_name")?,
                app_version: row.get("app_version")?,
                device_id: row.get("device_id")?,
                device_name: row.get("device_name")?,
            },
            created_at: Timestamp(row.get("created_at")?),
            expires_at: Timestamp(row.get("expires_at")?),
        },
        user_id,
        session_seal: row.get("session_seal")?,
    })
}

/// `device` with each field trimmed, or the first field that is empty, too
/// long or holds a control character.
fn clean(device: Device) -> Result<Device> {
    fn field(value: String, name: &'static str) -> Result<String> {
        let value = value.trim();
        let chars = value.chars().count();
        if chars == 0 || chars > MAX_FIELD_CHARS || value.chars().any(char::is_control) {
            return Err(Error::InvalidDevice(name));
        }
        Ok(value.to_string())
    }
    Ok(Device {
        app_name: field(device.app_name, "app_name")?,
        app_version: field(device.app_version, "app_version")?,
        device_id: field(device.device_id, "device_id")?,
        device_name: field(device.device_name, "device_name")?,
    })
}

/// `len` bytes of key made from `secret`: SHA-256 blocks of the seal domain,
/// a block number and the secret.
fn key(secret: &str, len: usize) -> Vec<u8> {
    use sha2::Digest as _;
    let mut out = Vec::with_capacity(len + 32);
    let mut block: u8 = 0;
    while out.len() < len {
        let mut hasher = sha2::Sha256::new();
        hasher.update(SEAL_DOMAIN);
        hasher.update([block]);
        hasher.update(secret.as_bytes());
        out.extend_from_slice(&hasher.finalize());
        block = block.wrapping_add(1);
    }
    out.truncate(len);
    out
}

/// `token` sealed with the key of `secret`, as hex.
fn seal(secret: &str, token: &str) -> String {
    let key = key(secret, token.len());
    let sealed: Vec<u8> = token.bytes().zip(key).map(|(t, k)| t ^ k).collect();
    hex::encode(sealed)
}

/// The token in `sealed`, opened with the key of `secret`.
fn unseal(secret: &str, sealed: &str) -> Option<String> {
    let sealed = hex::decode(sealed).ok()?;
    let key = key(secret, sealed.len());
    String::from_utf8(sealed.iter().zip(key).map(|(s, k)| s ^ k).collect()).ok()
}

#[cfg(test)]
mod tests;
