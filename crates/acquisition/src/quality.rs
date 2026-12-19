//! Stored size limits and quality profiles.

use std::collections::HashMap;

use thiserror::Error;

use moss_platform::db::{self, Db, Row, Value};
use moss_platform::timestamp::Timestamp;
use moss_release::naming::Config as NamingConfig;
use moss_release::{CustomFormat, FormatError, Profile, Quality, SizeLimits};

pub use super::built_formats::{blocking, original_language, scoring, BuiltFormats, Limit};
use super::built_formats::{body_of, format_row, FormatRow};
use super::rulefile::presets::Origin;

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
    /// The profile is in use and the delete names no replacement.
    #[error("quality: profile in use")]
    InUse(ProfileUsage),
    /// A custom format breaks a rule.
    #[error("quality: {0}")]
    Invalid(FormatError),
    /// There is no room for the custom format beside the stored ones.
    #[error("quality: too much for one server: {0:?}")]
    TooMuch(Limit),
    /// A profile score names a custom format that does not exist.
    #[error("quality: unknown custom format {0}")]
    UnknownFormat(String),
    /// The naming config names the custom format, and the new name is one a
    /// naming pattern cannot hold (see [`moss_release::naming::nameable`]).
    #[error("quality: the naming config cannot name the format so")]
    FormatNotNameable,
    /// The naming config names the custom format; `0` lists the patterns.
    #[error("quality: the naming config names the format")]
    FormatInNaming(Vec<&'static str>),
    /// The replacement of a deleted profile is the profile itself, or does
    /// not exist.
    #[error("quality: bad replacement profile")]
    BadReplacement,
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
    /// Where it came from, when it was added from a preset.
    pub origin: Option<Origin>,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// What uses a profile. A delete is refused while any count is above 0,
/// unless it names a replacement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct ProfileUsage {
    /// Whether it is the server's default profile, while other profiles
    /// exist.
    pub server_default: bool,
    /// Libraries whose default profile it is.
    pub libraries: i64,
    /// Films that name it.
    pub movies: i64,
    /// Series that name it.
    pub series: i64,
    /// Requests (any state) that name it.
    pub requests: i64,
}

impl ProfileUsage {
    /// Whether nothing uses the profile.
    pub fn is_unused(&self) -> bool {
        *self == ProfileUsage::default()
    }
}

/// A custom format with its id and times.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredFormat {
    /// The format id.
    pub id: String,
    /// The format.
    pub format: CustomFormat,
    /// Where it came from, when it was added from a preset.
    pub origin: Option<Origin>,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// A new custom format or profile of a [`Batch`].
#[derive(Debug, Clone, PartialEq)]
pub struct New<T> {
    /// Its new id.
    pub id: String,
    /// The format or profile.
    pub item: T,
    /// Where it came from, when it is from a preset.
    pub origin: Option<Origin>,
}

/// What an import stores: all of it, or nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Batch {
    /// New custom formats.
    pub formats: Vec<New<CustomFormat>>,
    /// New profiles. A score names a format that is here or in `formats`, by
    /// id.
    pub profiles: Vec<New<Profile>>,
    /// Size limits to set. Limits equal to the built-in ones remove the
    /// change.
    pub limits: Vec<(Quality, SizeLimits)>,
    /// Titles to set. An empty one, or the quality's own name, removes the
    /// title.
    pub titles: Vec<(Quality, String)>,
}

/// An import that was refused. Nothing of it is stored.
#[derive(Debug, Error)]
#[error("{error}")]
pub struct BatchError {
    /// The name of the format or profile at fault, when one is.
    pub name: Option<String>,
    /// Why.
    pub error: Error,
}

impl<E: Into<Error>> From<E> for BatchError {
    fn from(error: E) -> BatchError {
        BatchError {
            name: None,
            error: error.into(),
        }
    }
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

    pub(super) fn db(&self) -> &Db {
        &self.db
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
        self.set_limits_tx(&mut tx, quality, limits).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn set_limits_tx(
        &self,
        tx: &mut db::Tx,
        quality: Quality,
        limits: &SizeLimits,
    ) -> Result<(), Error> {
        self.db
            .query("DELETE FROM quality_sizes WHERE quality = ?")
            .bind(quality.key())
            .execute_tx(tx)
            .await?;
        // Limits equal to the built-in ones are no change.
        if *limits == quality.default_limits() {
            return Ok(());
        }
        self.db
            .query(
                "INSERT INTO quality_sizes (quality, min_mb, preferred_mb, max_mb) VALUES (?, ?, ?, ?)",
            )
            .bind(quality.key())
            .bind(limits.min)
            .bind(opt(limits.preferred))
            .bind(opt(limits.max))
            .execute_tx(tx)
            .await?;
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
        self.set_title_tx(&mut tx, quality, title).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn set_title_tx(
        &self,
        tx: &mut db::Tx,
        quality: Quality,
        title: &str,
    ) -> Result<(), Error> {
        self.db
            .query("DELETE FROM quality_titles WHERE quality = ?")
            .bind(quality.key())
            .execute_tx(tx)
            .await?;
        // An empty title, or the quality's own name, is no title.
        if title.is_empty() || title == quality.name() {
            return Ok(());
        }
        self.db
            .query("INSERT INTO quality_titles (quality, title) VALUES (?, ?)")
            .bind(quality.key())
            .bind(title)
            .execute_tx(tx)
            .await?;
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
                "SELECT id, body, origin, created_at, updated_at FROM quality_profiles ORDER BY name_key, id",
            )
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan).collect()
    }

    /// The profile `id`.
    pub async fn get_profile(&self, id: &str) -> Result<StoredProfile, Error> {
        let row = self
            .db
            .query("SELECT id, body, origin, created_at, updated_at FROM quality_profiles WHERE id = ?")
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
        let mut tx = self.db.begin().await?;
        self.insert_profile_tx(&mut tx, id, profile, None, now)
            .await?;
        tx.commit().await?;
        Ok(StoredProfile {
            id: id.to_string(),
            profile: profile.clone(),
            origin: None,
            created_at: now,
            updated_at: now,
        })
    }

    async fn insert_profile_tx(
        &self,
        tx: &mut db::Tx,
        id: &str,
        profile: &Profile,
        origin: Option<&Origin>,
        now: Timestamp,
    ) -> Result<(), Error> {
        let body = serde_json::to_string(profile).expect("a profile is JSON");
        self.check_scores_tx(tx, profile).await?;
        let result = self
            .db
            .query(
                "INSERT INTO quality_profiles (id, name_key, body, origin, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(name_key(profile))
            .bind(body)
            .bind(origin.map(Origin::to_json))
            .bind(now.0)
            .bind(now.0)
            .execute_tx(tx)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => return Err(Error::NameTaken),
            Err(e) => return Err(Error::Db(e)),
            Ok(_) => {}
        }
        // The first profile becomes the server default.
        self.db
            .query(
                "INSERT INTO acquisition_defaults (id, profile_id) VALUES (1, ?) \
                 ON CONFLICT (id) DO UPDATE SET profile_id = excluded.profile_id \
                 WHERE acquisition_defaults.profile_id IS NULL",
            )
            .bind(id)
            .execute_tx(tx)
            .await?;
        Ok(())
    }

    /// Replaces the profile `id`.
    pub async fn update_profile(
        &self,
        id: &str,
        profile: &Profile,
        now: Timestamp,
    ) -> Result<StoredProfile, Error> {
        let body = serde_json::to_string(profile).expect("a profile is JSON");
        let mut tx = self.db.begin().await?;
        self.check_scores_tx(&mut tx, profile).await?;
        let result = self
            .db
            .query(
                "UPDATE quality_profiles SET name_key = ?, body = ?, updated_at = ? WHERE id = ?",
            )
            .bind(name_key(profile))
            .bind(body)
            .bind(now.0)
            .bind(id)
            .execute_tx(&mut tx)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => return Err(Error::NameTaken),
            Err(e) => return Err(Error::Db(e)),
            Ok(0) => return Err(Error::NotFound),
            Ok(_) => {}
        }
        tx.commit().await?;
        self.get_profile(id).await
    }

    /// `UnknownFormat` when a score of `profile` names a format that does
    /// not exist. Inside the write's transaction, so a format delete cannot
    /// slip in between the check and the write.
    async fn check_scores_tx(&self, tx: &mut db::Tx, profile: &Profile) -> Result<(), Error> {
        for score in &profile.scores {
            let found = self
                .db
                .query("SELECT id FROM custom_formats WHERE id = ?")
                .bind(score.format.as_str())
                .fetch_optional_tx(tx)
                .await?;
            if found.is_none() {
                return Err(Error::UnknownFormat(score.format.clone()));
            }
        }
        Ok(())
    }

    /// The stored naming settings, `None` when none were saved (the
    /// defaults name no format).
    async fn naming_tx(&self, tx: &mut db::Tx) -> Result<Option<NamingConfig>, Error> {
        let row = self
            .db
            .query("SELECT body FROM naming_config WHERE id = 1")
            .fetch_optional_tx(tx)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let body: String = row.get("body")?;
        serde_json::from_str(&body)
            .map(Some)
            .map_err(|e| Error::Corrupt {
                id: "naming_config".into(),
                message: e.to_string(),
            })
    }

    /// Every custom format, ordered by name.
    pub async fn list_formats(&self) -> Result<Vec<StoredFormat>, Error> {
        let rows = self.format_rows().await?;
        rows.iter().map(scan_format).collect()
    }

    /// The custom format `id`.
    pub async fn get_format(&self, id: &str) -> Result<StoredFormat, Error> {
        let row = self
            .db
            .query(
                "SELECT id, body, origin, created_at, updated_at FROM custom_formats WHERE id = ?",
            )
            .bind(id)
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(row) => scan_format(&format_row(&row)?),
            None => Err(Error::NotFound),
        }
    }

    /// Stores a new custom format under `id`. `Invalid` and `TooMuch` when it
    /// breaks a rule or there is no room for it.
    pub async fn create_format(
        &self,
        id: &str,
        format: &CustomFormat,
        now: Timestamp,
    ) -> Result<StoredFormat, Error> {
        let admission = self.admit(&[format], None).await.map_err(|(_, e)| e)?;
        let mut tx = self.db.begin().await?;
        self.insert_format_tx(&mut tx, id, format, None, now)
            .await?;
        tx.commit().await?;
        admission.done(self).await;
        Ok(StoredFormat {
            id: id.to_string(),
            format: format.clone(),
            origin: None,
            created_at: now,
            updated_at: now,
        })
    }

    async fn insert_format_tx(
        &self,
        tx: &mut db::Tx,
        id: &str,
        format: &CustomFormat,
        origin: Option<&Origin>,
        now: Timestamp,
    ) -> Result<(), Error> {
        let result = self
            .db
            .query(
                "INSERT INTO custom_formats (id, name_key, body, origin, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(format_key(format))
            .bind(body_of(format))
            .bind(origin.map(Origin::to_json))
            .bind(now.0)
            .bind(now.0)
            .execute_tx(tx)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::FormatNameTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(_) => Ok(()),
        }
    }

    /// Stores everything in `batch` in one transaction, or nothing when any
    /// part of it is refused. The formats go first, so that a profile can
    /// score them.
    pub async fn import_rules(&self, batch: &Batch, now: Timestamp) -> Result<(), BatchError> {
        let at = |name: &str| {
            let name = name.trim().to_string();
            move |error: Error| BatchError {
                name: Some(name),
                error,
            }
        };
        let formats: Vec<&CustomFormat> = batch.formats.iter().map(|new| &new.item).collect();
        let admission = match formats.is_empty() {
            true => None,
            false => Some(
                self.admit(&formats, None)
                    .await
                    .map_err(|(name, error)| BatchError { name, error })?,
            ),
        };
        let mut tx = self.db.begin().await?;
        for New { id, item, origin } in &batch.formats {
            self.insert_format_tx(&mut tx, id, item, origin.as_ref(), now)
                .await
                .map_err(at(&item.name))?;
        }
        for new in &batch.profiles {
            let profile = &new.item;
            self.insert_profile_tx(&mut tx, &new.id, profile, new.origin.as_ref(), now)
                .await
                .map_err(at(&profile.name))?;
        }
        for (quality, limits) in &batch.limits {
            self.set_limits_tx(&mut tx, *quality, limits).await?;
        }
        for (quality, title) in &batch.titles {
            self.set_title_tx(&mut tx, *quality, title.trim()).await?;
        }
        tx.commit().await?;
        if let Some(admission) = admission {
            admission.done(self).await;
        }
        Ok(())
    }

    /// Replaces the custom format `id`. A rename also rewrites the name in
    /// the naming patterns that name the format, in the same transaction
    /// (`FormatNotNameable` when the new name is one a pattern cannot hold).
    /// `Invalid` and `TooMuch` as for a new one.
    pub async fn update_format(
        &self,
        id: &str,
        format: &CustomFormat,
        now: Timestamp,
    ) -> Result<StoredFormat, Error> {
        let admission = self.admit(&[format], Some(id)).await.map_err(|(_, e)| e)?;
        let mut tx = self.db.begin().await?;
        let row = self
            .db
            .query(
                "SELECT id, body, origin, created_at, updated_at FROM custom_formats WHERE id = ?",
            )
            .bind(id)
            .fetch_optional_tx(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let old = scan_format(&format_row(&row)?)?.format.name;
        let new = format.name.trim();
        let mut naming = self.naming_tx(&mut tx).await?;
        let renamed = naming
            .as_mut()
            .filter(|c| old.trim() != new && c.names_format(old.trim()));
        if renamed.is_some() && !moss_release::naming::nameable(new) {
            return Err(Error::FormatNotNameable);
        }
        let result = self
            .db
            .query("UPDATE custom_formats SET name_key = ?, body = ?, updated_at = ? WHERE id = ?")
            .bind(format_key(format))
            .bind(body_of(format))
            .bind(now.0)
            .bind(id)
            .execute_tx(&mut tx)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => return Err(Error::FormatNameTaken),
            Err(e) => return Err(Error::Db(e)),
            Ok(_) => {}
        }
        if let Some(config) = renamed {
            config.rename_format(old.trim(), new);
            let body = serde_json::to_string(&*config).expect("a config is JSON");
            self.db
                .query("UPDATE naming_config SET body = ?, updated_at = ? WHERE id = 1")
                .bind(body)
                .bind(now.0)
                .execute_tx(&mut tx)
                .await?;
        }
        tx.commit().await?;
        admission.done(self).await;
        self.get_format(id).await
    }

    /// Deletes the custom format `id` and removes its score from every
    /// profile that has one, in one transaction. `FormatInNaming` while a
    /// naming pattern names it.
    pub async fn delete_format(&self, id: &str, now: Timestamp) -> Result<(), Error> {
        let mut tx = self.db.begin().await?;
        let row = self
            .db
            .query(
                "SELECT id, body, origin, created_at, updated_at FROM custom_formats WHERE id = ?",
            )
            .bind(id)
            .fetch_optional_tx(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let name = scan_format(&format_row(&row)?)?.format.name;
        if let Some(config) = self.naming_tx(&mut tx).await? {
            let mut fields: Vec<&'static str> = config
                .format_refs()
                .into_iter()
                .filter(|r| r.name.eq_ignore_ascii_case(name.trim()))
                .map(|r| r.field)
                .collect();
            fields.dedup();
            if !fields.is_empty() {
                return Err(Error::FormatInNaming(fields));
            }
        }
        let profiles = self
            .db
            .query("SELECT id, body, origin, created_at, updated_at FROM quality_profiles")
            .fetch_all_tx(&mut tx)
            .await?;
        for row in &profiles {
            let mut stored = scan(row)?;
            if !stored.profile.scores.iter().any(|s| s.format == id) {
                continue;
            }
            stored.profile.scores.retain(|s| s.format != id);
            let body = serde_json::to_string(&stored.profile).expect("a profile is JSON");
            self.db
                .query("UPDATE quality_profiles SET body = ?, updated_at = ? WHERE id = ?")
                .bind(body)
                .bind(now.0)
                .bind(stored.id.as_str())
                .execute_tx(&mut tx)
                .await?;
        }
        self.db
            .query("DELETE FROM custom_formats WHERE id = ?")
            .bind(id)
            .execute_tx(&mut tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The server's default profile: the one a title or request uses when it
    /// names none and its library has no default. `None` only when there is
    /// no profile.
    pub async fn default_profile(&self) -> Result<Option<String>, Error> {
        let row = self
            .db
            .query("SELECT profile_id FROM acquisition_defaults WHERE id = 1")
            .fetch_optional(&self.db)
            .await?;
        Ok(match row {
            Some(row) => row.get("profile_id")?,
            None => None,
        })
    }

    /// Makes `id` the server's default profile. `NotFound` when there is no
    /// such profile.
    pub async fn set_default_profile(&self, id: &str) -> Result<(), Error> {
        let mut tx = self.db.begin().await?;
        let known = self
            .db
            .query("SELECT id FROM quality_profiles WHERE id = ?")
            .bind(id)
            .fetch_optional_tx(&mut tx)
            .await?;
        if known.is_none() {
            return Err(Error::NotFound);
        }
        self.db
            .query(
                "INSERT INTO acquisition_defaults (id, profile_id) VALUES (1, ?) \
                 ON CONFLICT (id) DO UPDATE SET profile_id = excluded.profile_id",
            )
            .bind(id)
            .execute_tx(&mut tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// What uses the profile `id`. `NotFound` when there is no such profile.
    pub async fn profile_usage(&self, id: &str) -> Result<ProfileUsage, Error> {
        let mut tx = self.db.begin().await?;
        let usage = self.usage_tx(&mut tx, id).await?;
        tx.commit().await?;
        Ok(usage)
    }

    async fn usage_tx(&self, tx: &mut db::Tx, id: &str) -> Result<ProfileUsage, Error> {
        let row = self
            .db
            .query(
                "SELECT \
                 (SELECT COUNT(*) FROM quality_profiles WHERE id = ?) AS known, \
                 (SELECT COUNT(*) FROM quality_profiles WHERE id <> ?) AS others, \
                 (SELECT COUNT(*) FROM acquisition_defaults WHERE profile_id = ?) AS server_default, \
                 (SELECT COUNT(*) FROM library_profiles WHERE profile_id = ?) AS libraries, \
                 (SELECT COUNT(*) FROM movies WHERE profile_id = ?) AS movies, \
                 (SELECT COUNT(*) FROM series WHERE profile_id = ?) AS series, \
                 (SELECT COUNT(*) FROM requests WHERE profile_id = ?) AS requests",
            )
            .bind(id)
            .bind(id)
            .bind(id)
            .bind(id)
            .bind(id)
            .bind(id)
            .bind(id)
            .fetch_one_tx(tx)
            .await?;
        let count = |c: &str| -> Result<i64, Error> { Ok(row.get::<i64>(c)?) };
        if count("known")? == 0 {
            return Err(Error::NotFound);
        }
        Ok(ProfileUsage {
            // The last profile may go: there is then no default to keep.
            server_default: count("server_default")? > 0 && count("others")? > 0,
            libraries: count("libraries")?,
            movies: count("movies")?,
            series: count("series")?,
            requests: count("requests")?,
        })
    }

    /// Deletes the profile `id`. While something uses it (see
    /// [`ProfileUsage`]) the delete needs `replacement`: every title,
    /// request, library default and the server default that name `id` then
    /// name `replacement`, in the same transaction. `InUse` without one,
    /// `BadReplacement` when `replacement` is `id` or does not exist.
    pub async fn delete_profile(&self, id: &str, replacement: Option<&str>) -> Result<(), Error> {
        let mut tx = self.db.begin().await?;
        let usage = self.usage_tx(&mut tx, id).await?;
        match replacement {
            Some(to) => {
                if to == id {
                    return Err(Error::BadReplacement);
                }
                let known = self
                    .db
                    .query("SELECT id FROM quality_profiles WHERE id = ?")
                    .bind(to)
                    .fetch_optional_tx(&mut tx)
                    .await?;
                if known.is_none() {
                    return Err(Error::BadReplacement);
                }
                for sql in [
                    "UPDATE acquisition_defaults SET profile_id = ? WHERE profile_id = ?",
                    "UPDATE library_profiles SET profile_id = ? WHERE profile_id = ?",
                    "UPDATE movies SET profile_id = ? WHERE profile_id = ?",
                    "UPDATE series SET profile_id = ? WHERE profile_id = ?",
                    "UPDATE requests SET profile_id = ? WHERE profile_id = ?",
                ] {
                    self.db
                        .query(sql)
                        .bind(to)
                        .bind(id)
                        .execute_tx(&mut tx)
                        .await?;
                }
            }
            None if !usage.is_unused() => return Err(Error::InUse(usage)),
            None => {
                // The last profile: the server is left with no default.
                self.db
                    .query("UPDATE acquisition_defaults SET profile_id = NULL WHERE profile_id = ?")
                    .bind(id)
                    .execute_tx(&mut tx)
                    .await?;
            }
        }
        self.db
            .query("DELETE FROM quality_profiles WHERE id = ?")
            .bind(id)
            .execute_tx(&mut tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn corrupt(id: &str) -> impl Fn(serde_json::Error) -> Error + '_ {
    |e| Error::Corrupt {
        id: id.to_string(),
        message: e.to_string(),
    }
}

fn scan(row: &Row) -> Result<StoredProfile, Error> {
    let id: String = row.get("id")?;
    let body: String = row.get("body")?;
    let origin: Option<String> = row.get("origin")?;
    Ok(StoredProfile {
        profile: serde_json::from_str(&body).map_err(corrupt(&id))?,
        origin: Origin::read(origin.as_deref()).map_err(corrupt(&id))?,
        id,
        created_at: Timestamp(row.get("created_at")?),
        updated_at: Timestamp(row.get("updated_at")?),
    })
}

pub(super) fn scan_format(row: &FormatRow) -> Result<StoredFormat, Error> {
    Ok(StoredFormat {
        id: row.id.clone(),
        format: serde_json::from_str(&row.body).map_err(corrupt(&row.id))?,
        origin: Origin::read(row.origin.as_deref()).map_err(corrupt(&row.id))?,
        created_at: Timestamp(row.created_at),
        updated_at: Timestamp(row.updated_at),
    })
}
