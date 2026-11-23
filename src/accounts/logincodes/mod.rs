//! One-time login codes. An administrator creates a code for a user, for
//! example so a new user can sign in once and add a passkey. The user
//! redeems it once for a normal session. Only the SHA-256 of a code is
//! stored. A user has one working code at a time: a newer code cancels the
//! earlier unused ones.
//!
//! There is no rate limiter. A code holds 256 bits of randomness, so guessing
//! one is not feasible, and a shared limiter would let anyone lock real users
//! out of their codes.

use std::sync::Arc;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use super::users;
use crate::platform::db::{self, Db};
use crate::timestamp::{Timestamp, DAY, MINUTE};

/// The lifetime of a code when the caller gives none, in minutes.
pub const DEFAULT_TTL_MINUTES: i64 = 60;
/// The longest lifetime of a code, in minutes (seven days).
pub const MAX_TTL_MINUTES: i64 = 7 * 24 * 60;
/// The longest code text `redeem` looks up, in bytes.
const MAX_CODE_BYTES: usize = 128;
/// Spent and expired rows are kept this long before they are deleted.
const KEEP_ROWS: crate::timestamp::Duration = crate::timestamp::Duration(7 * DAY.0);

/// A freshly created code. The code text is shown once and not stored.
#[derive(Debug, Clone)]
pub struct Created {
    /// The code to hand to the user.
    pub code: String,
    /// When the code stops working.
    pub expires_at: Timestamp,
}

/// A login codes error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A lifetime outside 1 to 10080 minutes.
    #[error("login codes: ttl_minutes must be 1 to 10080")]
    InvalidTtl,
    /// A code that is unknown, used, expired, or of a disabled user.
    #[error("login codes: invalid, used or expired code")]
    Invalid,
    /// A users error.
    #[error(transparent)]
    Users(#[from] users::Error),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// The result of a login codes operation.
pub type Result<T> = std::result::Result<T, Error>;

/// Creates and redeems one-time login codes.
pub struct Service {
    db: Db,
    users: Arc<users::Service>,
    now: users::Clock,
}

impl Service {
    /// A service over `db` that looks users up in `users` and reads time
    /// from `now`.
    pub fn new(db: Db, users: Arc<users::Service>, now: users::Clock) -> Service {
        Service { db, users, now }
    }

    /// Creates a code for `user_id` on behalf of administrator `created_by`.
    /// `ttl_minutes` defaults to [`DEFAULT_TTL_MINUTES`]. The user's earlier
    /// unused codes stop working.
    pub async fn create(
        &self,
        user_id: &str,
        created_by: &str,
        ttl_minutes: Option<i64>,
    ) -> Result<Created> {
        let ttl = ttl_minutes.unwrap_or(DEFAULT_TTL_MINUTES);
        if !(1..=MAX_TTL_MINUTES).contains(&ttl) {
            return Err(Error::InvalidTtl);
        }
        self.users.by_id(user_id).await?;

        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes)
            .map_err(|e| users::Error::Message(format!("read code: {e}")))?;
        let code = URL_SAFE_NO_PAD.encode(bytes);
        let id = users::new_id(16)?;
        let now = (self.now)();
        let expires_at = now.add(MINUTE * ttl);
        let cutoff = now.sub(KEEP_ROWS).0;

        let mut tx = self.db.begin().await?;
        tx.execute(
            tx.query("UPDATE login_codes SET used_at = ? WHERE user_id = ? AND used_at IS NULL")
                .bind(now.0)
                .bind(user_id.to_string()),
        )
        .await?;
        tx.execute(
            tx.query("DELETE FROM login_codes WHERE expires_at < ? OR used_at < ?")
                .bind(cutoff)
                .bind(cutoff),
        )
        .await?;
        tx.execute(
            tx.query(
                "INSERT INTO login_codes (id, user_id, code_hash, created_by, created_at, expires_at) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(user_id.to_string())
            .bind(users::hash_token(&code))
            .bind(created_by.to_string())
            .bind(now.0)
            .bind(expires_at.0),
        )
        .await?;
        tx.commit().await?;
        Ok(Created { code, expires_at })
    }

    /// Redeems `code` once and returns its user. The code is consumed even
    /// when the user turns out to be disabled.
    pub async fn redeem(&self, code: &str) -> Result<users::User> {
        if code.is_empty() || code.len() > MAX_CODE_BYTES {
            return Err(Error::Invalid);
        }
        let hash = users::hash_token(code);
        let now = (self.now)().0;
        let claimed = self
            .db
            .query(
                "UPDATE login_codes SET used_at = ? \
                 WHERE code_hash = ? AND used_at IS NULL AND expires_at > ?",
            )
            .bind(now)
            .bind(hash.clone())
            .bind(now)
            .execute(&self.db)
            .await?;
        if claimed == 0 {
            return Err(Error::Invalid);
        }
        let row = self
            .db
            .query("SELECT user_id FROM login_codes WHERE code_hash = ?")
            .bind(hash)
            .fetch_one(&self.db)
            .await?;
        let user_id: String = row.get("user_id")?;
        match self.users.by_id(&user_id).await {
            Ok(user) if !user.disabled => Ok(user),
            Ok(_) | Err(users::Error::NotFound) => Err(Error::Invalid),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests;
