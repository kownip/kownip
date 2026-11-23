//! The apps a user has signed in to: what they agreed to share (consents) and
//! the refresh tokens that keep an app signed in.

use std::collections::HashMap;

use crate::accounts::users;
use crate::platform::db::{self, Db};

/// One connected app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The client id.
    pub client_id: String,
    /// The client's name.
    pub name: String,
    /// The scopes the app holds, space separated.
    pub scope: String,
    /// When the user first allowed the app, in Unix ms.
    pub granted_at: i64,
    /// When the app was last signed in or refreshed, in Unix ms.
    pub last_used_at: i64,
}

/// Reads and ends a user's connections to apps.
#[derive(Clone)]
pub struct Apps {
    db: Db,
    now: users::Clock,
}

impl Apps {
    /// A store over `db` that reads time from `now`.
    pub fn new(db: Db, now: users::Clock) -> Apps {
        Apps { db, now }
    }

    /// The apps of `user_id`, ordered by name: those with a consent row or a
    /// live refresh token. An app without a consent row (it skips consent)
    /// takes its times from the user's live tokens for it.
    pub async fn list(&self, user_id: &str) -> Result<Vec<App>, db::Error> {
        let now = (self.now)().0;
        let mut apps: HashMap<String, App> = HashMap::new();
        let consents = self
            .db
            .query(
                "SELECT c.client_id, c.scope, c.granted_at, c.last_used_at, o.name \
                 FROM oidc_consents c JOIN oidc_clients o ON o.id = c.client_id \
                 WHERE c.user_id = ?",
            )
            .bind(user_id.to_string())
            .fetch_all(&self.db)
            .await?;
        for row in consents {
            let app = App {
                client_id: row.get("client_id")?,
                name: row.get("name")?,
                scope: row.get("scope")?,
                granted_at: row.get("granted_at")?,
                last_used_at: row.get("last_used_at")?,
            };
            apps.insert(app.client_id.clone(), app);
        }
        let tokens = self
            .db
            .query(
                "SELECT t.client_id, t.scope, t.created_at, o.name \
                 FROM oidc_refresh_tokens t JOIN oidc_clients o ON o.id = t.client_id \
                 WHERE t.user_id = ? AND t.revoked_at IS NULL AND t.expires_at > ? \
                 ORDER BY t.created_at, t.id",
            )
            .bind(user_id.to_string())
            .bind(now)
            .fetch_all(&self.db)
            .await?;
        let mut from_tokens: HashMap<String, App> = HashMap::new();
        for row in tokens {
            let client_id: String = row.get("client_id")?;
            let created: i64 = row.get("created_at")?;
            from_tokens
                .entry(client_id.clone())
                .and_modify(|app| app.last_used_at = created)
                .or_insert(App {
                    client_id,
                    name: row.get("name")?,
                    scope: row.get("scope")?,
                    granted_at: created,
                    last_used_at: created,
                });
        }
        for (id, app) in from_tokens {
            apps.entry(id).or_insert(app);
        }
        let mut out: Vec<App> = apps.into_values().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name).then(a.client_id.cmp(&b.client_id)));
        Ok(out)
    }

    /// Ends the user's connection to `client_id`: deletes the consent,
    /// revokes the refresh tokens and deletes the unused codes. Returns
    /// whether there was a consent or a live token.
    pub async fn remove(&self, user_id: &str, client_id: &str) -> Result<bool, db::Error> {
        let now = (self.now)().0;
        let mut tx = self.db.begin().await?;
        let live = tx
            .fetch_optional(
                tx.query(
                    "SELECT 1 FROM oidc_refresh_tokens WHERE user_id = ? AND client_id = ? \
                     AND revoked_at IS NULL AND expires_at > ? LIMIT 1",
                )
                .bind(user_id.to_string())
                .bind(client_id.to_string())
                .bind(now),
            )
            .await?
            .is_some();
        let consents = tx
            .execute(
                tx.query("DELETE FROM oidc_consents WHERE user_id = ? AND client_id = ?")
                    .bind(user_id.to_string())
                    .bind(client_id.to_string()),
            )
            .await?;
        tx.execute(
            tx.query(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE user_id = ? AND client_id = ? AND revoked_at IS NULL",
            )
            .bind(now)
            .bind(user_id.to_string())
            .bind(client_id.to_string()),
        )
        .await?;
        tx.execute(
            tx.query(
                "DELETE FROM oidc_auth_codes WHERE user_id = ? AND client_id = ? \
                 AND used_at IS NULL",
            )
            .bind(user_id.to_string())
            .bind(client_id.to_string()),
        )
        .await?;
        tx.commit().await?;
        Ok(live || consents > 0)
    }
}
