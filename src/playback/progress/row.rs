//! The Continue Watching row: which saved positions it shows, in which order.
//! The endpoint and download ahead both use it, so they agree.

use super::http::OwnerLibraries;
use super::items::{Items, Summary};
use super::thresholds::Thresholds;
use super::{Entry, KIND_EPISODE, KIND_MOVIE};
use crate::catalog;
use crate::platform::identity;
use crate::playback::NextLookup;

/// How many saved positions the row reads: entries can be hidden or grouped
/// by series after the query, so it reads further than its limit.
pub const MAX_CONTINUE_SCAN: i64 = 500;

/// One item of the row.
pub struct RowItem {
    pub entry: Entry,
    pub summary: Summary,
    /// The episode after it (episodes only).
    pub next: NextLookup,
}

/// Which libraries the user may see, and where each item lives (`None`:
/// everywhere).
pub struct Viewer<'a> {
    pub visible: &'a identity::LibraryFilter,
    pub owners: Option<&'a dyn OwnerLibraries>,
}

/// The library of an item could not be read.
#[derive(Debug, thiserror::Error)]
#[error("library of {kind} {id}: {source}")]
pub struct LibraryError {
    pub kind: String,
    pub id: String,
    pub source: catalog::Error,
}

/// Whether an item of `kind` is in a library `visible` allows; a missing
/// item is not.
pub async fn can_see(
    owners: Option<&dyn OwnerLibraries>,
    visible: &identity::LibraryFilter,
    kind: &str,
    id: &str,
) -> Result<bool, LibraryError> {
    let Some(owners) = owners else {
        return Ok(true);
    };
    match owners.owner_library_id(kind, id).await {
        Ok(library_id) => Ok(visible(&library_id)),
        Err(catalog::Error::NotFound) => Ok(false),
        Err(source) => Err(LibraryError {
            kind: kind.to_string(),
            id: id.to_string(),
            source,
        }),
    }
}

/// Whether the row can show `entry`: started, not watched, resumable.
pub fn listed(entry: &Entry, thresholds: &Thresholds) -> bool {
    !entry.watched
        && entry.position_ms > 0
        && thresholds.resumable(entry.position_ms, entry.duration_ms)
}

/// The first `limit` items of the row from `entries` (newest first, as
/// [`super::Store::list_continue`] returns them): movies and episodes with a
/// resumable position the viewer may see, one episode per series.
pub async fn continue_row(
    entries: Vec<Entry>,
    items: &dyn Items,
    thresholds: &Thresholds,
    limit: usize,
    viewer: Option<Viewer<'_>>,
) -> Result<Vec<RowItem>, LibraryError> {
    let mut row = Vec::with_capacity(limit);
    let mut seen_series = std::collections::HashSet::new();
    for entry in entries {
        if row.len() == limit {
            break;
        }
        if entry.owner_kind != KIND_MOVIE && entry.owner_kind != KIND_EPISODE {
            continue;
        }
        if !listed(&entry, thresholds) {
            continue;
        }
        if let Some(viewer) = &viewer {
            if !can_see(
                viewer.owners,
                viewer.visible,
                &entry.owner_kind,
                &entry.owner_id,
            )
            .await?
            {
                continue;
            }
        }
        let summary = match items.summary(&entry.owner_kind, &entry.owner_id).await {
            Ok(summary) => summary,
            Err(catalog::Error::NotFound) => continue,
            Err(e) => {
                tracing::warn!(item_id = %entry.owner_id, owner_kind = %entry.owner_kind, error = %e, "progress: continue-watching: load item");
                continue;
            }
        };
        if entry.owner_kind == KIND_EPISODE
            && !summary.series_id.is_empty()
            && !seen_series.insert(summary.series_id.clone())
        {
            continue;
        }
        let next = if entry.owner_kind == KIND_EPISODE {
            match items.next_episode(&entry.owner_id).await {
                Ok(next) => next,
                Err(e) => {
                    // A failed next-episode lookup must not hide the episode
                    // the user is already watching; keep it with no
                    // continuation.
                    tracing::warn!(item_id = %entry.owner_id, error = %e, "progress: continue-watching: next episode");
                    NextLookup::default()
                }
            }
        } else {
            NextLookup::default()
        };
        row.push(RowItem {
            entry,
            summary,
            next,
        });
    }
    Ok(row)
}
