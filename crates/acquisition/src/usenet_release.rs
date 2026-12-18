//! The stored PAR2 set, data files and posted date of built-in Usenet
//! downloads (`usenet_downloads`, `usenet_par2_volumes`,
//! `usenet_data_files`).
//!
//! The key is the engine job id: the grab's client item id, and the `job`
//! of a stream marker. To find the set of a catalog file, read its marker
//! and call [`UsenetReleases::get`] with the marker's `job`.

use moss_download::engine_usenet::{DataFile, Par2Segment, Par2Volume, Passwords, UsenetRelease};
use moss_platform::db::{self, Db};
use moss_platform::sealed;
use moss_platform::secrets::Secret;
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

/// The associated data of a row's sealed passwords.
fn password_label(download_id: &str) -> String {
    sealed::row_label("usenet_downloads", download_id)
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

    /// The stored text of `passwords`: sealed, or `None` when there are none. Without
    /// the server's key they are not stored: a plain password never reaches the
    /// database.
    fn seal_passwords(&self, download_id: &str, passwords: &Passwords) -> Option<String> {
        if passwords.is_empty() {
            return None;
        }
        let Some(key) = self.db.sealing_key() else {
            tracing::warn!(
                job = download_id,
                "downloads: no secret key is loaded, so the post's password is not stored"
            );
            return None;
        };
        let json = serde_json::to_string(passwords).expect("passwords are JSON");
        Some(key.seal(&password_label(download_id), &Secret::new(json)))
    }

    /// Opens what [`seal_passwords`](Self::seal_passwords) stored. Passwords that do not
    /// open are lost, not an error: the rest of the release is still good.
    fn open_passwords(&self, download_id: &str, stored: Option<String>) -> Passwords {
        let Some(stored) = stored else {
            return Passwords::default();
        };
        let opened = self
            .db
            .sealing_key()
            .and_then(|key| key.open(&password_label(download_id), &stored).ok())
            .and_then(|secret| serde_json::from_str(secret.reveal()).ok());
        opened.unwrap_or_else(|| {
            tracing::warn!(
                job = download_id,
                "downloads: the stored password of the post does not open with this secret key"
            );
            Passwords::default()
        })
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
                 created_at, passwords) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(download_id)
            .bind(grab_id.map(str::to_string))
            .bind(release_title)
            .bind(release.posted_at)
            .bind(now.0)
            .bind(self.seal_passwords(download_id, &release.passwords));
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
                "SELECT download_id, grab_id, release_title, posted_at, created_at, passwords \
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
                passwords: self.open_passwords(download_id, row.get("passwords")?),
            },
            created_at: Timestamp(row.get("created_at")?),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_platform::db::dbtest::open_test_db;
    use moss_platform::sealed::{is_sealed, SealingKey};

    #[tokio::test]
    async fn the_passwords_are_stored_sealed_and_open_again() {
        let db = open_test_db().await;
        let store = UsenetReleases::new(db.db().clone());
        let mut release = UsenetRelease::default();
        release.passwords.push("secret");
        for (id, release) in [("job", &release), ("open", &UsenetRelease::default())] {
            store
                .save(id, None, "Movie", release, Timestamp(1))
                .await
                .unwrap();
        }
        let column = |id: &'static str| {
            let db = db.db().clone();
            async move {
                db.query("SELECT passwords FROM usenet_downloads WHERE download_id = ?")
                    .bind(id)
                    .fetch_one(&db)
                    .await
                    .unwrap()
                    .get::<Option<String>>("passwords")
                    .unwrap()
            }
        };
        let stored = column("job").await.expect("stored");
        assert!(is_sealed(&stored) && !stored.contains("secret"));
        assert_eq!(column("open").await, None);
        let kept = store.get("job").await.unwrap().unwrap();
        assert_eq!(kept.release, release);
        assert!(!format!("{kept:?}").contains("secret"));

        // With another key the password is lost, the rest of the release is not.
        db.set_sealing_key(SealingKey::generate());
        let kept = store.get("job").await.unwrap().unwrap();
        assert!(kept.release.passwords.is_empty());
    }
}
