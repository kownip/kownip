//! Stored size limits and quality profiles.

use std::collections::HashMap;

use thiserror::Error;

use crate::platform::db::{self, Db, Row, Value};
use crate::release::{Profile, Quality, SizeLimits};
use crate::timestamp::Timestamp;

/// A quality error.
#[derive(Debug, Error)]
pub enum Error {
    /// No such profile.
    #[error("quality: not found")]
    NotFound,
    /// Another profile has that name.
    #[error("quality: profile name taken")]
    NameTaken,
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

/// Keeps size limits and profiles.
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
