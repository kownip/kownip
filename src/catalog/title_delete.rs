//! Deleting one movie or series with everything under it.

use super::*;
use crate::platform::db;

/// What [`Store::delete_series`] or [`Store::delete_movie`] removed.
#[derive(Debug, Clone, Default)]
pub struct DeletedTitle {
    /// The ids of the file rows that went (all of them were marked removed),
    /// for the Lounge Rooms.
    pub file_ids: Vec<String>,
    /// The image files of the deleted rows, relative to the data directory.
    /// The files stay until the caller removes them.
    pub image_paths: Vec<String>,
}

impl Store {
    /// Deletes series `id` with its seasons, episodes, credits, external ids,
    /// images, watch progress, removed file rows, tags, history and search
    /// entries. Its provider row goes too when no other library item links to it and
    /// no request wants it. Files on disk stay. Fails with [`Error::HasFiles`]
    /// when an episode has a live file.
    pub async fn delete_series(&self, id: &str) -> Result<DeletedTitle> {
        let mut tx = self.db.begin().await?;
        let row = tx
            .query(&self.q("SELECT library_id, metadata_id FROM series WHERE id = ?"))
            .bind(id.to_string())
            .fetch_optional_tx(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let library_id: String = row.get("library_id")?;
        let metadata_id: Option<String> = row.get("metadata_id")?;
        let episodes = "SELECT id FROM episodes WHERE series_id = ?";
        let seasons = "SELECT id FROM seasons WHERE series_id = ?";
        let mut out = DeletedTitle::default();
        self.delete_title_files(&mut tx, OWNER_EPISODE, episodes, id, &mut out)
            .await?;
        for (kind, owners, watch) in [
            (OWNER_EPISODE, episodes, true),
            (OWNER_SEASON, seasons, false),
            (OWNER_SERIES, "SELECT id FROM series WHERE id = ?", false),
        ] {
            self.delete_title_refs(&mut tx, kind, owners, id, watch, &mut out)
                .await?;
        }
        for table in ["episodes", "seasons"] {
            tx.query(&self.q(&format!("DELETE FROM {table} WHERE series_id = ?")))
                .bind(id.to_string())
                .execute_tx(&mut tx)
                .await?;
        }
        self.finish_delete(&mut tx, "series", TITLE_SERIES, id, &library_id)
            .await?;
        tx.commit().await?;
        self.drop_title_row(metadata_id, &mut out).await?;
        Ok(out)
    }

    /// Deletes movie `id` with its credits, external ids, images, watch
    /// progress, removed file rows, tags, history and search entry, and its provider
    /// row as [`Store::delete_series`] does. Fails with [`Error::HasFiles`]
    /// when it has a live file.
    pub async fn delete_movie(&self, id: &str) -> Result<DeletedTitle> {
        let mut tx = self.db.begin().await?;
        let row = tx
            .query(&self.q("SELECT library_id, metadata_id FROM movies WHERE id = ?"))
            .bind(id.to_string())
            .fetch_optional_tx(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let library_id: String = row.get("library_id")?;
        let metadata_id: Option<String> = row.get("metadata_id")?;
        let movie = "SELECT id FROM movies WHERE id = ?";
        let mut out = DeletedTitle::default();
        self.delete_title_files(&mut tx, OWNER_MOVIE, movie, id, &mut out)
            .await?;
        self.delete_title_refs(&mut tx, OWNER_MOVIE, movie, id, true, &mut out)
            .await?;
        self.finish_delete(&mut tx, "movies", TITLE_MOVIE, id, &library_id)
            .await?;
        tx.commit().await?;
        self.drop_title_row(metadata_id, &mut out).await?;
        Ok(out)
    }

    /// Checks that no file of the owners is live, then deletes their file
    /// rows. `owners` selects the owner ids and takes `id` as its one value.
    async fn delete_title_files(
        &self,
        tx: &mut db::Tx,
        kind: &str,
        owners: &str,
        id: &str,
        out: &mut DeletedTitle,
    ) -> Result<()> {
        let rows = tx
            .query(&self.q(&format!(
                "SELECT id, removed_at FROM video_files WHERE owner_kind = ? \
                 AND owner_id IN ({owners})"
            )))
            .bind(kind)
            .bind(id.to_string())
            .fetch_all_tx(tx)
            .await?;
        for row in &rows {
            if row.get::<Option<i64>>("removed_at")?.is_none() {
                return Err(Error::HasFiles);
            }
            out.file_ids.push(row.get("id")?);
        }
        tx.query(&self.q(&format!(
            "DELETE FROM video_files WHERE owner_kind = ? AND owner_id IN ({owners})"
        )))
        .bind(kind)
        .bind(id.to_string())
        .execute_tx(tx)
        .await?;
        Ok(())
    }

    /// Deletes the credits, external ids, images and (when `watch`) watch
    /// progress of the owners that `owners` selects. Adds the image paths.
    async fn delete_title_refs(
        &self,
        tx: &mut db::Tx,
        kind: &str,
        owners: &str,
        id: &str,
        watch: bool,
        out: &mut DeletedTitle,
    ) -> Result<()> {
        let rows = tx
            .query(&self.q(&format!(
                "SELECT file_path FROM images WHERE owner_kind = ? AND owner_id IN ({owners})"
            )))
            .bind(kind)
            .bind(id.to_string())
            .fetch_all_tx(tx)
            .await?;
        for row in &rows {
            let path: String = row.get("file_path")?;
            if !path.is_empty() {
                out.image_paths.push(path);
            }
        }
        let mut tables = vec!["credits", "external_ids", "images"];
        if watch {
            tables.push("watch_progress");
        }
        for table in tables {
            tx.query(&self.q(&format!(
                "DELETE FROM {table} WHERE owner_kind = ? AND owner_id IN ({owners})"
            )))
            .bind(kind)
            .bind(id.to_string())
            .execute_tx(tx)
            .await?;
        }
        Ok(())
    }

    /// Deletes the title row, its tags, its history and its search entries.
    async fn finish_delete(
        &self,
        tx: &mut db::Tx,
        table: &str,
        title_kind: &str,
        id: &str,
        library_id: &str,
    ) -> Result<()> {
        for owned in ["title_tags", "title_history"] {
            tx.query(&self.q(&format!(
                "DELETE FROM {owned} WHERE title_kind = ? AND title_id = ?"
            )))
            .bind(title_kind)
            .bind(id.to_string())
            .execute_tx(tx)
            .await?;
        }
        tx.query(&self.q(&format!("DELETE FROM {table} WHERE id = ?")))
            .bind(id.to_string())
            .execute_tx(tx)
            .await?;
        if let Some(index) = &self.index {
            index.prune_library(tx, library_id).await?;
        }
        self.touch_library(tx, library_id).await
    }

    /// Deletes the provider row the title linked to, unless a library item
    /// or a request still holds it.
    async fn drop_title_row(
        &self,
        metadata_id: Option<String>,
        out: &mut DeletedTitle,
    ) -> Result<()> {
        if let Some(metadata_id) = metadata_id {
            let swept = self.delete_title_metadata(&[metadata_id]).await?;
            out.image_paths.extend(swept.image_paths);
        }
        Ok(())
    }
}
