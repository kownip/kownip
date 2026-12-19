//! The stored delay profiles (`delay_profiles`): which protocols a title may
//! use, which one ranks first, and how long a found release waits. The rule
//! itself is pure and lives in [`moss_release::delay`]; [`super::holds`] keeps
//! the releases that wait.
//!
//! Today there is one profile, [`DEFAULT_ID`]. The store already reads an
//! ordered list and picks by tags, so more profiles need only routes.

use moss_platform::db::{self, Db, Row};
use moss_release::{DelayProfile, Protocol};

use super::grab::{protocol_key, protocol_of};

/// The profile for every title no other profile's tags match. It has no tags,
/// is always last and cannot be deleted.
pub const DEFAULT_ID: &str = "default";

/// The longest delay: 30 days.
pub const MAX_DELAY_MINUTES: u32 = 30 * 24 * 60;

/// A stored delay profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDelay {
    /// The id.
    pub id: String,
    /// The profile.
    pub profile: DelayProfile,
    /// The titles it is for: those that share a tag. Empty for the default.
    pub tags: Vec<String>,
    /// Its place in the list: a lower one is asked first, the default last.
    pub order: i64,
}

/// Keeps delay profiles.
#[derive(Clone)]
pub struct DelayStore {
    db: Db,
}

const COLUMNS: &str = "id, position, enable_usenet, enable_torrent, preferred_protocol, \
     usenet_delay, torrent_delay, bypass_if_highest_quality, bypass_if_above_score, \
     minimum_score, tags";

fn scan(row: &Row) -> Result<StoredDelay, db::Error> {
    let number = |column: &str| -> Result<i64, db::Error> { row.get(column) };
    let preferred: Option<String> = row.get("preferred_protocol")?;
    let tags: String = row.get("tags")?;
    Ok(StoredDelay {
        id: row.get("id")?,
        order: number("position")?,
        tags: super::grab::json_column("delay_profiles.tags", &tags)?,
        profile: DelayProfile {
            enable_usenet: row.get("enable_usenet")?,
            enable_torrent: row.get("enable_torrent")?,
            preferred_protocol: preferred.as_deref().map(protocol_of),
            usenet_delay: u32::try_from(number("usenet_delay")?).unwrap_or_default(),
            torrent_delay: u32::try_from(number("torrent_delay")?).unwrap_or_default(),
            bypass_if_highest_quality: row.get("bypass_if_highest_quality")?,
            bypass_if_above_score: row.get("bypass_if_above_score")?,
            minimum_score: i32::try_from(number("minimum_score")?).unwrap_or_default(),
        },
    })
}

impl DelayStore {
    /// A store over `db`.
    pub fn new(db: Db) -> DelayStore {
        DelayStore { db }
    }

    /// Every profile in order, the default last.
    pub async fn list(&self) -> Result<Vec<StoredDelay>, db::Error> {
        let sql = format!(
            "SELECT {COLUMNS} FROM delay_profiles \
             ORDER BY CASE WHEN id = ? THEN 1 ELSE 0 END, position, id"
        );
        self.db
            .query(&sql)
            .bind(DEFAULT_ID)
            .fetch_all(&self.db)
            .await?
            .iter()
            .map(scan)
            .collect()
    }

    /// The profile of a title with `tags`: the first that shares one, else the
    /// default.
    pub async fn for_tags(&self, tags: &[String]) -> Result<DelayProfile, db::Error> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .find(|p| p.id == DEFAULT_ID || p.tags.iter().any(|t| tags.contains(t)))
            .map(|p| p.profile)
            .unwrap_or_default())
    }

    /// Replaces the rules of profile `id` (its tags and place stay). `None`
    /// when no profile has the id.
    pub async fn put(&self, id: &str, p: &DelayProfile) -> Result<Option<StoredDelay>, db::Error> {
        let sql = format!(
            "UPDATE delay_profiles SET enable_usenet = ?, enable_torrent = ?, \
             preferred_protocol = ?, usenet_delay = ?, torrent_delay = ?, \
             bypass_if_highest_quality = ?, bypass_if_above_score = ?, minimum_score = ? \
             WHERE id = ? RETURNING {COLUMNS}"
        );
        self.db
            .query(&sql)
            .bind(p.enable_usenet)
            .bind(p.enable_torrent)
            .bind(
                p.preferred_protocol
                    .map(|p: Protocol| protocol_key(p).to_string()),
            )
            .bind(i64::from(p.usenet_delay))
            .bind(i64::from(p.torrent_delay))
            .bind(p.bypass_if_highest_quality)
            .bind(p.bypass_if_above_score)
            .bind(i64::from(p.minimum_score))
            .bind(id)
            .fetch_optional(&self.db)
            .await?
            .as_ref()
            .map(scan)
            .transpose()
    }
}
