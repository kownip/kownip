//! One library row per title (CT1): a library holds at most one movie and
//! one series per metadata title. A link or a move that would make a second
//! row merges the rows into the oldest one (by `added_at`, then id), with
//! everything that points at them; `title_merge.sql` holds the merge. The
//! unique indexes `movies_library_metadata` and `series_library_metadata`
//! (migration 0070, which merged the duplicates an older moss left) keep the
//! rule in the schema.

use super::tables::TitleTable;
use super::*;
use crate::platform::db;

/// The statements that merge the pairs in the temporary table `title_merge`.
const MERGE_SQL: &str = include_str!("title_merge.sql");

impl Store {
    /// In `tx`, before `table` row `id` holds metadata title `metadata_id` in
    /// `library_id`: when another row of that library holds the title, the
    /// rows are merged into the oldest of them, which is returned; otherwise
    /// `id`. The caller links or moves the returned row only when it is `id`,
    /// and calls [`Store::merged`] after its commit when rows merged.
    pub(crate) async fn join_title_tx(
        &self,
        tx: &mut db::Tx,
        table: TitleTable,
        id: &str,
        library_id: &str,
        metadata_id: &str,
    ) -> Result<Joined> {
        let kind = match table {
            TitleTable::Movies => OWNER_MOVIE,
            TitleTable::Series => OWNER_SERIES,
            TitleTable::Seasons | TitleTable::Episodes => return Ok(Joined::alone(id)),
        };
        let rows = tx
            .query(&format!(
                "SELECT id, library_id FROM {} WHERE (library_id = ? AND metadata_id = ?) OR id = ? \
                 ORDER BY added_at, id",
                table.as_sql()
            ))
            .bind(library_id.to_string())
            .bind(metadata_id.to_string())
            .bind(id.to_string())
            .fetch_all_tx(tx)
            .await?;
        let mut ids = Vec::with_capacity(rows.len());
        let mut libraries: Vec<String> = Vec::new();
        for row in &rows {
            ids.push(row.get::<String>("id")?);
            let library: String = row.get("library_id")?;
            if !libraries.contains(&library) {
                libraries.push(library);
            }
        }
        let Some((keep, drops)) = ids.split_first() else {
            return Err(Error::NotFound);
        };
        if drops.is_empty() {
            return Ok(Joined::alone(keep));
        }
        merge_tx(tx, kind, keep, drops).await?;
        tracing::info!(
            kind,
            keep = %keep,
            merged = ?drops,
            "catalog: merged library rows of one title"
        );
        if let Some(index) = &self.index {
            for library in &libraries {
                index.prune_library(tx, library).await?;
            }
        }
        self.reindex(
            tx,
            &[IndexRef {
                kind: kind.to_string(),
                id: keep.clone(),
                tree: kind == OWNER_SERIES,
            }],
        )
        .await?;
        for library in &libraries {
            self.touch_library(tx, library).await?;
        }
        Ok(Joined {
            id: keep.clone(),
            merged: true,
        })
    }
}

/// What [`Store::join_title_tx`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Joined {
    /// The row that holds the title.
    pub(crate) id: String,
    /// Whether other rows were merged into it.
    pub(crate) merged: bool,
}

impl Joined {
    fn alone(id: &str) -> Joined {
        Joined {
            id: id.to_string(),
            merged: false,
        }
    }
}

/// Merges each of `drops` (rows of owner kind `kind`, `movie` or `series`)
/// into `keep`, in `tx`.
async fn merge_tx(tx: &mut db::Tx, kind: &str, keep: &str, drops: &[String]) -> Result<()> {
    tx.execute_raw(
        "CREATE TEMP TABLE title_merge (\
         kind TEXT NOT NULL, drop_id TEXT NOT NULL, keep_id TEXT NOT NULL, \
         PRIMARY KEY (kind, drop_id))",
    )
    .await?;
    for drop in drops {
        tx.query("INSERT INTO title_merge (kind, drop_id, keep_id) VALUES (?, ?, ?)")
            .bind(kind.to_string())
            .bind(drop.clone())
            .bind(keep.to_string())
            .execute_tx(tx)
            .await?;
    }
    tx.execute_raw(MERGE_SQL).await?;
    tx.execute_raw("DROP TABLE title_merge").await?;
    Ok(())
}
