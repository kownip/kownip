//! The ways a user can sign in (a password, passkeys, linked outside
//! accounts), for the rule that a person may not remove their last one.
//!
//! The check and the removal run in one transaction that first holds the
//! user's row: two removals at once (the last passkey and the password, or a
//! link) would each see the other's way in and both commit, leaving none.
//! SQLite's `BEGIN IMMEDIATE` already runs them one after the other; Postgres
//! needs the row lock (READ COMMITTED would let both pass).

use crate::platform::db::{self, Tx};

/// How a user can sign in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WaysIn {
    /// Whether the user has a password.
    pub password: bool,
    /// How many passkeys.
    pub passkeys: i64,
    /// How many linked outside accounts whose provider is on. A link to a
    /// turned-off provider cannot sign anyone in, so it does not count.
    pub links: i64,
}

impl WaysIn {
    /// Every way in, a password counted as one.
    pub fn total(self) -> i64 {
        i64::from(self.password) + self.passkeys + self.links
    }
}

/// Holds the row of `user_id` until `tx` ends. `NO KEY UPDATE` still lets
/// rows that reference the user (a new session, progress) be written.
pub async fn lock_user(tx: &mut Tx, user_id: &str) -> Result<(), db::Error> {
    if tx.is_postgres() {
        tx.fetch_optional(
            tx.query("SELECT id FROM users WHERE id = ? FOR NO KEY UPDATE")
                .bind(user_id.to_string()),
        )
        .await?;
    }
    Ok(())
}

/// The ways in of `user_id`, read in `tx` (after [`lock_user`]).
pub async fn ways_in(tx: &mut Tx, user_id: &str) -> Result<WaysIn, db::Error> {
    let row = tx
        .fetch_one(
            tx.query(
                "SELECT \
                 (SELECT COUNT(*) FROM credentials WHERE user_id = ?) AS password, \
                 (SELECT COUNT(*) FROM passkeys WHERE user_id = ?) AS passkeys, \
                 (SELECT COUNT(*) FROM signin_links l JOIN signin_providers p ON p.id = l.provider_id \
                  WHERE l.user_id = ? AND p.enabled = ?) AS links",
            )
            .bind(user_id.to_string())
            .bind(user_id.to_string())
            .bind(user_id.to_string())
            .bind(true),
        )
        .await?;
    Ok(WaysIn {
        password: row.get::<i64>("password")? > 0,
        passkeys: row.get("passkeys")?,
        links: row.get("links")?,
    })
}
