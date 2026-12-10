//! The stored naming settings: one row holding the whole [`Config`] as JSON.

use thiserror::Error;

use moss_platform::db::{self, Db};
use moss_platform::timestamp::Timestamp;
use moss_release::naming::Config;

/// A naming store error.
#[derive(Debug, Error)]
pub enum Error {
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
    /// The stored settings are not valid JSON for a [`Config`].
    #[error("naming: stored config: {0}")]
    Corrupt(String),
}

/// Reads and writes the naming settings.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// The settings in effect: the stored ones, or the defaults when none
    /// were saved.
    pub async fn get(&self) -> Result<Config, Error> {
        let row = self
            .db
            .query("SELECT body FROM naming_config WHERE id = 1")
            .fetch_optional(&self.db)
            .await?;
        match row {
            None => Ok(Config::default()),
            Some(row) => {
                let body: String = row.get("body")?;
                serde_json::from_str(&body).map_err(|e| Error::Corrupt(e.to_string()))
            }
        }
    }

    /// Saves `config`, replacing any earlier one.
    pub async fn put(&self, config: &Config, now: Timestamp) -> Result<(), Error> {
        let body = serde_json::to_string(config).expect("a config is JSON");
        let mut tx = self.db.begin().await?;
        self.db
            .query("DELETE FROM naming_config WHERE id = 1")
            .execute_tx(&mut tx)
            .await?;
        self.db
            .query("INSERT INTO naming_config (id, body, updated_at) VALUES (1, ?, ?)")
            .bind(body)
            .bind(now.0)
            .execute_tx(&mut tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
