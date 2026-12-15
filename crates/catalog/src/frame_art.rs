//! Posters and backdrops taken from a title's own video, for titles that have
//! no artwork ([`ORIGIN_FRAME`]).
//!
//! Frame images live on the library row (`movie` or `series`), never on a
//! metadata row. Provider art comes first wherever images are read
//! ([`super::image_owner::first_image_sql`], [`Store::list_art`]), so a title
//! that gets matched shows its provider poster at once; the frame-poster
//! plan then drops the frame image ([`Store::drop_superseded_frames`]).
//! [`Store::replace_images`] never touches frame images, and
//! [`Store::replace_frame_images`] never touches provider art.

use super::image_owner::{has_image_args, has_image_sql};
use super::store::new_id;
use super::*;
use moss_platform::db::Row;

/// A title without a poster and the file to take one from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameWant {
    /// [`OWNER_MOVIE`] or [`OWNER_SERIES`].
    pub owner_kind: String,
    /// The movie's or series' id.
    pub owner_id: String,
    /// The library the title is in.
    pub library_id: String,
    /// The video file: the movie's largest, or the series' first episode
    /// (specials last).
    pub file_id: String,
    /// The file's absolute path.
    pub path: String,
    /// The file's duration from its probe.
    pub duration_ms: i64,
}

/// A frame image to store: its kind, its path under the data directory and
/// its length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameImage {
    /// [`IMAGE_POSTER`] or [`IMAGE_BACKDROP`].
    pub kind: String,
    pub file_path: String,
    pub size_bytes: Option<i64>,
}

/// The movies (with `m`) and series (with `s`) of the filter `filter`, with
/// no poster of any origin, each with the file to read. Binds, in order:
/// the movie filter's values, [`has_image_args`] for movies, the series
/// filter's values, [`has_image_args`] for series.
fn wants_sql(movie_filter: &str, series_filter: &str) -> String {
    format!(
        "SELECT 'movie' AS owner_kind, m.id AS owner_id, m.library_id, vf.id AS file_id, \
           l.root_path, vf.rel_path, vf.duration_ms \
         FROM movies m JOIN libraries l ON l.id = m.library_id \
         JOIN video_files vf ON vf.id = ( \
           SELECT f.id FROM video_files f \
           WHERE f.owner_kind = 'movie' AND f.owner_id = m.id AND f.removed_at IS NULL \
             AND f.duration_ms > 0 \
           ORDER BY f.size DESC, f.id LIMIT 1) \
         WHERE {movie_filter} AND NOT {movie_has} \
         UNION ALL \
         SELECT 'series' AS owner_kind, s.id AS owner_id, s.library_id, vf.id AS file_id, \
           l.root_path, vf.rel_path, vf.duration_ms \
         FROM series s JOIN libraries l ON l.id = s.library_id \
         JOIN video_files vf ON vf.id = ( \
           SELECT f.id FROM episodes e \
           JOIN seasons sn ON sn.id = e.season_id \
           JOIN video_files f ON f.owner_kind = 'episode' AND f.owner_id = e.id \
           WHERE e.series_id = s.id AND f.removed_at IS NULL AND f.duration_ms > 0 \
           ORDER BY CASE WHEN sn.number = 0 THEN 1 ELSE 0 END, sn.number, e.number, f.id \
           LIMIT 1) \
         WHERE {series_filter} AND NOT {series_has} \
         ORDER BY owner_kind, owner_id",
        movie_has = has_image_sql("m"),
        series_has = has_image_sql("s"),
    )
}

fn want(row: &Row) -> Result<FrameWant> {
    let root: String = row.get("root_path")?;
    let rel: String = row.get("rel_path")?;
    Ok(FrameWant {
        owner_kind: row.get("owner_kind")?,
        owner_id: row.get("owner_id")?,
        library_id: row.get("library_id")?,
        file_id: row.get("file_id")?,
        path: std::path::Path::new(&root)
            .join(rel)
            .to_string_lossy()
            .into_owned(),
        duration_ms: row.get("duration_ms")?,
    })
}

impl Store {
    /// The titles of a library that have no poster (not from a provider and
    /// not from a frame) and a present file with a known duration.
    pub async fn frame_wants(&self, library_id: &str) -> Result<Vec<FrameWant>> {
        let mut query = self
            .db
            .query(&self.q(&wants_sql("m.library_id = ?", "s.library_id = ?")))
            .bind(library_id.to_string());
        for v in has_image_args(OWNER_MOVIE, IMAGE_POSTER) {
            query = query.bind(v);
        }
        query = query.bind(library_id.to_string());
        for v in has_image_args(OWNER_SERIES, IMAGE_POSTER) {
            query = query.bind(v);
        }
        let rows = query.fetch_all(&self.db).await?;
        rows.iter().map(want).collect()
    }

    /// [`Self::frame_wants`] for one title: `None` when it has a poster, no
    /// usable file, or does not exist.
    pub async fn frame_want(&self, owner_kind: &str, owner_id: &str) -> Result<Option<FrameWant>> {
        // The other half of the union matches nothing.
        let (movie_filter, series_filter) = match owner_kind {
            OWNER_MOVIE => ("m.id = ?", "1 = 0 AND s.id = ?"),
            OWNER_SERIES => ("1 = 0 AND m.id = ?", "s.id = ?"),
            _ => return Ok(None),
        };
        let mut query = self
            .db
            .query(&self.q(&wants_sql(movie_filter, series_filter)))
            .bind(owner_id.to_string());
        for v in has_image_args(OWNER_MOVIE, IMAGE_POSTER) {
            query = query.bind(v);
        }
        query = query.bind(owner_id.to_string());
        for v in has_image_args(OWNER_SERIES, IMAGE_POSTER) {
            query = query.bind(v);
        }
        let row = query.fetch_optional(&self.db).await?;
        row.as_ref().map(want).transpose()
    }

    /// Replaces the owner's frame images of each kind in `images` with them,
    /// in one transaction, and returns the paths of the files they replace
    /// (for the caller to delete). Provider art is left alone.
    pub async fn replace_frame_images(
        &self,
        owner_kind: &str,
        owner_id: &str,
        images: &[FrameImage],
    ) -> Result<Vec<String>> {
        let mut tx = self.db.begin().await?;
        let mut old = Vec::new();
        let now = self.now();
        for img in images {
            let rows = tx
                .query(&self.q(
                    "SELECT file_path FROM images \
                     WHERE owner_kind = ? AND owner_id = ? AND kind = ? AND origin = ?",
                ))
                .bind(owner_kind.to_string())
                .bind(owner_id.to_string())
                .bind(img.kind.clone())
                .bind(ORIGIN_FRAME)
                .fetch_all_tx(&mut tx)
                .await?;
            for row in &rows {
                let path: String = row.get("file_path")?;
                if path != img.file_path {
                    old.push(path);
                }
            }
            tx.query(&self.q(
                "DELETE FROM images WHERE owner_kind = ? AND owner_id = ? AND kind = ? AND origin = ?",
            ))
            .bind(owner_kind.to_string())
            .bind(owner_id.to_string())
            .bind(img.kind.clone())
            .bind(ORIGIN_FRAME)
            .execute_tx(&mut tx)
            .await?;
            tx.query(&self.q(
                "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at, size_bytes, origin) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            ))
            .bind(new_id())
            .bind(owner_kind.to_string())
            .bind(owner_id.to_string())
            .bind(img.kind.clone())
            .bind(img.file_path.clone())
            .bind(now)
            .bind(img.size_bytes)
            .bind(ORIGIN_FRAME)
            .execute_tx(&mut tx)
            .await?;
        }
        self.touch_owner_libraries(&mut tx, owner_kind, owner_id)
            .await?;
        tx.commit().await?;
        Ok(old)
    }

    /// Deletes the frame images of a library's titles that now have provider
    /// art of the same kind (on their metadata row or their own), and
    /// returns their paths (for the caller to delete).
    pub async fn drop_superseded_frames(&self, library_id: &str) -> Result<Vec<String>> {
        let superseded = |table: &str, owner: &str| {
            format!(
                "SELECT i.id, i.file_path FROM images i \
                 JOIN {table} t ON i.owner_kind = '{owner}' AND i.owner_id = t.id \
                 WHERE t.library_id = ? AND i.origin = 'frame' AND EXISTS ( \
                   SELECT 1 FROM images p WHERE p.kind = i.kind AND p.origin <> 'frame' \
                   AND ((p.owner_kind = '{OWNER_METADATA}' AND p.owner_id = t.metadata_id) \
                     OR (p.owner_kind = '{owner}' AND p.owner_id = t.id)))"
            )
        };
        let mut tx = self.db.begin().await?;
        let rows = tx
            .query(&self.q(&format!(
                "{} UNION ALL {}",
                superseded("movies", OWNER_MOVIE),
                superseded("series", OWNER_SERIES)
            )))
            .bind(library_id.to_string())
            .bind(library_id.to_string())
            .fetch_all_tx(&mut tx)
            .await?;
        let mut paths = Vec::with_capacity(rows.len());
        for row in &rows {
            let id: String = row.get("id")?;
            tx.query(&self.q("DELETE FROM images WHERE id = ?"))
                .bind(id)
                .execute_tx(&mut tx)
                .await?;
            paths.push(row.get("file_path")?);
        }
        if !paths.is_empty() {
            self.touch_library(&mut tx, library_id).await?;
        }
        tx.commit().await?;
        Ok(paths)
    }
}
