//! Which engine source each on-demand file reads from (`stream_sources`),
//! and the files a download client's removal would leave without one.
//!
//! - The scan records a file's row ([`record`]) when it adds the file or
//!   sees it change, from the marker it reads anyway for the file's size.
//! - [`seed`] gives each live marker file without a row one, read from its
//!   marker, and drops the rows of files that left the catalog: rows that
//!   predate the table, or a marker the scan could not read. It runs with
//!   the Usenet health seeding (at start, after a scan, every 5 minutes)
//!   and before the dependents of a client are counted.
//! - Readers of the rows (the export tree) never read a marker and never
//!   write.
//! - A client's *gone source* is what its removal or key change takes away:
//!   a built-in Usenet client's provider key when no other client has it,
//!   or the torrent engine when the client is the only built-in torrent
//!   client. Other clients serve no on-demand files and take nothing away.
//! - [`dependents`] counts the live files on a gone source; [`files`] lists
//!   them.

use serde::Serialize;

use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::Stored;
use crate::catalog::{OWNER_EPISODE, OWNER_MOVIE};
use crate::download::{engine_usenet, ClientKind};
use crate::platform::db::{self, Db};
use crate::storage::stream::{self, Marker};

/// The values of `stream_sources.kind`.
pub mod kind {
    /// A Usenet marker; the key is the provider key.
    pub const USENET: &str = "usenet";
    /// A torrent marker; the key is the info hash.
    pub const TORRENT: &str = "torrent";
}

/// A source that on-demand files read their bytes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A Usenet provider, by key (`host:port:username`).
    Usenet(String),
    /// The built-in torrent engine (all torrent files).
    Torrent,
}

/// The files and titles on a gone source, and the client's open grabs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Dependents {
    /// Live catalog files.
    pub files: i64,
    /// Distinct episodes those files belong to.
    pub episodes: i64,
    /// Distinct films those files belong to.
    pub movies: i64,
    /// Grabs of the client whose download is not over.
    pub open_grabs: i64,
}

impl Dependents {
    /// Whether anything depends on the client.
    pub fn any(&self) -> bool {
        self.files > 0 || self.open_grabs > 0
    }
}

/// The source a client serves on-demand files from; `None` for a client that
/// serves none.
pub fn source_of(client: &Stored<ClientSettings>) -> Option<Source> {
    match client.settings.client_kind() {
        ClientKind::BuiltinUsenet => Some(Source::Usenet(
            engine_usenet::Server::of(&client.settings.connection(&client.secret)).key(),
        )),
        ClientKind::BuiltinTorrent => Some(Source::Torrent),
        _ => None,
    }
}

/// The source that goes away when client `id` goes from `clients` (the
/// clients as stored, `id` among them): its source, unless another client
/// serves it too.
pub fn gone_on_delete(clients: &[Stored<ClientSettings>], id: &str) -> Option<Source> {
    let source = source_of(clients.iter().find(|c| c.id == id)?)?;
    let shared = clients
        .iter()
        .any(|c| c.id != id && source_of(c).as_ref() == Some(&source));
    (!shared).then_some(source)
}

/// The source that goes away when client `id` in `clients` (as stored) is
/// saved as `after`: its old source, unless `after` or another client still
/// serves it.
pub fn gone_on_update(
    clients: &[Stored<ClientSettings>],
    id: &str,
    after: &Stored<ClientSettings>,
) -> Option<Source> {
    let gone = gone_on_delete(clients, id)?;
    (source_of(after).as_ref() != Some(&gone)).then_some(gone)
}

/// Counts what depends on client `client_id` when `gone` goes. Seeds first,
/// so new files count. With no gone source nothing counts, not even open
/// grabs: the client's downloads carry on through the source that stays.
pub async fn dependents(
    db: &Db,
    client_id: &str,
    gone: Option<&Source>,
    now: i64,
) -> Result<Dependents, db::Error> {
    let Some(gone) = gone else {
        return Ok(Dependents::default());
    };
    seed(db, now).await?;
    let query = db
        .query(&format!(
            "SELECT COUNT(*) AS files, \
             COUNT(DISTINCT CASE WHEN v.owner_kind = ? THEN v.owner_id END) AS episodes, \
             COUNT(DISTINCT CASE WHEN v.owner_kind = ? THEN v.owner_id END) AS movies \
             FROM stream_sources s JOIN video_files v ON v.id = s.file_id \
             WHERE v.removed_at IS NULL AND {}",
            filter(gone)
        ))
        .bind(OWNER_EPISODE)
        .bind(OWNER_MOVIE);
    let row = bind_source(query, gone).fetch_one(db).await?;
    let open = super::grab::state::OPEN;
    let marks = vec!["?"; open.len()].join(", ");
    let mut grabs = db
        .query(&format!(
            "SELECT COUNT(*) AS n FROM grabs WHERE client_id = ? AND state IN ({marks})"
        ))
        .bind(client_id);
    for state in open {
        grabs = grabs.bind(state);
    }
    let open_grabs: i64 = grabs.fetch_one(db).await?.get("n")?;
    Ok(Dependents {
        files: row.get("files")?,
        episodes: row.get("episodes")?,
        movies: row.get("movies")?,
        open_grabs,
    })
}

/// The live files on `gone`, oldest id first. Seeds first.
pub async fn files(db: &Db, gone: &Source, now: i64) -> Result<Vec<String>, db::Error> {
    seed(db, now).await?;
    let query = db.query(&format!(
        "SELECT s.file_id FROM stream_sources s JOIN video_files v ON v.id = s.file_id \
         WHERE v.removed_at IS NULL AND {} ORDER BY s.file_id",
        filter(gone)
    ));
    let rows = bind_source(query, gone).fetch_all(db).await?;
    rows.iter().map(|r| r.get("file_id")).collect()
}

/// Drops the row of file `id`.
pub async fn drop_row(db: &Db, id: &str) -> Result<(), db::Error> {
    db.query("DELETE FROM stream_sources WHERE file_id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// The `WHERE` part for `gone`: a Usenet provider matches its key; the
/// torrent engine matches every torrent row. [`bind_source`] binds it.
fn filter(gone: &Source) -> &'static str {
    match gone {
        Source::Usenet(_) => "s.kind = ? AND s.source_key = ?",
        Source::Torrent => "s.kind = ?",
    }
}

/// Binds the values of [`filter`] for `gone`.
fn bind_source(query: db::Query, gone: &Source) -> db::Query {
    match gone {
        Source::Usenet(key) => query.bind(kind::USENET).bind(key.as_str()),
        Source::Torrent => query.bind(kind::TORRENT),
    }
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
fn source_key(marker: &Marker) -> (&'static str, &str) {
    match marker {
        Marker::Usenet { server, .. } => (kind::USENET, server),
        Marker::Torrent { hash, .. } => (kind::TORRENT, hash),
    }
}

/// Gives each live marker file without a row one, and drops the rows of
/// files that left the catalog. A marker that cannot be read gets no row
/// and is tried again next time. Returns how many rows it added.
pub async fn seed(db: &Db, now: i64) -> Result<usize, db::Error> {
    db.query(
        "DELETE FROM stream_sources WHERE file_id NOT IN \
         (SELECT id FROM video_files WHERE removed_at IS NULL)",
    )
    .execute(db)
    .await?;
    let rows = db
        .query(
            "SELECT v.id, v.rel_path, l.root_path FROM video_files v \
             JOIN libraries l ON l.id = v.library_id \
             LEFT JOIN stream_sources s ON s.file_id = v.id \
             WHERE v.removed_at IS NULL AND s.file_id IS NULL AND LOWER(v.rel_path) LIKE ?",
        )
        .bind(format!("%{}", stream::MARKER_EXTENSION))
        .fetch_all(db)
        .await?;
    let mut added = 0;
    for row in rows {
        let id: String = row.get("id")?;
        let rel: String = row.get("rel_path")?;
        let root: String = row.get("root_path")?;
        let Some(path) = crate::storage::local::file_path(&root, &rel) else {
            continue;
        };
        let marker = match tokio::fs::read_to_string(&path).await {
            Ok(text) => serde_json::from_str::<Marker>(&text).ok(),
            Err(_) => None,
        };
        let Some(marker) = marker else {
            tracing::debug!(file = %id, "stream sources: cannot read the stream marker");
            continue;
        };
        let (kind, key) = source_key(&marker);
        added += db
            .query(
                "INSERT INTO stream_sources (file_id, kind, source_key, name, updated_at) \
                 VALUES (?, ?, ?, ?, ?) ON CONFLICT (file_id) DO NOTHING",
            )
            .bind(id.as_str())
            .bind(kind)
            .bind(key)
            .bind(marker.name())
            .bind(now)
            .execute(db)
            .await? as usize;
    }
    Ok(added)
}
