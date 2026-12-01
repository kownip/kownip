//! Access keys: long-lived, revocable credentials other apps read file
//! bytes with (`access_keys`).
//!
//! A key acts as its user: what it may read is the user's library
//! visibility, checked on every request. The secret is `ksk_` + base64url of
//! 32 random bytes, shown once when the key is made and never stored: moss
//! keeps only its SHA-256 ([`MacKey`]). The secret has full entropy, so a
//! plain hash is enough. HTTP Basic finds a key by that hash (an indexed
//! lookup), and per-file URL macs ([`mac`]) are keyed by it, so moss can make
//! them without the secret. A revoked key is kept, so its "last used" stays
//! visible, and refused.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use hmac::{Hmac, Mac as _};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::platform::db::{self, Db, Row};
use crate::platform::identity;
use crate::platform::secrets::Secret;
use crate::timestamp::Timestamp;

/// The prefix of a key's secret.
pub const SECRET_PREFIX: &str = "ksk_";

/// How many bytes of the HMAC a URL carries.
const MAC_BYTES: usize = 16;

/// How long a key's `last_used_at` may lag: a key in use is written at most
/// once per this many milliseconds, not on every request.
pub const LAST_USED_EVERY_MS: i64 = 60_000;

/// An access key as the admin API lists it. The secret is never in it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AccessKey {
    /// The key id (in its URLs).
    pub id: String,
    /// What the key is for, as the admin named it.
    pub name: String,
    /// The user the key acts as.
    pub user_id: String,
    /// That user's sign-in name.
    pub username: String,
    /// When it was made.
    pub created_at: Timestamp,
    /// When it last opened a file; `None` if never. Lags by up to a minute.
    pub last_used_at: Option<Timestamp>,
    /// When it was revoked; `None` while it works.
    pub revoked_at: Option<Timestamp>,
}

/// The SHA-256 of a key's secret: what moss stores, finds a key by, and
/// keys URL macs with. It grants what the secret's URLs grant, so it is
/// never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct MacKey([u8; 32]);

impl MacKey {
    /// The key of `secret`.
    pub fn of(secret: &Secret) -> MacKey {
        MacKey(Sha256::digest(secret.reveal().as_bytes()).into())
    }

    /// The stored form: lowercase hex.
    fn hex(&self) -> String {
        hex::encode(self.0)
    }

    /// The key from its stored form.
    fn from_hex(text: &str) -> Result<MacKey, db::Error> {
        let mut out = [0u8; 32];
        hex::decode_to_slice(text, &mut out)
            .map_err(|e| db::Error::Column(format!("access_keys.secret_sha256: {e}")))?;
        Ok(MacKey(out))
    }
}

impl std::fmt::Debug for MacKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MacKey(..)")
    }
}

/// A key's id and mac key: what makes and checks its URLs.
#[derive(Debug, Clone)]
pub struct Credential {
    /// The key id.
    pub id: String,
    /// The SHA-256 of its secret.
    pub key: MacKey,
}

/// A key that may be used: not revoked, and its user not disabled.
#[derive(Debug, Clone)]
pub struct Holder {
    /// The key's id and mac key.
    pub credential: Credential,
    /// The user it acts as.
    pub user: identity::User,
    /// When it was last recorded as used.
    pub last_used_at: Option<Timestamp>,
}

/// Why a key cannot be made.
#[derive(Debug)]
pub enum CreateError {
    /// No user has the id.
    UnknownUser,
    /// The database failed.
    Db(db::Error),
}

impl From<db::Error> for CreateError {
    fn from(e: db::Error) -> CreateError {
        CreateError::Db(e)
    }
}

/// The `access_keys` table.
#[derive(Clone)]
pub struct Keys {
    db: Db,
    /// Run after a key is revoked. Shared by every clone.
    revoked: std::sync::Arc<crate::platform::hooks::Hooks>,
}

/// The listed columns, joined with the user.
const COLUMNS: &str =
    "k.id, k.name, k.user_id, u.username, k.created_at, k.last_used_at, k.revoked_at";

impl Keys {
    /// The keys in `db`.
    pub fn new(db: Db) -> Keys {
        Keys {
            db,
            revoked: Default::default(),
        }
    }

    /// Runs `hook` after each revoke that revokes a key (the `.strm` export
    /// wakes on it).
    pub fn on_revoke(&self, hook: crate::platform::hooks::Hook) {
        self.revoked.add(hook);
    }

    /// Makes a key for `user_id` and returns it with its secret, which is
    /// never shown again.
    pub async fn create(
        &self,
        name: &str,
        user_id: &str,
        now: Timestamp,
    ) -> Result<(AccessKey, Secret), CreateError> {
        let user = self
            .db
            .query("SELECT username FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.db)
            .await?;
        let Some(user) = user else {
            return Err(CreateError::UnknownUser);
        };
        let username: String = user.get_index(0)?;
        let id = crate::catalog::new_id();
        let secret = new_secret();
        self.db
            .query(
                "INSERT INTO access_keys (id, name, user_id, secret_sha256, created_at) \
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id.as_str())
            .bind(name)
            .bind(user_id)
            .bind(MacKey::of(&secret).hex())
            .bind(now.0)
            .execute(&self.db)
            .await?;
        let key = AccessKey {
            id,
            name: name.to_string(),
            user_id: user_id.to_string(),
            username,
            created_at: now,
            last_used_at: None,
            revoked_at: None,
        };
        Ok((key, secret))
    }

    /// Every key, newest first.
    pub async fn list(&self) -> Result<Vec<AccessKey>, db::Error> {
        let rows = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM access_keys k JOIN users u ON u.id = k.user_id \
                 ORDER BY k.created_at DESC, k.id DESC"
            ))
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(key_of).collect()
    }

    /// The key `id`, or `None` when there is none.
    pub async fn get(&self, id: &str) -> Result<Option<AccessKey>, db::Error> {
        let row = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM access_keys k JOIN users u ON u.id = k.user_id \
                 WHERE k.id = ?"
            ))
            .bind(id)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(key_of).transpose()
    }

    /// Revokes the key `id`. A key already revoked keeps its first time.
    /// Returns the key after, or `None` when there is none.
    pub async fn revoke(&self, id: &str, now: Timestamp) -> Result<Option<AccessKey>, db::Error> {
        let revoked = self
            .db
            .query("UPDATE access_keys SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(now.0)
            .bind(id)
            .execute(&self.db)
            .await?;
        if revoked > 0 {
            self.revoked.fire();
        }
        self.get(id).await
    }

    /// The key `id` when it may be used, with its user. An unknown key, a
    /// revoked key and a key of a disabled user are `None`.
    pub async fn holder(&self, id: &str) -> Result<Option<Holder>, db::Error> {
        let row = self
            .db
            .query(&format!(
                "SELECT {HOLDER} FROM access_keys k JOIN users u ON u.id = k.user_id \
                 WHERE k.id = ? AND k.revoked_at IS NULL AND u.disabled = ?"
            ))
            .bind(id)
            .bind(false)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(holder_of).transpose()
    }

    /// The key whose secret is `secret` when it may be used, with its user:
    /// how HTTP Basic (WebDAV) finds a key, since the password is the only
    /// credential. The lookup is by the secret's SHA-256 on a unique index;
    /// the found hash is compared again in constant time. An unknown secret,
    /// a revoked key and a key of a disabled user are `None`.
    pub async fn holder_by_secret(&self, secret: &str) -> Result<Option<Holder>, db::Error> {
        if !secret.starts_with(SECRET_PREFIX) {
            return Ok(None);
        }
        let key = MacKey::of(&Secret::new(secret.to_string()));
        let row = self
            .db
            .query(&format!(
                "SELECT {HOLDER} FROM access_keys k JOIN users u ON u.id = k.user_id \
                 WHERE k.secret_sha256 = ? AND k.revoked_at IS NULL AND u.disabled = ?"
            ))
            .bind(key.hex())
            .bind(false)
            .fetch_optional(&self.db)
            .await?;
        let Some(holder) = row.as_ref().map(holder_of).transpose()? else {
            return Ok(None);
        };
        Ok(bool::from(holder.credential.key.0.ct_eq(&key.0)).then_some(holder))
    }

    /// Records that `holder` was used at `now`, unless it was recorded less
    /// than [`LAST_USED_EVERY_MS`] ago. Called once per request, so a busy
    /// key is written about once a minute, never per read.
    pub async fn touch(&self, holder: &Holder, now: Timestamp) -> Result<(), db::Error> {
        if holder
            .last_used_at
            .is_some_and(|at| now.0 - at.0 < LAST_USED_EVERY_MS)
        {
            return Ok(());
        }
        // The condition repeats the check, so requests racing past it write
        // once.
        self.db
            .query(
                "UPDATE access_keys SET last_used_at = ? \
                 WHERE id = ? AND (last_used_at IS NULL OR last_used_at <= ?)",
            )
            .bind(now.0)
            .bind(holder.credential.id.as_str())
            .bind(now.0 - LAST_USED_EVERY_MS)
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

/// A usable key's columns, joined with the user, for [`holder_of`].
const HOLDER: &str = "k.id, k.secret_sha256, k.last_used_at, u.id, u.username, u.display_name, \
                      u.is_admin";

/// A holder from a row of [`HOLDER`].
fn holder_of(row: &Row) -> Result<Holder, db::Error> {
    Ok(Holder {
        credential: Credential {
            id: row.get_index(0)?,
            key: MacKey::from_hex(&row.get_index::<String>(1)?)?,
        },
        last_used_at: row.get_index::<Option<i64>>(2)?.map(Timestamp),
        user: identity::User {
            id: row.get_index(3)?,
            username: row.get_index(4)?,
            display_name: row.get_index(5)?,
            is_admin: row.get_index(6)?,
        },
    })
}

/// A listed key from a row of [`COLUMNS`].
fn key_of(row: &Row) -> Result<AccessKey, db::Error> {
    Ok(AccessKey {
        id: row.get_index(0)?,
        name: row.get_index(1)?,
        user_id: row.get_index(2)?,
        username: row.get_index(3)?,
        created_at: Timestamp(row.get_index(4)?),
        last_used_at: row.get_index::<Option<i64>>(5)?.map(Timestamp),
        revoked_at: row.get_index::<Option<i64>>(6)?.map(Timestamp),
    })
}

/// A new secret: `ksk_` + base64url (no padding) of 32 random bytes.
fn new_secret() -> Secret {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("system random source");
    Secret::new(format!("{SECRET_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// The mac of file `file_id` under `key`: the first 16 bytes of
/// HMAC-SHA256(key, `file:<file id>`), base64url without padding.
pub fn mac(key: &MacKey, file_id: &str) -> String {
    URL_SAFE_NO_PAD.encode(&raw_mac(key, file_id)[..MAC_BYTES])
}

/// Whether `given` is the mac of `file_id` under `key`, compared in
/// constant time.
pub fn verify(key: &MacKey, file_id: &str, given: &str) -> bool {
    let Ok(given) = URL_SAFE_NO_PAD.decode(given) else {
        return false;
    };
    let want = raw_mac(key, file_id);
    given.len() == MAC_BYTES && bool::from(want[..MAC_BYTES].ct_eq(&given))
}

/// HMAC-SHA256(key, `file:<file id>`).
fn raw_mac(key: &MacKey, file_id: &str) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(&key.0).expect("hmac accepts any key length");
    mac.update(b"file:");
    mac.update(file_id.as_bytes());
    mac.finalize().into_bytes().into()
}
