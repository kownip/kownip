//! The rows behind moving a title to another folder or library
//! (`docs/title-management.md`, "Moving a path"). The disk work and the job
//! are in `admin/titles/moving.rs`; this file only keeps the rows in step.

use super::tables::TitleTable;
use super::*;

impl Store {
    /// Points live file row `id` at `to_rel` in library `to_library`, in one
    /// transaction, after the file moved on disk. A removed row already at
    /// the new place goes first (the place is unique per library). `false`
    /// when the row is not live at `from_library`/`from_rel` any more.
    pub async fn move_video_file(
        &self,
        id: &str,
        from_library: &str,
        from_rel: &str,
        to_library: &str,
        to_rel: &str,
    ) -> Result<bool> {
        let mut tx = self.db.begin().await?;
        self.db
            .query(
                "DELETE FROM video_files WHERE library_id = ? AND rel_path = ? \
                 AND removed_at IS NOT NULL AND id <> ?",
            )
            .bind(to_library.to_string())
            .bind(to_rel.to_string())
            .bind(id.to_string())
            .execute_tx(&mut tx)
            .await?;
        let done = self
            .db
            .query(
                "UPDATE video_files SET library_id = ?, rel_path = ? \
                 WHERE id = ? AND library_id = ? AND rel_path = ? AND removed_at IS NULL",
            )
            .bind(to_library.to_string())
            .bind(to_rel.to_string())
            .bind(id.to_string())
            .bind(from_library.to_string())
            .bind(from_rel.to_string())
            .execute_tx(&mut tx)
            .await?;
        if done > 0 {
            self.touch_library(&mut tx, from_library).await?;
            if to_library != from_library {
                self.touch_library(&mut tx, to_library).await?;
            }
        }
        tx.commit().await?;
        if done > 0 {
            self.tree_changed();
        }
        Ok(done > 0)
    }

    /// Puts series (`series` true) or movie `id` in library `library_id`. A
    /// film leaves its collection, which belongs to the old library (a
    /// collection never spans libraries); the next metadata refresh finds
    /// the new library's one. The search entries follow. When the library
    /// already holds the title, the two rows merge into the older one
    /// ([`Store::join_title_tx`]); returns the id of the row that holds the
    /// title now.
    pub async fn set_title_library(
        &self,
        series: bool,
        id: &str,
        library_id: &str,
    ) -> Result<String> {
        let (table, kind, extra) = if series {
            (TitleTable::Series, OWNER_SERIES, "")
        } else {
            (TitleTable::Movies, OWNER_MOVIE, ", collection_id = NULL")
        };
        let mut tx = self.db.begin().await?;
        let row = self
            .db
            .query(&format!(
                "SELECT library_id, metadata_id FROM {} WHERE id = ?",
                table.as_sql()
            ))
            .bind(id.to_string())
            .fetch_optional_tx(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let old: String = row.get("library_id")?;
        let metadata_id: Option<String> = row.get("metadata_id")?;
        let joined = match metadata_id.filter(|m| !m.is_empty()) {
            Some(metadata_id) => Some(
                self.join_title_tx(&mut tx, table, id, library_id, &metadata_id)
                    .await?,
            ),
            None => None,
        };
        let merged = joined.as_ref().is_some_and(|j| j.merged);
        let holder = joined.map_or_else(|| id.to_string(), |j| j.id);
        if holder == id {
            self.db
                .query(&format!(
                    "UPDATE {} SET library_id = ?{extra} WHERE id = ?",
                    table.as_sql()
                ))
                .bind(library_id.to_string())
                .bind(id.to_string())
                .execute_tx(&mut tx)
                .await?;
            self.reindex(
                &mut tx,
                &[IndexRef {
                    kind: kind.to_string(),
                    id: id.to_string(),
                    tree: series,
                }],
            )
            .await?;
        }
        self.touch_library(&mut tx, &old).await?;
        if old != library_id {
            self.touch_library(&mut tx, library_id).await?;
        }
        tx.commit().await?;
        if merged {
            self.merged();
        }
        Ok(holder)
    }
}
