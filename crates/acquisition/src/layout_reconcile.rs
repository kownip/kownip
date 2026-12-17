//! The post list reconcile: keeps the Usenet engine's post list blobs
//! (`<data>/usenet/layouts`) and the catalog in step. It runs at start and
//! daily.
//!
//! A blob names the database it was kept for (`LayoutHeader::database`, the
//! [`crate::database_id`] of that database).
//!
//! - A blob of this database is kept while a file uses it: a
//!   `stream_sources` row with its key, or an import's stream mark the scan
//!   has not taken yet. Else it is removed once it is older than
//!   [`GRACE`] (an import writes the blob before its mark).
//! - A blob of another database (this one was made again, as `./dev reset`
//!   does) is taken over once its library is here (by id, else by root
//!   folder): its header is rewritten for this database and, when its path is
//!   free, a stream mark brings the file back at the next scan. Until then it
//!   waits, and is never removed.
//! - Half-written blobs (`.partial`) older than [`GRACE`] are removed.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, SystemTime};

use moss_download::engine_usenet::{LayoutHeader, UsenetRuntimes};
use moss_platform::db::{self, Db};
use moss_vodengine::storage::stream::OnDemand;

/// How old a blob no file uses must be before it is removed.
pub const GRACE: Duration = Duration::from_secs(60 * 60);

/// A blob's id and its header and time, or why they cannot be read.
type Blob = (String, Result<(LayoutHeader, Option<SystemTime>), String>);

/// What one pass did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Blobs of this database a file uses.
    pub kept: usize,
    /// Blobs no file uses, removed.
    pub removed: usize,
    /// Blobs of another database taken over.
    pub adopted: usize,
    /// Blobs of another database whose library is not here (yet).
    pub waiting: usize,
    /// The libraries a taken-over file was marked in: they need a scan.
    pub libraries: BTreeSet<String>,
    /// Half-written blobs removed.
    pub partials: usize,
    /// Blobs that could not be read or changed.
    pub failed: usize,
}

/// One pass over the blobs of `usenet`.
pub async fn run(db: &Db, usenet: &UsenetRuntimes) -> Result<Report, String> {
    run_with(db, usenet, GRACE).await
}

/// [`run`] with `grace` for [`GRACE`].
pub async fn run_with(db: &Db, usenet: &UsenetRuntimes, grace: Duration) -> Result<Report, String> {
    let ours = crate::database_id::get(db)
        .await
        .map_err(|e| e.to_string())?;
    let store = usenet.layout_store().clone();
    let (partials, blobs) = tokio::task::spawn_blocking(move || {
        let partials = store.sweep_partials(grace).map_err(|e| e.to_string())?;
        let ids = store.list().map_err(|e| e.to_string())?;
        let blobs: Vec<Blob> = ids
            .into_iter()
            .map(|id| {
                let read = store.read_header(&id).map_err(|e| e.to_string()).map(|h| {
                    let modified = store
                        .path(&id)
                        .ok()
                        .and_then(|p| std::fs::metadata(p).ok())
                        .and_then(|m| m.modified().ok());
                    (h, modified)
                });
                (id, read)
            })
            .collect();
        Ok::<_, String>((partials, blobs))
    })
    .await
    .map_err(|e| e.to_string())??;

    let used = used_keys(db).await.map_err(|e| e.to_string())?;
    let pending = pending_ids(db).await.map_err(|e| e.to_string())?;
    let mut report = Report {
        partials,
        ..Report::default()
    };
    let cutoff = SystemTime::now().checked_sub(grace);
    for (id, read) in blobs {
        let (header, modified) = match read {
            Ok(read) => read,
            Err(e) => {
                tracing::warn!(file = %id, error = %e, "post lists: cannot read a blob");
                report.failed += 1;
                continue;
            }
        };
        if header.database != ours {
            match adopt(db, usenet, &ours, header).await {
                Ok(Adopted::Waiting) => report.waiting += 1,
                Ok(Adopted::Kept(library)) => {
                    report.adopted += 1;
                    report.libraries.extend(library);
                }
                Err(e) => {
                    tracing::warn!(file = %id, error = %e, "post lists: cannot take over a blob");
                    report.failed += 1;
                }
            }
            continue;
        }
        if used.get(&id).is_some_and(|key| *key == header.layout_key) || pending.contains(&id) {
            report.kept += 1;
            continue;
        }
        let old = match (modified, cutoff) {
            (Some(modified), Some(cutoff)) => modified < cutoff,
            _ => false,
        };
        if !old {
            report.kept += 1;
            continue;
        }
        let store = usenet.layout_store().clone();
        match tokio::task::spawn_blocking(move || store.remove(&id)).await {
            Ok(Ok(_)) => report.removed += 1,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "post lists: cannot remove a blob");
                report.failed += 1;
            }
            Err(e) => {
                tracing::warn!(error = %e, "post lists: cannot remove a blob");
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

/// The layout key of each on-demand Usenet file, by file id.
async fn used_keys(db: &Db) -> Result<HashMap<String, String>, db::Error> {
    let rows = db
        .query(
            "SELECT file_id, layout_key FROM stream_sources \
             WHERE kind = ? AND layout_key IS NOT NULL",
        )
        .bind(moss_vodengine::storage::stream_sources::kind::USENET)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| Ok((r.get("file_id")?, r.get("layout_key")?)))
        .collect()
}

/// The file ids of stream marks the scan has not taken yet.
async fn pending_ids(db: &Db) -> Result<BTreeSet<String>, db::Error> {
    let rows = db
        .query("SELECT file_id FROM import_marks WHERE file_id IS NOT NULL")
        .fetch_all(db)
        .await?;
    rows.iter().map(|r| r.get("file_id")).collect()
}

/// What [`adopt`] did with a blob of another database.
enum Adopted {
    /// Its library is not here: it waits.
    Waiting,
    /// Taken over; `Some` library when its file was marked there.
    Kept(Option<String>),
}

/// Takes over the blob of another database once its library is here:
/// rewrites it for `ours` and, when nothing is at its path, leaves a stream
/// mark for the scan.
async fn adopt(
    db: &Db,
    usenet: &UsenetRuntimes,
    ours: &str,
    header: LayoutHeader,
) -> Result<Adopted, String> {
    let Some(library) = library_of(db, &header).await.map_err(|e| e.to_string())? else {
        return Ok(Adopted::Waiting);
    };
    let layout = usenet
        .load_layout(&header.file_id, &header.layout_key)
        .await
        .map_err(|e| e.to_string())?;
    let mut marked = None;
    if path_is_free(db, &library, &header)
        .await
        .map_err(|e| e.to_string())?
    {
        let stream = serde_json::to_string(&OnDemand::Usenet {
            file_id: header.file_id.clone(),
            layout_key: header.layout_key.clone(),
            size: header.size,
            name: header.name.clone(),
            job: header.job.clone(),
            // The client ids of another database mean nothing here: the
            // file goes to the first on-demand Usenet client.
            client: None,
        })
        .map_err(|e| e.to_string())?;
        let target = header.target.as_ref().map(|t| t.to_string());
        moss_catalog::file_quality::put_stream_mark(
            db,
            &library,
            &header.rel_path,
            &header.name,
            None,
            target.as_deref(),
            moss_catalog::file_quality::StreamMark {
                stream: &stream,
                file_id: &header.file_id,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        marked = Some(library.clone());
    }
    let header = LayoutHeader {
        database: ours.to_string(),
        library_id: library,
        ..header
    };
    keep(usenet, header, layout).await?;
    Ok(Adopted::Kept(marked))
}

async fn keep(
    usenet: &UsenetRuntimes,
    header: LayoutHeader,
    layout: moss_download::engine_usenet::StoredLayout,
) -> Result<(), String> {
    let store = usenet.layout_store().clone();
    tokio::task::spawn_blocking(move || {
        store
            .write_layout(&header, &layout)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The library of a blob: by id, else by its root.
async fn library_of(db: &Db, header: &LayoutHeader) -> Result<Option<String>, db::Error> {
    let row = db
        .query("SELECT id FROM libraries WHERE id = ? OR root_path = ? ORDER BY id = ? DESC")
        .bind(header.library_id.as_str())
        .bind(header.library_root.as_str())
        .bind(header.library_id.as_str())
        .fetch_optional(db)
        .await?;
    row.map(|r| r.get("id")).transpose()
}

/// Whether no catalog file and no import mark is at the blob's path, and no
/// catalog file has its id.
async fn path_is_free(db: &Db, library: &str, header: &LayoutHeader) -> Result<bool, db::Error> {
    if header.rel_path.is_empty() {
        return Ok(false);
    }
    let taken = db
        .query(
            "SELECT 1 AS n FROM video_files WHERE (library_id = ? AND rel_path = ?) OR id = ? \
             UNION ALL SELECT 1 AS n FROM import_marks WHERE library_id = ? AND rel_path = ?",
        )
        .bind(library)
        .bind(header.rel_path.as_str())
        .bind(header.file_id.as_str())
        .bind(library)
        .bind(header.rel_path.as_str())
        .fetch_optional(db)
        .await?;
    Ok(taken.is_none())
}

#[cfg(test)]
#[path = "layout_reconcile_tests.rs"]
mod tests;
