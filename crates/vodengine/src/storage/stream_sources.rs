//! A file's `stream_sources` row: what makes a catalog file on-demand, and
//! where its bytes are ([`OnDemand`]).

use crate::storage::stream::OnDemand;
use moss_platform::db::{self, Db, Row};

/// The values of `stream_sources.kind`.
pub mod kind {
    /// A file of the built-in Usenet engine; the key is empty (provider-free).
    pub const USENET: &str = "usenet";
    /// A file of the built-in torrent engine; the key is the info hash.
    pub const TORRENT: &str = "torrent";
}

/// The columns [`of_row`] reads, for a query on `stream_sources s`.
pub const COLUMNS: &str = "s.file_id, s.kind, s.name, s.size, s.job_id, s.layout_key, \
     s.torrent_hash, s.torrent_file, s.client_id";

/// Sets the row of file `id` to `stream` (`updated_at` = `now`, Unix ms).
pub async fn record(db: &Db, id: &str, stream: &OnDemand, now: i64) -> Result<(), db::Error> {
    let (kind, key) = source_key(stream);
    let (job, layout_key, hash, file) = match stream {
        OnDemand::Usenet {
            job, layout_key, ..
        } => (job.as_deref(), Some(layout_key.as_str()), None, None),
        OnDemand::Torrent { hash, file, .. } => {
            (None, None, Some(hash.as_str()), Some(*file as i64))
        }
    };
    db.query(
        "INSERT INTO stream_sources (file_id, kind, source_key, name, size, job_id, layout_key, \
         torrent_hash, torrent_file, client_id, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (file_id) DO UPDATE SET kind = excluded.kind, \
         source_key = excluded.source_key, name = excluded.name, size = excluded.size, \
         job_id = excluded.job_id, layout_key = excluded.layout_key, \
         torrent_hash = excluded.torrent_hash, torrent_file = excluded.torrent_file, \
         client_id = excluded.client_id, updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(kind)
    .bind(key)
    .bind(stream.name())
    .bind(stream.size() as i64)
    .bind(job)
    .bind(layout_key)
    .bind(hash)
    .bind(file)
    .bind(stream.client())
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Moves the stream files of client `from` to client `to` (`None`: to no
/// client, to be served by any that can). Returns how many moved.
pub async fn move_client(db: &Db, from: &str, to: Option<&str>) -> Result<u64, db::Error> {
    db.query("UPDATE stream_sources SET client_id = ? WHERE client_id = ?")
        .bind(to)
        .bind(from)
        .execute(db)
        .await
}

/// Drops the row of file `id`: it is not on-demand (any more).
pub async fn forget(db: &Db, id: &str) -> Result<(), db::Error> {
    db.query("DELETE FROM stream_sources WHERE file_id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// The stream of file `id`, or `None` when it is not on-demand.
pub async fn get(db: &Db, id: &str) -> Result<Option<OnDemand>, db::Error> {
    let row = db
        .query(&format!(
            "SELECT {COLUMNS} FROM stream_sources s WHERE s.file_id = ?"
        ))
        .bind(id)
        .fetch_optional(db)
        .await?;
    row.as_ref().map(of_row).transpose()
}

/// The [`OnDemand`] of a row with [`COLUMNS`].
pub fn of_row(row: &Row) -> Result<OnDemand, db::Error> {
    let kind: String = row.get("kind")?;
    let name: String = row.get("name")?;
    let size = row.get::<i64>("size")?.max(0) as u64;
    match kind.as_str() {
        kind::USENET => Ok(OnDemand::Usenet {
            file_id: row.get("file_id")?,
            layout_key: row.get::<Option<String>>("layout_key")?.unwrap_or_default(),
            size,
            name,
            job: row.get("job_id")?,
            client: row.get("client_id")?,
        }),
        _ => Ok(OnDemand::Torrent {
            hash: row
                .get::<Option<String>>("torrent_hash")?
                .unwrap_or_default(),
            file: row.get::<Option<i64>>("torrent_file")?.unwrap_or(0).max(0) as usize,
            size,
            name,
            client: row.get("client_id")?,
        }),
    }
}

/// The `stream_sources.kind` and `source_key` of `stream`.
pub fn source_key(stream: &OnDemand) -> (&'static str, &str) {
    match stream {
        OnDemand::Usenet { .. } => (kind::USENET, ""),
        OnDemand::Torrent { hash, .. } => (kind::TORRENT, hash),
    }
}
