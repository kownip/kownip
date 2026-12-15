//! What a player reported about its session: whether it showed a first frame,
//! how long that took, a player error, the stalls and the time played. One
//! row per session (`playback_reports`); a newer report replaces the one
//! before.

use moss_platform::db::{Db, Error};
use moss_platform::timestamp::Timestamp;

/// A player's report on one session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The session reported on.
    pub session_id: String,
    /// The session's user.
    pub user_id: String,
    /// When the report arrived.
    pub reported_at: Timestamp,
    /// Whether the player showed a first frame.
    pub first_frame: bool,
    /// How long the first frame took; `None` when it never came or the player
    /// did not say.
    pub first_frame_ms: Option<i64>,
    /// The player's error code; empty when it had none.
    pub error_code: String,
    /// The player's error message; empty when it had none.
    pub error_message: String,
    /// How many times playback stalled.
    pub stall_count: i64,
    /// The total time stalled.
    pub stall_ms: i64,
    /// The time played.
    pub played_ms: i64,
}

/// Reads and writes the `playback_reports` table.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over the main database.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// Stores the report, replacing the session's earlier one.
    pub async fn save(&self, report: &Report) -> Result<(), Error> {
        self.db
            .query(
                "INSERT INTO playback_reports (session_id, user_id, reported_at, first_frame, \
                 first_frame_ms, error_code, error_message, stall_count, stall_ms, played_ms) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (session_id) DO UPDATE SET \
                 reported_at = excluded.reported_at, first_frame = excluded.first_frame, \
                 first_frame_ms = excluded.first_frame_ms, error_code = excluded.error_code, \
                 error_message = excluded.error_message, stall_count = excluded.stall_count, \
                 stall_ms = excluded.stall_ms, played_ms = excluded.played_ms",
            )
            .bind(report.session_id.as_str())
            .bind(report.user_id.as_str())
            .bind(report.reported_at.0)
            .bind(report.first_frame)
            .bind(report.first_frame_ms)
            .bind(report.error_code.as_str())
            .bind(report.error_message.as_str())
            .bind(report.stall_count)
            .bind(report.stall_ms)
            .bind(report.played_ms)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// The reports that arrived in `[from, to)`, oldest first.
    pub async fn range(&self, from: Timestamp, to: Timestamp) -> Result<Vec<Report>, Error> {
        let rows = self
            .db
            .query(
                "SELECT session_id, user_id, reported_at, first_frame, first_frame_ms, \
                 error_code, error_message, stall_count, stall_ms, played_ms \
                 FROM playback_reports WHERE reported_at >= ? AND reported_at < ? \
                 ORDER BY reported_at, session_id",
            )
            .bind(from.0)
            .bind(to.0)
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Report {
                    session_id: row.get_index(0)?,
                    user_id: row.get_index(1)?,
                    reported_at: Timestamp(row.get_index(2)?),
                    first_frame: row.get_index(3)?,
                    first_frame_ms: row.get_index(4)?,
                    error_code: row.get_index(5)?,
                    error_message: row.get_index(6)?,
                    stall_count: row.get_index(7)?,
                    stall_ms: row.get_index(8)?,
                    played_ms: row.get_index(9)?,
                })
            })
            .collect()
    }

    /// The report of a session, if the player sent one.
    pub async fn get(&self, session_id: &str) -> Result<Option<Report>, Error> {
        let rows = self
            .db
            .query(
                "SELECT session_id, user_id, reported_at, first_frame, first_frame_ms, \
                 error_code, error_message, stall_count, stall_ms, played_ms \
                 FROM playback_reports WHERE session_id = ?",
            )
            .bind(session_id)
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Report {
                    session_id: row.get_index(0)?,
                    user_id: row.get_index(1)?,
                    reported_at: Timestamp(row.get_index(2)?),
                    first_frame: row.get_index(3)?,
                    first_frame_ms: row.get_index(4)?,
                    error_code: row.get_index(5)?,
                    error_message: row.get_index(6)?,
                    stall_count: row.get_index(7)?,
                    stall_ms: row.get_index(8)?,
                    played_ms: row.get_index(9)?,
                })
            })
            .next()
            .transpose()
    }
}
