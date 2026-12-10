//! A file's `stream_sources` row: which engine source its marker reads
//! from.

use crate::platform::db::{self, Db};
use crate::storage::stream::Marker;

/// The values of `stream_sources.kind`.
pub mod kind {
    /// A Usenet marker; the key is the provider key.
    pub const USENET: &str = "usenet";
    /// A torrent marker; the key is the info hash.
    pub const TORRENT: &str = "torrent";
}

/// Sets the row of file `id` from its `marker`.
pub async fn record(db: &Db, id: &str, marker: &Marker, now: i64) -> Result<(), db::Error> {
    let (kind, key) = source_key(marker);
    db.query(
        "INSERT INTO stream_sources (file_id, kind, source_key, name, updated_at) \
         VALUES (?, ?, ?, ?, ?) ON CONFLICT (file_id) DO UPDATE SET kind = excluded.kind, \
         source_key = excluded.source_key, name = excluded.name, updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(kind)
    .bind(key)
    .bind(marker.name())
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// The `stream_sources.kind` and `source_key` of `marker`.
pub(crate) fn source_key(marker: &Marker) -> (&'static str, &str) {
    match marker {
        Marker::Usenet { server, .. } => (kind::USENET, server),
        Marker::Torrent { hash, .. } => (kind::TORRENT, hash),
    }
}
