//! Refresh tokens. A token is 32 random bytes, base64url; only its hash is
//! stored. Every token that descends from one authorization code belongs to a
//! "family". Using a token rotates it: the old one is marked rotated and a new
//! one takes its place. The old token still works for [`GRACE_MS`], so a
//! retried or parallel refresh does not sign the app out. A rotated token used
//! after that is reuse, and revokes the whole family.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use super::clients::MAX_ACCESS_TTL_S;
use crate::accounts::users;
use crate::platform::db::{self, Db, Row};

/// How long a rotated token still works, in milliseconds. The window starts at
/// the first rotation and is never extended.
pub const GRACE_MS: i64 = 30_000;
/// The longest token text looked up, in bytes.
const MAX_TOKEN_BYTES: usize = 128;

/// Why a refresh token was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    /// Unknown, expired, revoked, rotated too long ago, or of another client.
    #[error("invalid refresh token: {0}")]
    Invalid(&'static str),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// A stored refresh token, without its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The row id.
    pub id: String,
    /// The family the token belongs to.
    pub family_id: String,
    /// The client the token was issued to.
    pub client_id: String,
    /// The user the token was issued for.
    pub user_id: String,
    /// The granted scopes, space separated.
    pub scope: String,
    /// When the user signed in, in Unix ms.
    pub auth_time: i64,
    /// When the token was issued, in Unix ms.
    pub created_at: i64,
    /// When the token stops working, in Unix ms.
    pub expires_at: i64,
    /// When the token was first rotated, in Unix ms.
    pub rotated_at: Option<i64>,
    /// When the token was revoked, in Unix ms.
    pub revoked_at: Option<i64>,
}

/// The result of a rotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rotated {
    /// The new refresh token.
    pub token: String,
    /// The user the family belongs to.
    pub user_id: String,
    /// The family's granted scopes.
    pub scope: String,
    /// When the user signed in, in Unix ms.
    pub auth_time: i64,
    /// The family id.
    pub family_id: String,
}

/// The refresh token store.
#[derive(Clone)]
pub struct Refresh {
    db: Db,
    now: users::Clock,
}

/// Inserts a token row unless its family (the last bind) already has a
/// revoked row, so a token minted while its family is being revoked never
/// outlives the revocation.
const INSERT_UNLESS_REVOKED: &str = "INSERT INTO oidc_refresh_tokens (id, token_hash, family_id, \
     client_id, user_id, scope, auth_time, created_at, expires_at) \
     SELECT ?, ?, ?, ?, ?, ?, ?, ?, ? WHERE NOT EXISTS (SELECT 1 FROM oidc_refresh_tokens \
     WHERE family_id = ? AND revoked_at IS NOT NULL)";

const COLUMNS: &str = "id, family_id, client_id, user_id, scope, auth_time, created_at, \
     expires_at, rotated_at, revoked_at";

fn scan(row: &Row) -> Result<Info, db::Error> {
    Ok(Info {
        id: row.get("id")?,
        family_id: row.get("family_id")?,
        client_id: row.get("client_id")?,
        user_id: row.get("user_id")?,
        scope: row.get("scope")?,
        auth_time: row.get("auth_time")?,
        created_at: row.get("created_at")?,
        expires_at: row.get("expires_at")?,
        rotated_at: row.get("rotated_at")?,
        revoked_at: row.get("revoked_at")?,
    })
}

fn new_token() -> Result<String, db::Error> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| db::Error::Message(format!("read random: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn new_id() -> Result<String, db::Error> {
    users::new_id(16).map_err(|e| db::Error::Message(e.to_string()))
}

/// How a token row stands at a given time.
enum Standing {
    /// Usable and never rotated: claim it.
    First,
    /// Rotated inside the grace window: usable without claiming.
    Grace,
}

impl Refresh {
    /// A store over `db` that reads time from `now`.
    pub fn new(db: Db, now: users::Clock) -> Refresh {
        Refresh { db, now }
    }

    /// Stores a new token in `family_id` and returns its text. It works for
    /// `ttl_s` seconds. `None` when the family is already revoked (a reused
    /// authorization code revoked it while this grant was running).
    pub async fn issue(
        &self,
        family_id: &str,
        client_id: &str,
        user_id: &str,
        scope: &str,
        auth_time_ms: i64,
        ttl_s: i64,
    ) -> Result<Option<String>, db::Error> {
        let token = new_token()?;
        let now = (self.now)().0;
        let inserted = self
            .db
            .query(INSERT_UNLESS_REVOKED)
            .bind(new_id()?)
            .bind(users::hash_token(&token))
            .bind(family_id.to_string())
            .bind(client_id.to_string())
            .bind(user_id.to_string())
            .bind(scope.to_string())
            .bind(auth_time_ms)
            .bind(now)
            .bind(now + ttl_s * 1000)
            .bind(family_id.to_string())
            .execute(&self.db)
            .await?;
        Ok((inserted == 1).then_some(token))
    }

    async fn by_hash(&self, hash: &str) -> Result<Option<Info>, db::Error> {
        let row = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM oidc_refresh_tokens WHERE token_hash = ?"
            ))
            .bind(hash.to_string())
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(scan).transpose()
    }

    /// The stored token with text `token`, or `None`.
    pub async fn find(&self, token: &str) -> Result<Option<Info>, db::Error> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
            return Ok(None);
        }
        self.by_hash(&users::hash_token(token)).await
    }

    /// Applies the checks that change nothing (revoked, expired, rotated) to
    /// `info`. Reuse revokes the family.
    async fn standing(&self, info: &Info, now: i64) -> Result<Standing, RefreshError> {
        if info.revoked_at.is_some() {
            return Err(RefreshError::Invalid("revoked"));
        }
        if info.expires_at <= now {
            return Err(RefreshError::Invalid("expired"));
        }
        match info.rotated_at {
            None => Ok(Standing::First),
            Some(at) if now < at + GRACE_MS => Ok(Standing::Grace),
            Some(_) => {
                self.revoke_family(&info.family_id).await?;
                Err(RefreshError::Invalid("reused"))
            }
        }
    }

    /// Exchanges `token` of `client_id` for a new token of the same family.
    /// The new token works for `ttl_s` seconds from now (sliding expiry).
    pub async fn rotate(
        &self,
        token: &str,
        client_id: &str,
        ttl_s: i64,
    ) -> Result<Rotated, RefreshError> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
            return Err(RefreshError::Invalid("malformed"));
        }
        let hash = users::hash_token(token);
        let mut info = self
            .by_hash(&hash)
            .await?
            .ok_or(RefreshError::Invalid("unknown"))?;
        if info.client_id != client_id {
            return Err(RefreshError::Invalid("issued to another client"));
        }
        // A lost claim re-reads the row, which then counts as rotated, so
        // this loop runs at most twice.
        for _ in 0..3 {
            let now = (self.now)().0;
            let standing = self.standing(&info, now).await?;
            let next = new_token()?;
            let mut tx = self.db.begin().await?;
            if let Standing::First = standing {
                let claimed = tx
                    .execute(
                        tx.query(
                            "UPDATE oidc_refresh_tokens SET rotated_at = ? \
                             WHERE id = ? AND rotated_at IS NULL AND revoked_at IS NULL",
                        )
                        .bind(now)
                        .bind(info.id.clone()),
                    )
                    .await?;
                if claimed == 0 {
                    tx.rollback().await?;
                    info = self
                        .by_hash(&hash)
                        .await?
                        .ok_or(RefreshError::Invalid("unknown"))?;
                    continue;
                }
            }
            let inserted = tx
                .execute(
                    tx.query(INSERT_UNLESS_REVOKED)
                        .bind(new_id()?)
                        .bind(users::hash_token(&next))
                        .bind(info.family_id.clone())
                        .bind(info.client_id.clone())
                        .bind(info.user_id.clone())
                        .bind(info.scope.clone())
                        .bind(info.auth_time)
                        .bind(now)
                        .bind(now + ttl_s * 1000)
                        .bind(info.family_id.clone()),
                )
                .await?;
            if inserted != 1 {
                // The family was revoked after the checks above (reuse of
                // another token, a role change, or a revoke request).
                tx.rollback().await?;
                return Err(RefreshError::Invalid("revoked"));
            }
            tx.commit().await?;
            return Ok(Rotated {
                token: next,
                user_id: info.user_id,
                scope: info.scope,
                auth_time: info.auth_time,
                family_id: info.family_id,
            });
        }
        Err(RefreshError::Invalid("busy"))
    }

    /// Revokes every token of `family_id`.
    pub async fn revoke_family(&self, family_id: &str) -> Result<(), db::Error> {
        self.db
            .query(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE family_id = ? AND revoked_at IS NULL",
            )
            .bind((self.now)().0)
            .bind(family_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Whether any token of `family_id` is revoked.
    pub async fn family_revoked(&self, family_id: &str) -> Result<bool, db::Error> {
        let row = self
            .db
            .query(
                "SELECT 1 FROM oidc_refresh_tokens WHERE family_id = ? \
                 AND revoked_at IS NOT NULL LIMIT 1",
            )
            .bind(family_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        Ok(row.is_some())
    }

    /// Revokes every token of `user_id`.
    pub async fn revoke_user(&self, user_id: &str) -> Result<(), db::Error> {
        self.db
            .query(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE user_id = ? AND revoked_at IS NULL",
            )
            .bind((self.now)().0)
            .bind(user_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Revokes the tokens of `user_id` issued to `client_id`.
    pub async fn revoke_user_client(
        &self,
        user_id: &str,
        client_id: &str,
    ) -> Result<(), db::Error> {
        self.db
            .query(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE user_id = ? AND client_id = ? AND revoked_at IS NULL",
            )
            .bind((self.now)().0)
            .bind(user_id.to_string())
            .bind(client_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Deletes tokens that expired, or were revoked, more than the longest
    /// access token lifetime ago. Revoked rows are kept that long so access
    /// tokens of a revoked family stay rejected until they expire anyway.
    /// Returns how many rows went.
    pub async fn cleanup(&self, now_ms: i64) -> Result<u64, db::Error> {
        let cutoff = now_ms - MAX_ACCESS_TTL_S * 1000;
        self.db
            .query("DELETE FROM oidc_refresh_tokens WHERE expires_at < ? OR revoked_at < ?")
            .bind(cutoff)
            .bind(cutoff)
            .execute(&self.db)
            .await
    }
}

/// Revokes, inside `tx`, the refresh tokens of every (user, client) pair that
/// no longer passes the role check: the client lists at least one role and the
/// user holds none of them. `user_id` and `client_id` narrow the pairs looked
/// at. Call it after a role change.
pub async fn revoke_unqualified(
    tx: &mut db::Tx,
    now_ms: i64,
    user_id: Option<&str>,
    client_id: Option<&str>,
) -> Result<(), db::Error> {
    let mut sql = String::from(
        "UPDATE oidc_refresh_tokens SET revoked_at = ? WHERE revoked_at IS NULL \
         AND client_id IN (SELECT client_id FROM oidc_client_roles) \
         AND NOT EXISTS (SELECT 1 FROM oidc_client_roles cr \
             JOIN user_roles ur ON ur.role_id = cr.role_id \
             WHERE cr.client_id = oidc_refresh_tokens.client_id \
             AND ur.user_id = oidc_refresh_tokens.user_id)",
    );
    if user_id.is_some() {
        sql.push_str(" AND user_id = ?");
    }
    if client_id.is_some() {
        sql.push_str(" AND client_id = ?");
    }
    let mut query = tx.query(&sql).bind(now_ms);
    if let Some(user_id) = user_id {
        query = query.bind(user_id.to_string());
    }
    if let Some(client_id) = client_id {
        query = query.bind(client_id.to_string());
    }
    tx.execute(query).await?;
    Ok(())
}

#[cfg(test)]
#[path = "refresh_tests.rs"]
mod refresh_tests;
