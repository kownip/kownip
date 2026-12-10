//! The stored PAR2 set, data files and posted date of built-in Usenet
//! downloads (`usenet_downloads`, `usenet_par2_volumes`,
//! `usenet_data_files`).
//!
//! The key is the engine job id: the grab's client item id, and the `job`
//! of a stream marker. To find the set of a catalog file, read its marker
//! and call [`UsenetReleases::get`] with the marker's `job`.

use crate::download::engine_usenet::{DataFile, Par2Segment, Par2Volume, UsenetRelease};
use moss_platform::db::{self, Db};
use moss_platform::timestamp::Timestamp;

/// A stored release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRelease {
    /// The engine job id.
    pub download_id: String,
    /// The grab that added it, if known.
    pub grab_id: Option<String>,
    /// The release name.
    pub release_title: String,
    /// The PAR2 set and posted date.
    pub release: UsenetRelease,
    /// When it was stored.
    pub created_at: Timestamp,
}

/// Keeps the stored releases.
#[derive(Clone)]
pub struct UsenetReleases {
    db: Db,
}

impl UsenetReleases {
    /// A store over `db`.
    pub fn new(db: Db) -> UsenetReleases {
        UsenetReleases { db }
    }

    /// Stores `release` for `download_id`, replacing an older row.
    pub async fn save(
        &self,
        download_id: &str,
        grab_id: Option<&str>,
        release_title: &str,
        release: &UsenetRelease,
        now: Timestamp,
    ) -> Result<(), db::Error> {
        let mut tx = self.db.begin().await?;
        let delete = tx
            .query("DELETE FROM usenet_downloads WHERE download_id = ?")
            .bind(download_id);
        tx.execute(delete).await?;
        let insert = tx
            .query(
                "INSERT INTO usenet_downloads (download_id, grab_id, release_title, posted_at, \
                 created_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(download_id)
            .bind(grab_id.map(str::to_string))
            .bind(release_title)
            .bind(release.posted_at)
            .bind(now.0);
        tx.execute(insert).await?;
        for (i, volume) in release.par2.iter().enumerate() {
            let segments = serde_json::to_string(&volume.segments).expect("segments are JSON");
            let insert = tx
                .query(
                    "INSERT INTO usenet_par2_volumes (download_id, volume_index, name, size, \
                     segments) VALUES (?, ?, ?, ?, ?)",
                )
                .bind(download_id)
                .bind(i as i64)
                .bind(volume.name.as_str())
                .bind(volume.size.map(|s| s as i64))
                .bind(segments);
            tx.execute(insert).await?;
        }
        for (i, file) in release.files.iter().enumerate() {
            let segments = serde_json::to_string(&file.segments).expect("segments are JSON");
            let insert = tx
                .query(
                    "INSERT INTO usenet_data_files (download_id, file_index, name, segments) \
                     VALUES (?, ?, ?, ?)",
                )
                .bind(download_id)
                .bind(i as i64)
                .bind(file.name.as_str())
                .bind(segments);
            tx.execute(insert).await?;
        }
        tx.commit().await
    }

    /// Records the import's article check (`full` or `sample`) for
    /// `download_id`.
    pub async fn set_verify(&self, download_id: &str, verify: &str) -> Result<(), db::Error> {
        self.db
            .query("UPDATE usenet_downloads SET verify = ? WHERE download_id = ?")
            .bind(verify)
            .bind(download_id)
            .execute(&self.db)
            .await
            .map(|_| ())
    }

    /// The release stored for `download_id`.
    pub async fn get(&self, download_id: &str) -> Result<Option<StoredRelease>, db::Error> {
        let Some(row) = self
            .db
            .query(
                "SELECT download_id, grab_id, release_title, posted_at, created_at \
                 FROM usenet_downloads WHERE download_id = ?",
            )
            .bind(download_id)
            .fetch_optional(&self.db)
            .await?
        else {
            return Ok(None);
        };
        let volumes = self
            .db
            .query(
                "SELECT name, size, segments FROM usenet_par2_volumes WHERE download_id = ? \
                 ORDER BY volume_index",
            )
            .bind(download_id)
            .fetch_all(&self.db)
            .await?;
        let mut par2 = Vec::with_capacity(volumes.len());
        for v in &volumes {
            let size: Option<i64> = v.get("size")?;
            let segments: String = v.get("segments")?;
            par2.push(Par2Volume {
                name: v.get("name")?,
                size: size.map(|s| s as u64),
                segments: serde_json::from_str::<Vec<Par2Segment>>(&segments).map_err(|e| {
                    db::Error::Message(format!("usenet_par2_volumes.segments: {e}"))
                })?,
            });
        }
        let rows = self
            .db
            .query(
                "SELECT name, segments FROM usenet_data_files WHERE download_id = ? \
                 ORDER BY file_index",
            )
            .bind(download_id)
            .fetch_all(&self.db)
            .await?;
        let mut files = Vec::with_capacity(rows.len());
        for f in &rows {
            let segments: String = f.get("segments")?;
            files.push(DataFile {
                name: f.get("name")?,
                segments: serde_json::from_str::<Vec<Par2Segment>>(&segments)
                    .map_err(|e| db::Error::Message(format!("usenet_data_files.segments: {e}")))?,
            });
        }
        Ok(Some(StoredRelease {
            download_id: row.get("download_id")?,
            grab_id: row.get("grab_id")?,
            release_title: row.get("release_title")?,
            release: UsenetRelease {
                posted_at: row.get("posted_at")?,
                par2,
                files,
            },
            created_at: Timestamp(row.get("created_at")?),
        }))
    }
}
