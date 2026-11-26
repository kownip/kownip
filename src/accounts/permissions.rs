//! Per-user permissions beyond the plain user. A permission is a row in
//! `user_permissions`; an administrator holds every permission without a row.
//! Today there is one: `request_advanced`, which lets a user pick the extra
//! request options (profile, client, tags, folder, monitoring, search).

use std::collections::HashMap;

use crate::platform::db::{self, Db};

/// Pick every request option, not only the library and the seasons.
pub const REQUEST_ADVANCED: &str = "request_advanced";

/// Every known permission, in the order the API lists them.
pub const ALL: &[&str] = &[REQUEST_ADVANCED];

/// Whether `name` is a known permission.
pub fn known(name: &str) -> bool {
    ALL.contains(&name)
}

/// Reads and writes the permission rows.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// The permissions granted to `user_id` by row (sorted). An administrator
    /// holds every permission whatever this returns.
    pub async fn of_user(&self, user_id: &str) -> Result<Vec<String>, db::Error> {
        let rows = self
            .db
            .query("SELECT permission FROM user_permissions WHERE user_id = ? ORDER BY permission")
            .bind(user_id.to_string())
            .fetch_all(&self.db)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let p: String = row.get_index(0)?;
            if known(&p) {
                out.push(p);
            }
        }
        Ok(out)
    }

    /// Per user id, the permissions granted by row, for users that exist.
    pub async fn all(&self) -> Result<HashMap<String, Vec<String>>, db::Error> {
        let rows = self
            .db
            .query(
                "SELECT user_id, permission FROM user_permissions \
                 WHERE user_id IN (SELECT id FROM users) ORDER BY user_id, permission",
            )
            .fetch_all(&self.db)
            .await?;
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for row in &rows {
            let user: String = row.get_index(0)?;
            let p: String = row.get_index(1)?;
            if known(&p) {
                out.entry(user).or_default().push(p);
            }
        }
        Ok(out)
    }

    /// Replaces the permissions of `user_id` with `list`. The caller has
    /// checked every name with [`known`].
    pub async fn set(&self, user_id: &str, list: &[String]) -> Result<(), db::Error> {
        let mut tx = self.db.begin().await?;
        tx.execute(
            tx.query("DELETE FROM user_permissions WHERE user_id = ?")
                .bind(user_id.to_string()),
        )
        .await?;
        let mut seen: Vec<&str> = Vec::new();
        for p in list {
            if seen.contains(&p.as_str()) {
                continue;
            }
            seen.push(p);
            tx.execute(
                tx.query("INSERT INTO user_permissions (user_id, permission) VALUES (?, ?)")
                    .bind(user_id.to_string())
                    .bind(p.clone()),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Whether the user holds `permission`: always for an administrator,
    /// else when a row grants it.
    pub async fn has(
        &self,
        user_id: &str,
        is_admin: bool,
        permission: &str,
    ) -> Result<bool, db::Error> {
        if is_admin {
            return Ok(true);
        }
        Ok(self.of_user(user_id).await?.iter().any(|p| p == permission))
    }
}

/// The permissions a user holds: every one for an administrator, else `rows`.
pub fn effective(is_admin: bool, rows: Vec<String>) -> Vec<String> {
    if is_admin {
        ALL.iter().map(|p| p.to_string()).collect()
    } else {
        rows
    }
}
