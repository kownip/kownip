//! Reads and writes the `playback_history` table.

use moss_platform::db::{Db, Error, Row as DbRow};
use moss_platform::timestamp::Timestamp;

use super::logic::{Row, VIEWING_GAP_MS};

/// Every column, in the order [`decode`] reads them.
pub const COLUMNS: &str = "session_id, user_id, owner_kind, owner_id, series_id, library_id, \
     file_id, client_name, mode, transcode_reason, video_codec, video_width, video_height, \
     duration_ms, started_at, last_seen_at, ended_at, start_position_ms, end_position_ms, \
     watch_ms, completed, bytes";

/// Reads and writes the `playback_history` table.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over the main database.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// Writes the whole row: inserts it, or replaces the stored row of the
    /// same session. The recorder writes only this way, so a write that
    /// failed is made good by the next one.
    pub async fn save(&self, row: &Row) -> Result<(), Error> {
        self.db
            .query(&format!(
                "INSERT INTO playback_history ({COLUMNS}) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (session_id) DO UPDATE SET \
                 last_seen_at = excluded.last_seen_at, \
                 ended_at = excluded.ended_at, \
                 end_position_ms = excluded.end_position_ms, \
                 watch_ms = excluded.watch_ms, \
                 completed = excluded.completed, \
                 bytes = excluded.bytes"
            ))
            .bind(row.session_id.as_str())
            .bind(row.user_id.as_str())
            .bind(row.owner_kind.as_str())
            .bind(row.owner_id.as_str())
            .bind((!row.series_id.is_empty()).then_some(row.series_id.as_str()))
            .bind(row.library_id.as_str())
            .bind(row.file_id.as_str())
            .bind(row.client_name.as_str())
            .bind(row.mode.as_str())
            .bind(row.transcode_reason.as_str())
            .bind(row.video_codec.as_str())
            .bind(row.video_width)
            .bind(row.video_height)
            .bind(row.duration_ms)
            .bind(row.started_at.0)
            .bind(row.last_seen_at.0)
            .bind(row.ended_at.map(|t| t.0))
            .bind(row.start_position_ms)
            .bind(row.end_position_ms)
            .bind(row.watch_ms)
            .bind(row.completed)
            .bind(row.bytes)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// The rows that are not closed. At start they are the ones a crash
    /// left open.
    pub async fn open_rows(&self) -> Result<Vec<Row>, Error> {
        let rows = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM playback_history WHERE ended_at IS NULL \
                 ORDER BY started_at, session_id"
            ))
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(decode).collect()
    }

    /// The rows the insights of `[from, to)` need, for everyone or for one
    /// user: those that started in the range, and those that started before
    /// it and were last seen at most [`VIEWING_GAP_MS`] before `from`. The
    /// second kind can only continue a viewing into the range (see
    /// [`super::logic::viewings`]), so a session in the range is grouped as
    /// if the whole history had been read.
    pub async fn range(
        &self,
        from: Timestamp,
        to: Timestamp,
        user_id: Option<&str>,
    ) -> Result<Vec<Row>, Error> {
        let mut sql = format!(
            "SELECT {COLUMNS} FROM playback_history WHERE started_at < ? \
             AND (started_at >= ? OR last_seen_at >= ?)"
        );
        if user_id.is_some() {
            sql.push_str(" AND user_id = ?");
        }
        sql.push_str(" ORDER BY started_at, session_id");
        let mut query = self
            .db
            .query(&sql)
            .bind(to.0)
            .bind(from.0)
            .bind(from.0.saturating_sub(VIEWING_GAP_MS));
        if let Some(user_id) = user_id {
            query = query.bind(user_id);
        }
        let rows = query.fetch_all(&self.db).await?;
        rows.iter().map(decode).collect()
    }

    /// The start of the oldest row; `None` when there is none.
    pub async fn since(&self) -> Result<Option<Timestamp>, Error> {
        let row = self
            .db
            .query("SELECT MIN(started_at) FROM playback_history")
            .fetch_one(&self.db)
            .await?;
        Ok(row.get_index::<Option<i64>>(0)?.map(Timestamp))
    }
}

/// One stored row, selected with [`COLUMNS`].
pub fn decode(row: &DbRow) -> Result<Row, Error> {
    Ok(Row {
        session_id: row.get_index(0)?,
        user_id: row.get_index(1)?,
        owner_kind: row.get_index(2)?,
        owner_id: row.get_index(3)?,
        series_id: row.get_index::<Option<String>>(4)?.unwrap_or_default(),
        library_id: row.get_index(5)?,
        file_id: row.get_index(6)?,
        client_name: row.get_index(7)?,
        mode: row.get_index(8)?,
        transcode_reason: row.get_index(9)?,
        video_codec: row.get_index(10)?,
        video_width: row.get_index(11)?,
        video_height: row.get_index(12)?,
        duration_ms: row.get_index(13)?,
        started_at: Timestamp(row.get_index(14)?),
        last_seen_at: Timestamp(row.get_index(15)?),
        ended_at: row.get_index::<Option<i64>>(16)?.map(Timestamp),
        start_position_ms: row.get_index(17)?,
        end_position_ms: row.get_index(18)?,
        watch_ms: row.get_index(19)?,
        completed: row.get_index(20)?,
        bytes: row.get_index(21)?,
    })
}
