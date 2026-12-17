//! Which engine source each on-demand file reads from (`stream_sources`),
//! and the files a download client's removal would leave without one.
//!
//! - The scan records a file's row
//!   ([`record`](moss_vodengine::storage::stream_sources::record)) when it adds the file
//!   from its import's stream mark, and drops it when a file on disk takes the path.
//!   A row goes with its file (`ON DELETE CASCADE`).
//! - A client's *gone source* is what its removal or kind/enabled change
//!   takes away: the Usenet source when no other enabled on-demand Usenet
//!   client with an enabled account remains (any of them serves every Usenet
//!   file, [`crate::downloaders::for_stream`]), or the torrent engine when the client is the only
//!   built-in torrent client. Other clients serve no on-demand files and
//!   take nothing away.
//! - [`dependents`] counts the live files on a gone source; [`files`] lists
//!   them.

use serde::Serialize;

use crate::clients::model::ClientSettings;
use crate::clients::store::Stored;
use moss_catalog::{OWNER_EPISODE, OWNER_MOVIE};
use moss_download::ClientKind;
use moss_platform::db::{self, Db};
use moss_vodengine::storage::stream_sources::kind;

/// A source that on-demand files read their bytes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The on-demand Usenet downloaders (all Usenet files).
    Usenet,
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
        ClientKind::BuiltinUsenet
            if client.settings.enabled
                && client.settings.on_demand()
                && !client.settings.enabled_accounts().is_empty() =>
        {
            Some(Source::Usenet)
        }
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

/// Counts what depends on client `client_id` when `gone` goes. With no gone source nothing counts, not even open
/// grabs: the client's downloads carry on through the source that stays.
pub async fn dependents(
    db: &Db,
    client_id: &str,
    gone: Option<&Source>,
) -> Result<Dependents, db::Error> {
    let Some(gone) = gone else {
        return Ok(Dependents::default());
    };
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

/// The live files on `gone`, oldest id first.
pub async fn files(db: &Db, gone: &Source) -> Result<Vec<String>, db::Error> {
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

/// The `WHERE` part for `gone`. [`bind_source`] binds it.
fn filter(gone: &Source) -> &'static str {
    match gone {
        Source::Usenet | Source::Torrent => "s.kind = ?",
    }
}

/// Binds the values of [`filter`] for `gone`.
fn bind_source(query: db::Query, gone: &Source) -> db::Query {
    match gone {
        Source::Usenet => query.bind(kind::USENET),
        Source::Torrent => query.bind(kind::TORRENT),
    }
}
