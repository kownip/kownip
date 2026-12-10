//! Persistence for values changed through the settings API. Port of
//! `internal/admin/settings/store.go`.

use std::collections::BTreeMap;

use moss_platform::db::Db;
use moss_platform::timestamp::Timestamp;

use super::Error;

/// Keeps the settings changed through the API. A stored row beats the matching
/// environment variable.
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// Every stored setting, keyed by environment variable name.
    pub async fn all(&self) -> Result<BTreeMap<String, String>, Error> {
        let rows = self
            .db
            .query("SELECT key, value FROM settings")
            .fetch_all(&self.db)
            .await
            .map_err(|e| Error::new(format!("settings: list stored values: {e}")))?;
        let mut out = BTreeMap::new();
        for row in rows {
            let key: String = row
                .get("key")
                .map_err(|e| Error::new(format!("settings: scan stored value: {e}")))?;
            let value: String = row
                .get("value")
                .map_err(|e| Error::new(format!("settings: scan stored value: {e}")))?;
            out.insert(key, value);
        }
        Ok(out)
    }

    /// Stores `set` and removes `remove` in one transaction, so a patch is
    /// all-or-nothing even if the database fails midway.
    pub async fn apply(
        &self,
        set: &BTreeMap<String, String>,
        remove: &[String],
    ) -> Result<(), Error> {
        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|e| Error::new(format!("settings: begin patch: {e}")))?;
        let upsert = "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
                      ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
                      updated_at = excluded.updated_at";
        let now = Timestamp::now().0;
        for (key, value) in set {
            tx.query(upsert)
                .bind(key.as_str())
                .bind(value.as_str())
                .bind(now)
                .execute_tx(&mut tx)
                .await
                .map_err(|e| Error::new(format!("settings: store {key}: {e}")))?;
        }
        let delete = "DELETE FROM settings WHERE key = ?";
        for key in remove {
            tx.query(delete)
                .bind(key.as_str())
                .execute_tx(&mut tx)
                .await
                .map_err(|e| Error::new(format!("settings: reset {key}: {e}")))?;
        }
        tx.commit()
            .await
            .map_err(|e| Error::new(format!("settings: commit patch: {e}")))?;
        Ok(())
    }
}
