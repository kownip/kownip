//! Stored size limits and quality profiles.

use std::collections::HashMap;

use thiserror::Error;

use moss_platform::db::{self, Db, Row, Value};
use moss_platform::timestamp::Timestamp;
use moss_release::{CustomFormat, Profile, Quality, SizeLimits};

/// A quality error.
#[derive(Debug, Error)]
pub enum Error {
    /// No such profile.
    #[error("quality: not found")]
    NotFound,
    /// Another profile has that name.
    #[error("quality: profile name taken")]
    NameTaken,
    /// Another custom format has that name.
    #[error("quality: custom format name taken")]
    FormatNameTaken,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
    /// A stored profile is not valid JSON for a profile.
    #[error("quality: stored profile {id}: {message}")]
    Corrupt {
        /// The profile id.
        id: String,
        /// What was wrong.
        message: String,
    },
}

/// A profile with its id and times.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredProfile {
    /// The profile id.
    pub id: String,
    /// The profile.
    pub profile: Profile,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// A custom format with its id and times.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredFormat {
    /// The format id.
    pub id: String,
    /// The format.
    pub format: CustomFormat,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// Keeps size limits, profiles and custom formats.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

fn opt(v: Option<f64>) -> Value {
    v.map_or(Value::NullF64, Value::F64)
}

fn is_unique_violation(err: &db::Error) -> bool {
    let message = err.to_string().to_lowercase();
    message.contains("unique") || message.contains("duplicate key")
}

fn name_key(profile: &Profile) -> String {
    profile.name.trim().to_lowercase()
}

fn format_key(format: &CustomFormat) -> String {
    format.name.trim().to_lowercase()
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// The limits the administrator changed, by quality. A row for an unknown
    /// quality (a key from a newer build) is skipped.
    pub async fn size_overrides(&self) -> Result<HashMap<Quality, SizeLimits>, Error> {
        let rows = self
            .db
            .query("SELECT quality, min_mb, preferred_mb, max_mb FROM quality_sizes")
            .fetch_all(&self.db)
            .await?;
        let mut out = HashMap::new();
        for row in &rows {
            let key: String = row.get("quality")?;
            let Some(quality) = Quality::from_key(&key) else {
                continue;
            };
            out.insert(
                quality,
                SizeLimits {
                    min: row.get("min_mb")?,
                    preferred: row.get("preferred_mb")?,
                    max: row.get("max_mb")?,
                },
            );
        }
        Ok(out)
    }

    /// Sets the limits of `quality`.
    pub async fn set_limits(&self, quality: Quality, limits: &SizeLimits) -> Result<(), Error> {
        let mut tx = self.db.begin().await?;
        self.db
            .query("DELETE FROM quality_sizes WHERE quality = ?")
            .bind(quality.key())
            .execute_tx(&mut tx)
            .await?;
        self.db
            .query(
                "INSERT INTO quality_sizes (quality, min_mb, preferred_mb, max_mb) VALUES (?, ?, ?, ?)",
            )
            .bind(quality.key())
            .bind(limits.min)
            .bind(opt(limits.preferred))
            .bind(opt(limits.max))
            .execute_tx(&mut tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Returns `quality` to its built-in limits.
    pub async fn reset_limits(&self, quality: Quality) -> Result<(), Error> {
        self.db
            .query("DELETE FROM quality_sizes WHERE quality = ?")
            .bind(quality.key())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// The titles the administrator set, by quality. A row for an unknown
    /// quality (a key from a newer build) is skipped.
    pub async fn titles(&self) -> Result<HashMap<Quality, String>, Error> {
        let rows = self
            .db
            .query("SELECT quality, title FROM quality_titles")
            .fetch_all(&self.db)
            .await?;
        let mut out = HashMap::new();
        for row in &rows {
            let key: String = row.get("quality")?;
            if let Some(quality) = Quality::from_key(&key) {
                out.insert(quality, row.get("title")?);
            }
        }
        Ok(out)
    }

    /// Sets the title of `quality`.
    pub async fn set_title(&self, quality: Quality, title: &str) -> Result<(), Error> {
        let mut tx = self.db.begin().await?;
        self.db
            .query("DELETE FROM quality_titles WHERE quality = ?")
            .bind(quality.key())
            .execute_tx(&mut tx)
            .await?;
        self.db
            .query("INSERT INTO quality_titles (quality, title) VALUES (?, ?)")
            .bind(quality.key())
            .bind(title)
            .execute_tx(&mut tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Returns `quality` to its own name as its title.
    pub async fn reset_title(&self, quality: Quality) -> Result<(), Error> {
        self.db
            .query("DELETE FROM quality_titles WHERE quality = ?")
            .bind(quality.key())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Every profile, ordered by name.
    pub async fn list_profiles(&self) -> Result<Vec<StoredProfile>, Error> {
        let rows = self
            .db
            .query(
                "SELECT id, body, created_at, updated_at FROM quality_profiles ORDER BY name_key, id",
            )
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan).collect()
    }

    /// The profile `id`.
    pub async fn get_profile(&self, id: &str) -> Result<StoredProfile, Error> {
        let row = self
            .db
            .query("SELECT id, body, created_at, updated_at FROM quality_profiles WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(scan).unwrap_or(Err(Error::NotFound))
    }

    /// Stores a new profile under `id`.
    pub async fn create_profile(
        &self,
        id: &str,
        profile: &Profile,
        now: Timestamp,
    ) -> Result<StoredProfile, Error> {
        let body = serde_json::to_string(profile).expect("a profile is JSON");
        let result = self
            .db
            .query(
                "INSERT INTO quality_profiles (id, name_key, body, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(name_key(profile))
            .bind(body)
            .bind(now.0)
            .bind(now.0)
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::NameTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(_) => Ok(StoredProfile {
                id: id.to_string(),
                profile: profile.clone(),
                created_at: now,
                updated_at: now,
            }),
        }
    }

    /// Replaces the profile `id`.
    pub async fn update_profile(
        &self,
        id: &str,
        profile: &Profile,
        now: Timestamp,
    ) -> Result<StoredProfile, Error> {
        let body = serde_json::to_string(profile).expect("a profile is JSON");
        let result = self
            .db
            .query(
                "UPDATE quality_profiles SET name_key = ?, body = ?, updated_at = ? WHERE id = ?",
            )
            .bind(name_key(profile))
            .bind(body)
            .bind(now.0)
            .bind(id)
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::NameTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(0) => Err(Error::NotFound),
            Ok(_) => self.get_profile(id).await,
        }
    }

    /// Every custom format, ordered by name.
    pub async fn list_formats(&self) -> Result<Vec<StoredFormat>, Error> {
        let rows = self
            .db
            .query(
                "SELECT id, body, created_at, updated_at FROM custom_formats ORDER BY name_key, id",
            )
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan_format).collect()
    }

    /// The custom format `id`.
    pub async fn get_format(&self, id: &str) -> Result<StoredFormat, Error> {
        let row = self
            .db
            .query("SELECT id, body, created_at, updated_at FROM custom_formats WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref()
            .map(scan_format)
            .unwrap_or(Err(Error::NotFound))
    }

    /// Stores a new custom format under `id`.
    pub async fn create_format(
        &self,
        id: &str,
        format: &CustomFormat,
        now: Timestamp,
    ) -> Result<StoredFormat, Error> {
        let body = serde_json::to_string(format).expect("a format is JSON");
        let result = self
            .db
            .query(
                "INSERT INTO custom_formats (id, name_key, body, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(format_key(format))
            .bind(body)
            .bind(now.0)
            .bind(now.0)
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::FormatNameTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(_) => Ok(StoredFormat {
                id: id.to_string(),
                format: format.clone(),
                created_at: now,
                updated_at: now,
            }),
        }
    }

    /// Replaces the custom format `id`.
    pub async fn update_format(
        &self,
        id: &str,
        format: &CustomFormat,
        now: Timestamp,
    ) -> Result<StoredFormat, Error> {
        let body = serde_json::to_string(format).expect("a format is JSON");
        let result = self
            .db
            .query("UPDATE custom_formats SET name_key = ?, body = ?, updated_at = ? WHERE id = ?")
            .bind(format_key(format))
            .bind(body)
            .bind(now.0)
            .bind(id)
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::FormatNameTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(0) => Err(Error::NotFound),
            Ok(_) => self.get_format(id).await,
        }
    }

    /// Deletes the custom format `id` and removes its score from every
    /// profile that has one.
    pub async fn delete_format(&self, id: &str, now: Timestamp) -> Result<(), Error> {
        let n = self
            .db
            .query("DELETE FROM custom_formats WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        for stored in self.list_profiles().await? {
            if stored.profile.scores.iter().any(|s| s.format == id) {
                let mut profile = stored.profile;
                profile.scores.retain(|s| s.format != id);
                self.update_profile(&stored.id, &profile, now).await?;
            }
        }
        Ok(())
    }

    /// Deletes the profile `id`.
    pub async fn delete_profile(&self, id: &str) -> Result<(), Error> {
        let n = self
            .db
            .query("DELETE FROM quality_profiles WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

fn scan(row: &Row) -> Result<StoredProfile, Error> {
    let id: String = row.get("id")?;
    let body: String = row.get("body")?;
    let profile = serde_json::from_str(&body).map_err(|e| Error::Corrupt {
        id: id.clone(),
        message: e.to_string(),
    })?;
    Ok(StoredProfile {
        id,
        profile,
        created_at: Timestamp(row.get("created_at")?),
        updated_at: Timestamp(row.get("updated_at")?),
    })
}

fn scan_format(row: &Row) -> Result<StoredFormat, Error> {
    let id: String = row.get("id")?;
    let body: String = row.get("body")?;
    let format = serde_json::from_str(&body).map_err(|e| Error::Corrupt {
        id: id.clone(),
        message: e.to_string(),
    })?;
    Ok(StoredFormat {
        id,
        format,
        created_at: Timestamp(row.get("created_at")?),
        updated_at: Timestamp(row.get("updated_at")?),
    })
}
