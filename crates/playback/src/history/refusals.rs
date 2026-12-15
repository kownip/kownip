//! Refused playback starts: one row each time a start was refused with a
//! reason (the file cannot be played by the client, nothing to play, the
//! transcode limit, a source that is not available). The recorder deletes
//! rows older than [`super::recorder::REFUSAL_KEEP_MS`].

use moss_platform::db::{Db, Error};
use moss_platform::timestamp::Timestamp;

/// One refused start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refusal {
    /// Who asked.
    pub user_id: String,
    /// The movie or episode id.
    pub title_id: String,
    /// The error code of the refusal (`cannot_play`, `no_playable_file`, ...).
    pub reason: String,
    /// The client's name; empty when it sent none.
    pub client_name: String,
    /// When it was refused.
    pub refused_at: Timestamp,
}

/// Reads and writes the `playback_refusals` table.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over the main database.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// Records one refused start.
    pub async fn add(&self, refusal: &Refusal) -> Result<(), Error> {
        self.db
            .query(
                "INSERT INTO playback_refusals \
                 (id, user_id, title_id, reason, client_name, refused_at) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(moss_platform::random::hex(8))
            .bind(refusal.user_id.as_str())
            .bind(refusal.title_id.as_str())
            .bind(refusal.reason.as_str())
            .bind(refusal.client_name.as_str())
            .bind(refusal.refused_at.0)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// The refusals in `[from, to)`, oldest first.
    pub async fn range(&self, from: Timestamp, to: Timestamp) -> Result<Vec<Refusal>, Error> {
        let rows = self
            .db
            .query(
                "SELECT user_id, title_id, reason, client_name, refused_at \
                 FROM playback_refusals WHERE refused_at >= ? AND refused_at < ? \
                 ORDER BY refused_at, id",
            )
            .bind(from.0)
            .bind(to.0)
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Refusal {
                    user_id: row.get_index(0)?,
                    title_id: row.get_index(1)?,
                    reason: row.get_index(2)?,
                    client_name: row.get_index(3)?,
                    refused_at: Timestamp(row.get_index(4)?),
                })
            })
            .collect()
    }

    /// Deletes the refusals before `before`; returns how many.
    pub async fn prune(&self, before: Timestamp) -> Result<u64, Error> {
        self.db
            .query("DELETE FROM playback_refusals WHERE refused_at < ?")
            .bind(before.0)
            .execute(&self.db)
            .await
    }
}
