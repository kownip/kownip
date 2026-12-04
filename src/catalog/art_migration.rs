//! A one-time move of stored title art onto the metadata rows, run at start
//! after the database migrations.
//!
//! Before, every library row (movie, series, season, episode) kept its own
//! art, and each library episode linked a row of its own
//! (`<ext>/s<n>e<m>` under the plain provider). Now art lives on the
//! `titles_metadata` row a library row links (see [`super::image_owner`]),
//! and a library episode links its row in the series' guide. This step
//! brings stored data there:
//!
//! 1. It relinks the library episodes to their guide rows, moves the art of
//!    each old episode row to the episode's new owner, and deletes the old
//!    episode rows nothing links any more.
//! 2. It moves every image of a library row that has a `metadata_id` to that
//!    metadata row: the file goes to `images/<metadata id>/` and the image
//!    row is keyed to it. When the metadata row already has an image of that
//!    kind (the same title in another library), the duplicate goes.
//!
//! A row whose file is missing is dropped. The step records
//! [`ART_MIGRATION_KEY`] in the settings table when it is done, so it runs
//! once.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::image_owner::{art_owner, row_table};
use super::*;
use crate::platform::db;
use crate::timestamp::Timestamp;

/// The settings key that records the step as done.
pub const ART_MIGRATION_KEY: &str = "migration.title_art_on_metadata";

/// What [`Store::move_title_art_to_metadata`] changed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ArtMigrated {
    /// Library episodes whose link changed.
    pub relinked: i64,
    /// Old episode rows deleted.
    pub episode_rows_deleted: i64,
    /// Images keyed to a new owner.
    pub moved: i64,
    /// Images deleted because the new owner already had one of that kind.
    pub deduplicated: i64,
    /// Images deleted: their file was missing, or their old episode row had
    /// no library episode to take them.
    pub dropped: i64,
}

/// One image row as this step reads it.
struct ImageRow {
    id: String,
    kind: String,
    file_path: String,
}

fn fail(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Message(format!("catalog: move title art: {what}: {e}"))
}

impl Store {
    /// Runs the move once. Returns `None` when it was already done.
    pub async fn move_title_art_to_metadata(&self, data_dir: &str) -> Result<Option<ArtMigrated>> {
        let done = self
            .db
            .query("SELECT value FROM settings WHERE key = ?")
            .bind(ART_MIGRATION_KEY)
            .fetch_optional(&self.db)
            .await?;
        if done.is_some() {
            return Ok(None);
        }
        let mut out = ArtMigrated::default();
        self.relink_library_episodes(data_dir, &mut out).await?;
        for owner_kind in [OWNER_MOVIE, OWNER_SERIES, OWNER_SEASON, OWNER_EPISODE] {
            self.move_row_art(data_dir, owner_kind, &mut out).await?;
        }
        self.db
            .query(
                "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
                 updated_at = excluded.updated_at",
            )
            .bind(ART_MIGRATION_KEY)
            .bind("done")
            .bind(Timestamp::now().0)
            .execute(&self.db)
            .await?;
        Ok(Some(out))
    }

    /// Pass 1: links each library episode to its guide row, moves the art of
    /// the old episode row it linked to its new owner, and deletes the old
    /// episode rows nothing links.
    async fn relink_library_episodes(&self, data_dir: &str, out: &mut ArtMigrated) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let before = episode_links(&mut tx).await?;
        // Only series with guide rows: without them every link would go.
        let series = tx
            .query(
                "SELECT DISTINCT s.id FROM series s \
                 JOIN titles_metadata g ON g.parent_id = s.metadata_id \
                 WHERE g.provider LIKE '%:guide' AND g.kind = ?",
            )
            .bind(TITLE_EPISODE)
            .fetch_all_tx(&mut tx)
            .await?;
        for row in &series {
            let id: String = row.get("id")?;
            self.link_guide_episodes_tx(&mut tx, &id).await?;
        }
        let after = episode_links(&mut tx).await?;
        let old_rows: BTreeSet<String> = tx
            .query(
                "SELECT id FROM titles_metadata \
                 WHERE kind = ? AND provider NOT LIKE '%:guide'",
            )
            .bind(TITLE_EPISODE)
            .fetch_all_tx(&mut tx)
            .await?
            .iter()
            .map(|row| row.get::<String>("id"))
            .collect::<std::result::Result<_, _>>()?;
        tx.commit().await?;

        // The art of an old episode row goes to the first episode that left it.
        let mut heirs: BTreeMap<String, (&'static str, String)> = BTreeMap::new();
        for (episode_id, was) in &before {
            let Some(was) = was.as_ref().filter(|was| old_rows.contains(*was)) else {
                continue;
            };
            let now = after.get(episode_id).cloned().flatten();
            if now.as_ref() == Some(was) {
                continue;
            }
            heirs
                .entry(was.clone())
                .or_insert_with(|| art_owner(OWNER_EPISODE, episode_id, now.as_deref()));
        }
        out.relinked = before
            .iter()
            .filter(|(id, was)| after.get(*id) != Some(*was))
            .count() as i64;
        for (old_row, (owner_kind, owner_id)) in &heirs {
            for image in self.images_of(OWNER_METADATA, old_row).await? {
                self.rehome(data_dir, &image, owner_kind, owner_id, out)
                    .await?;
            }
        }

        let mut tx = self.db.begin().await?;
        let deleted = self.delete_unlinked_episode_rows_tx(&mut tx, None).await?;
        tx.commit().await?;
        out.episode_rows_deleted += deleted.rows;
        out.dropped += deleted.images;
        let paths = deleted.paths;
        for rel in &paths {
            if !self.file_in_use(rel).await? {
                remove_file(data_dir, rel);
            }
        }
        Ok(())
    }

    /// Pass 2: moves the images of every `owner_kind` row that links a
    /// metadata row onto that row.
    async fn move_row_art(
        &self,
        data_dir: &str,
        owner_kind: &'static str,
        out: &mut ArtMigrated,
    ) -> Result<()> {
        let Some(table) = row_table(owner_kind) else {
            return Ok(());
        };
        let rows = self
            .db
            .query(&format!(
                "SELECT i.id, i.kind, i.file_path, t.metadata_id FROM images i \
                 JOIN {table} t ON t.id = i.owner_id \
                 WHERE i.owner_kind = ? AND t.metadata_id IS NOT NULL AND t.metadata_id <> '' \
                 ORDER BY i.created_at, i.id"
            ))
            .bind(owner_kind)
            .fetch_all(&self.db)
            .await?;
        for row in &rows {
            let image = ImageRow {
                id: row.get("id")?,
                kind: row.get("kind")?,
                file_path: row.get("file_path")?,
            };
            let metadata_id: String = row.get("metadata_id")?;
            self.rehome(data_dir, &image, OWNER_METADATA, &metadata_id, out)
                .await?;
        }
        Ok(())
    }

    /// The images `(owner_kind, owner_id)` owns.
    async fn images_of(&self, owner_kind: &str, owner_id: &str) -> Result<Vec<ImageRow>> {
        let rows = self
            .db
            .query(
                "SELECT id, kind, file_path FROM images \
                 WHERE owner_kind = ? AND owner_id = ? ORDER BY created_at, id",
            )
            .bind(owner_kind.to_string())
            .bind(owner_id.to_string())
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(ImageRow {
                    id: row.get("id")?,
                    kind: row.get("kind")?,
                    file_path: row.get("file_path")?,
                })
            })
            .collect()
    }

    /// True when an image row stores its file at `rel`.
    async fn file_in_use(&self, rel: &str) -> Result<bool> {
        Ok(self
            .db
            .query("SELECT 1 FROM images WHERE file_path = ?")
            .bind(rel.to_string())
            .fetch_optional(&self.db)
            .await?
            .is_some())
    }

    /// Keys `image` to `(owner_kind, owner_id)`, moving its file to the new
    /// owner's folder. When the file is missing, or that owner already has an
    /// image of the kind, the image goes instead. An image with no file (a
    /// still not downloaded yet) is only keyed.
    async fn rehome(
        &self,
        data_dir: &str,
        image: &ImageRow,
        owner_kind: &str,
        owner_id: &str,
        out: &mut ArtMigrated,
    ) -> Result<()> {
        let source = if image.file_path.is_empty() {
            None
        } else {
            let (Some(from), Some(name)) = (
                local_path(data_dir, &image.file_path),
                Path::new(&image.file_path)
                    .file_name()
                    .and_then(|n| n.to_str()),
            ) else {
                return Err(fail(
                    "image path",
                    format!("{:?} is not under the data directory", image.file_path),
                ));
            };
            if !from.exists() {
                self.drop_image(data_dir, image).await?;
                out.dropped += 1;
                return Ok(());
            }
            Some((from, format!("images/{owner_id}/{name}")))
        };
        let taken = self
            .db
            .query(
                "SELECT 1 FROM images WHERE owner_kind = ? AND owner_id = ? AND kind = ? AND id <> ?",
            )
            .bind(owner_kind.to_string())
            .bind(owner_id.to_string())
            .bind(image.kind.clone())
            .bind(image.id.clone())
            .fetch_optional(&self.db)
            .await?
            .is_some();
        if taken {
            self.drop_image(data_dir, image).await?;
            out.deduplicated += 1;
            return Ok(());
        }
        let Some((from, rel)) = source else {
            self.key_image(&image.id, owner_kind, owner_id, "").await?;
            out.moved += 1;
            return Ok(());
        };
        if rel == image.file_path {
            self.key_image(&image.id, owner_kind, owner_id, &rel)
                .await?;
            out.moved += 1;
            return Ok(());
        }
        let to = Path::new(data_dir).join(&rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail("create image folder", e))?;
        }
        std::fs::rename(&from, &to).map_err(|e| fail("move image file", e))?;
        if let Err(error) = self.key_image(&image.id, owner_kind, owner_id, &rel).await {
            if let Err(back) = std::fs::rename(&to, &from) {
                tracing::error!(from = %to.display(), to = %from.display(), error = %back,
                    "catalog: move title art: cannot move an image file back");
            }
            return Err(error);
        }
        image_sizes::remove_variants(data_dir, &image.file_path);
        remove_empty_dir(from.parent());
        out.moved += 1;
        Ok(())
    }

    async fn key_image(
        &self,
        image_id: &str,
        owner_kind: &str,
        owner_id: &str,
        rel: &str,
    ) -> Result<()> {
        self.db
            .query("UPDATE images SET owner_kind = ?, owner_id = ?, file_path = ? WHERE id = ?")
            .bind(owner_kind.to_string())
            .bind(owner_id.to_string())
            .bind(rel.to_string())
            .bind(image_id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Deletes an image row, and its file unless another row stores it.
    async fn drop_image(&self, data_dir: &str, image: &ImageRow) -> Result<()> {
        self.db
            .query("DELETE FROM images WHERE id = ?")
            .bind(image.id.clone())
            .execute(&self.db)
            .await?;
        if !image.file_path.is_empty() && !self.file_in_use(&image.file_path).await? {
            remove_file(data_dir, &image.file_path);
        }
        Ok(())
    }
}

/// Every library episode's link, by episode id.
async fn episode_links(tx: &mut db::Tx) -> Result<BTreeMap<String, Option<String>>> {
    let rows = tx
        .query("SELECT id, metadata_id FROM episodes")
        .fetch_all_tx(tx)
        .await?;
    let mut out = BTreeMap::new();
    for row in &rows {
        out.insert(row.get("id")?, row.get("metadata_id")?);
    }
    Ok(out)
}

/// `rel` under the data directory; `None` for a path that leaves it.
fn local_path(data_dir: &str, rel: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(rel);
    let local = !path.is_absolute()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    local.then(|| Path::new(data_dir).join(path))
}

/// Deletes an image file and its cached sizes. A missing file is fine.
fn remove_file(data_dir: &str, rel: &str) {
    image_sizes::remove_variants(data_dir, rel);
    let Some(path) = local_path(data_dir, rel) else {
        tracing::warn!(
            path = rel,
            "catalog: move title art: image path outside the data directory"
        );
        return;
    };
    match std::fs::remove_file(&path) {
        Ok(()) => remove_empty_dir(path.parent()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "catalog: move title art: delete image file")
        }
    }
}

/// Deletes an owner's image folder once its last file is gone.
fn remove_empty_dir(dir: Option<&Path>) {
    let Some(dir) = dir else { return };
    match std::fs::remove_dir(dir) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
            ) => {}
        Err(error) => {
            tracing::warn!(path = %dir.display(), %error, "catalog: move title art: delete image folder")
        }
    }
}
