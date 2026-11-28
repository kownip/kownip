//! Requests: someone asks for a film or for episodes; moss searches, grabs
//! the best release, follows it and imports it.
//!
//! Life of a request:
//! - `pending`: asked by a user who is not an administrator; waits for one.
//! - `wanted`: approved (an administrator's own request starts here). A
//!   search runs at once, and the sweep repeats it every
//!   [`RESEARCH_AFTER`] while nothing was grabbed.
//! - `grabbed`: a release went to a client (`grab_id`).
//! - `available`: the download was imported.
//! - `declined`, `cancelled`: closed.
//!
//! A failed download sends the request back to `wanted` and searches again
//! (the failed release is on the blocklist by then).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use serde::{Deserialize, Serialize};

use super::grab::Grabber;
use super::import::{Libraries, LibraryInfo, Target, TargetEpisode};
use super::poll::GrabEvents;
use super::search::{SearchInput, Searcher};
use crate::admin::quality::store::Store as QualityStore;
use crate::indexer::Query;
use crate::platform::db::{self, Db, Row};
use crate::timestamp::Timestamp;

/// How long a wanted request waits before the sweep searches it again.
pub const RESEARCH_AFTER: Duration = Duration::from_secs(6 * 3600);

/// How often the sweep looks for wanted requests.
pub const SWEEP_EVERY: Duration = Duration::from_secs(15 * 60);

/// Request states.
pub mod state {
    /// Waits for an administrator.
    pub const PENDING: &str = "pending";
    /// Approved; searching.
    pub const WANTED: &str = "wanted";
    /// A download is open.
    pub const GRABBED: &str = "grabbed";
    /// Imported.
    pub const AVAILABLE: &str = "available";
    /// Declined by an administrator.
    pub const DECLINED: &str = "declined";
    /// Cancelled by the requester or an administrator.
    pub const CANCELLED: &str = "cancelled";
}

/// The `monitor` values of a series request. Each picks episodes with the
/// rule of the series preset of the same name (`first` is `first_season`,
/// `latest` is `last_season`), inside the seasons the request names.
pub const MONITOR_VALUES: &[&str] = &[
    "all", "future", "missing", "existing", "first", "latest", "none",
];
/// The `monitor_new_seasons`, `series_type` and `minimum_availability`
/// values: those of the title settings.
pub use crate::admin::titles::store::{MINIMUM_AVAILABILITY, MONITOR_NEW_SEASONS, SERIES_TYPES};

/// The options a request carries besides what it asks for, kept as JSON in
/// `requests.options`. A field left `None` takes the default (see
/// [`Requests::options`]). The catalog reads the title settings from the
/// same JSON (`catalog::monitoring::RequestSettings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TitleOptions {
    /// The download client the grab goes to; `None` picks by the tag rule
    /// and priority.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Tags added to the title (normalized).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// The title folder under the library root; `None` takes the naming
    /// engine's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// One of [`MONITOR_VALUES`] (series).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<String>,
    /// One of [`MONITOR_NEW_SEASONS`] (series).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_new_seasons: Option<String>,
    /// One of [`SERIES_TYPES`] (series).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_type: Option<String>,
    /// One of [`MINIMUM_AVAILABILITY`] (film).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum_availability: Option<String>,
    /// Whether to search when the request is made or approved; when false
    /// the sweep searches it after [`RESEARCH_AFTER`].
    pub search: bool,
    /// Whether the catalog wrote the title settings (set by the catalog).
    pub applied: bool,
}

impl Default for TitleOptions {
    fn default() -> TitleOptions {
        TitleOptions {
            client_id: None,
            tags: Vec::new(),
            folder: None,
            monitor: None,
            monitor_new_seasons: None,
            series_type: None,
            minimum_availability: None,
            search: true,
            applied: false,
        }
    }
}

/// One season of a series, from its stored guide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SeasonFacts {
    /// The season number (0 is specials).
    pub number: u32,
    /// Its name, when the guide has one.
    pub name: String,
    /// How many episodes the guide lists.
    pub episode_count: u32,
    /// When it first aired (`YYYY-MM-DD`), when known.
    pub air_date: Option<String>,
}

/// A title as a request needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct TitleFacts {
    /// `movie` or `series`.
    pub kind: String,
    /// The title.
    pub title: String,
    /// The year.
    pub year: Option<u16>,
    /// The TMDB id.
    pub tmdb_id: Option<u32>,
    /// The runtime of the film or of one episode, in minutes.
    pub runtime_minutes: Option<f64>,
    /// The IMDb id (`tt0133093`), when known.
    pub imdb_id: Option<String>,
    /// The TVDB id (shows), when known.
    pub tvdb_id: Option<u32>,
    /// Whether the row holds the provider's full details (false for a title
    /// only seen in a search).
    pub detailed: bool,
    /// A Japanese animation: the original language is Japanese and the
    /// genres include Animation.
    pub anime: bool,
}

impl TitleFacts {
    /// The `series_type` a request gets when it names none.
    pub fn default_series_type(&self) -> &'static str {
        if self.anime {
            "anime"
        } else {
            "standard"
        }
    }

    /// Whether the provider's details should be fetched before a search:
    /// the row is a search hit, or it lacks the id indexers search by (the
    /// IMDb id of a film, the TVDB id of a series).
    pub fn needs_details(&self) -> bool {
        !self.detailed
            || match self.kind.as_str() {
                crate::catalog::TITLE_MOVIE => self.imdb_id.is_none(),
                crate::catalog::TITLE_SERIES => self.tvdb_id.is_none(),
                _ => false,
            }
    }
}

/// Where titles come from.
#[async_trait]
pub trait Titles: Send + Sync {
    /// The title `id`, `None` when there is none.
    async fn title(&self, id: &str) -> Result<Option<TitleFacts>, String>;
    /// Marks the title as wanted, so the metadata sweep keeps it.
    async fn set_wanted(&self, id: &str, wanted: bool) -> Result<(), String>;
    /// Monitors what an approved request asks for when its title is in the
    /// request's library (see `catalog::Store::monitor_wanted`).
    /// A title not in the library yet is left alone.
    async fn monitor(&self, _r: &RequestRecord) -> Result<(), String> {
        Ok(())
    }
    /// The seasons of the series `id` from its stored guide; empty when no
    /// guide is stored.
    async fn seasons(&self, _id: &str) -> Result<Vec<SeasonFacts>, String> {
        Ok(Vec::new())
    }
    /// The folder (relative to the library root) the title `metadata_id`
    /// has in `library_id`, when it is there with files.
    async fn library_folder(
        &self,
        _metadata_id: &str,
        _library_id: &str,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
}

#[async_trait]
impl Titles for crate::catalog::Store {
    async fn title(&self, id: &str) -> Result<Option<TitleFacts>, String> {
        let t = match self.get_title_metadata(id).await {
            Ok(t) => t,
            Err(crate::catalog::Error::NotFound) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let owner = if t.kind == crate::catalog::TITLE_MOVIE {
            crate::catalog::OWNER_MOVIE
        } else {
            crate::catalog::OWNER_SERIES
        };
        // The ids the metadata refresh kept for the guide row (none for a
        // title only seen in a search).
        let ids = self.external_ids(owner, id).await.unwrap_or_default();
        Ok(Some(TitleFacts {
            imdb_id: ids.get("imdb").filter(|v| v.starts_with("tt")).cloned(),
            tvdb_id: ids.get("tvdb").and_then(|v| v.parse().ok()),
            kind: t.kind.clone(),
            title: t.title.clone(),
            year: u16::try_from(t.year).ok().filter(|y| *y > 0),
            tmdb_id: (t.provider == "tmdb")
                .then(|| t.provider_id.parse().ok())
                .flatten(),
            runtime_minutes: (t.runtime_s > 0).then(|| t.runtime_s as f64 / 60.0),
            detailed: t.detailed,
            anime: t.original_language == "ja" && t.genres.iter().any(|g| g == "Animation"),
        }))
    }

    async fn set_wanted(&self, id: &str, wanted: bool) -> Result<(), String> {
        self.set_title_wanted(id, wanted)
            .await
            .map_err(|e| e.to_string())
    }

    async fn monitor(&self, r: &RequestRecord) -> Result<(), String> {
        let options = serde_json::to_string(&r.options).expect("options are JSON");
        let wanted = crate::catalog::monitoring::Wanted {
            kind: r.kind.clone(),
            season: r.season.map(i64::from),
            episodes: r.episodes.iter().map(|n| i64::from(*n)).collect(),
            request_id: r.id.clone(),
            settings: crate::catalog::monitoring::RequestSettings::parse(Some(&options)),
        };
        self.monitor_wanted(&r.metadata_id, &r.library_id, &wanted)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    async fn seasons(&self, id: &str) -> Result<Vec<SeasonFacts>, String> {
        let rows = self
            .title_guide_seasons(id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(rows
            .into_iter()
            .filter_map(|(number, name, count, date)| {
                Some(SeasonFacts {
                    number: u32::try_from(number).ok()?,
                    name,
                    episode_count: u32::try_from(count).unwrap_or(0),
                    air_date: (!date.is_empty()).then(|| date.chars().take(10).collect()),
                })
            })
            .collect())
    }

    async fn library_folder(
        &self,
        metadata_id: &str,
        library_id: &str,
    ) -> Result<Option<String>, String> {
        for (table, series) in [("movies", false), ("series", true)] {
            let rows = self
                .db()
                .query(&format!(
                    "SELECT id FROM {table} WHERE metadata_id = ? AND library_id = ?"
                ))
                .bind(metadata_id)
                .bind(library_id)
                .fetch_all(self.db())
                .await
                .map_err(|e| e.to_string())?;
            for row in &rows {
                let id: String = row.get("id").map_err(|e| e.to_string())?;
                let files = self
                    .title_live_files(series, &id)
                    .await
                    .map_err(|e| e.to_string())?;
                let rels: Vec<String> = files.files.into_iter().map(|f| f.rel_path).collect();
                if let Some(folder) = crate::catalog::title_remove::title_folder(&rels, series) {
                    return Ok(Some(folder));
                }
            }
        }
        Ok(None)
    }
}

/// Fetches a title's full details from its metadata provider.
#[async_trait]
pub trait TitleDetails: Send + Sync {
    /// Fetches the details of the titles_metadata row `id` and stores them
    /// (a detailed row and its external ids), so [`Titles::title`] then
    /// returns the IMDb id, TVDB id and runtime the provider knows.
    async fn fetch_details(&self, id: &str) -> Result<(), String>;
    /// Fetches and stores the guide (seasons, episodes) of the series row
    /// `id`, so [`Titles::seasons`] then lists its seasons.
    async fn fetch_guide(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
}

#[async_trait]
impl TitleDetails for crate::metadata::Service {
    async fn fetch_details(&self, id: &str) -> Result<(), String> {
        self.fetch_title_details(id)
            .await
            .map_err(|e| e.to_string())
    }

    async fn fetch_guide(&self, id: &str) -> Result<(), String> {
        self.fetch_title_guide(id, &CancellationToken::new())
            .await
            .map_err(|e| e.to_string())
    }
}

/// A stored request.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestRecord {
    /// The id.
    pub id: String,
    /// Who asked.
    pub user_id: String,
    /// The titles_metadata row.
    pub metadata_id: String,
    /// `movie` or `episode`.
    pub kind: String,
    /// The library it goes into.
    pub library_id: String,
    /// The quality profile.
    pub profile_id: String,
    /// The season, for episodes.
    pub season: Option<u32>,
    /// The episode numbers; empty is the whole season.
    pub episodes: Vec<u32>,
    /// One of [`state`].
    pub state: String,
    /// Why it is in its state (no release found, declined because...).
    pub reason: Option<String>,
    /// The open or last grab.
    pub grab_id: Option<String>,
    /// The administrator who approved it.
    pub approved_by: Option<String>,
    /// When it was last searched.
    pub searched_at: Option<Timestamp>,
    /// When it was asked.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
    /// The options picked when it was made.
    pub options: TitleOptions,
}

impl RequestRecord {
    /// Whether the request is still open.
    pub fn is_open(&self) -> bool {
        matches!(
            self.state.as_str(),
            state::PENDING | state::WANTED | state::GRABBED
        )
    }
}

/// Keeps requests.
#[derive(Clone)]
pub struct RequestStore {
    db: Db,
}

impl RequestStore {
    /// The database (tests also set up rows beside it).
    pub fn db(&self) -> Db {
        self.db.clone()
    }
}

const COLUMNS: &str = "id, user_id, metadata_id, kind, library_id, profile_id, season, episodes, \
     state, reason, grab_id, approved_by, searched_at, created_at, updated_at, options";

fn scan(row: &Row) -> Result<RequestRecord, db::Error> {
    let season: Option<i64> = row.get("season")?;
    let episodes: Option<String> = row.get("episodes")?;
    let searched: Option<i64> = row.get("searched_at")?;
    Ok(RequestRecord {
        id: row.get("id")?,
        user_id: row.get("user_id")?,
        metadata_id: row.get("metadata_id")?,
        kind: row.get("kind")?,
        library_id: row.get("library_id")?,
        profile_id: row.get("profile_id")?,
        season: season.and_then(|s| u32::try_from(s).ok()),
        episodes: episodes
            .and_then(|e| serde_json::from_str(&e).ok())
            .unwrap_or_default(),
        state: row.get("state")?,
        reason: row.get("reason")?,
        grab_id: row.get("grab_id")?,
        approved_by: row.get("approved_by")?,
        searched_at: searched.map(Timestamp),
        created_at: Timestamp(row.get("created_at")?),
        updated_at: Timestamp(row.get("updated_at")?),
        options: row
            .get::<Option<String>>("options")?
            .filter(|o| !o.is_empty())
            .and_then(|o| serde_json::from_str(&o).ok())
            .unwrap_or_default(),
    })
}

impl RequestStore {
    /// A store over `db`.
    pub fn new(db: Db) -> RequestStore {
        RequestStore { db }
    }

    /// Records a request.
    pub async fn insert(&self, r: &RequestRecord) -> Result<(), db::Error> {
        let sql = format!(
            "INSERT INTO requests ({COLUMNS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        );
        self.db
            .query(&sql)
            .bind(r.id.as_str())
            .bind(r.user_id.as_str())
            .bind(r.metadata_id.as_str())
            .bind(r.kind.as_str())
            .bind(r.library_id.as_str())
            .bind(r.profile_id.as_str())
            .bind(r.season.map(i64::from))
            .bind(
                (!r.episodes.is_empty())
                    .then(|| serde_json::to_string(&r.episodes).expect("numbers are JSON")),
            )
            .bind(r.state.as_str())
            .bind(r.reason.clone())
            .bind(r.grab_id.clone())
            .bind(r.approved_by.clone())
            .bind(r.searched_at.map(|t| t.0))
            .bind(r.created_at.0)
            .bind(r.updated_at.0)
            .bind(serde_json::to_string(&r.options).expect("options are JSON"))
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// One request.
    pub async fn get(&self, id: &str) -> Result<Option<RequestRecord>, db::Error> {
        let sql = format!("SELECT {COLUMNS} FROM requests WHERE id = ?");
        let row = self
            .db
            .query(&sql)
            .bind(id)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(scan).transpose()
    }

    /// The requests of `user_id` (every request when `None`), newest first.
    pub async fn list(&self, user_id: Option<&str>) -> Result<Vec<RequestRecord>, db::Error> {
        let rows = match user_id {
            Some(user) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM requests WHERE user_id = ? ORDER BY created_at DESC, id"
                );
                self.db.query(&sql).bind(user).fetch_all(&self.db).await?
            }
            None => {
                let sql = format!("SELECT {COLUMNS} FROM requests ORDER BY created_at DESC, id");
                self.db.query(&sql).fetch_all(&self.db).await?
            }
        };
        rows.iter().map(scan).collect()
    }

    /// The open requests (pending, wanted, grabbed) for the title
    /// `metadata_id`, oldest first.
    pub async fn open_for_title(&self, metadata_id: &str) -> Result<Vec<RequestRecord>, db::Error> {
        let sql = format!(
            "SELECT {COLUMNS} FROM requests WHERE metadata_id = ? \
             AND state IN ('pending', 'wanted', 'grabbed') ORDER BY created_at, id"
        );
        let rows = self
            .db
            .query(&sql)
            .bind(metadata_id)
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan).collect()
    }

    /// The grabs that open requests point to.
    pub async fn open_grab_ids(&self) -> Result<std::collections::HashSet<String>, db::Error> {
        let rows = self
            .db
            .query(
                "SELECT grab_id FROM requests WHERE grab_id IS NOT NULL \
                 AND state IN ('pending', 'wanted', 'grabbed')",
            )
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(|row| row.get("grab_id")).collect()
    }

    /// The name shown for each user who made a request: the display name,
    /// else the user name.
    pub async fn user_names(&self) -> Result<std::collections::HashMap<String, String>, db::Error> {
        let rows = self
            .db
            .query(
                "SELECT id, username, display_name FROM users \
                 WHERE id IN (SELECT DISTINCT user_id FROM requests)",
            )
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                let display: String = row.get("display_name")?;
                let name = if display.trim().is_empty() {
                    row.get("username")?
                } else {
                    display
                };
                Ok((row.get("id")?, name))
            })
            .collect()
    }

    /// The open request that follows `grab_id`, if any.
    pub async fn by_grab(&self, grab_id: &str) -> Result<Option<RequestRecord>, db::Error> {
        let sql = format!("SELECT {COLUMNS} FROM requests WHERE grab_id = ? AND state = ?");
        let row = self
            .db
            .query(&sql)
            .bind(grab_id)
            .bind(state::GRABBED)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(scan).transpose()
    }

    /// Wanted requests not searched since `before`, oldest first.
    pub async fn due(&self, before: Timestamp) -> Result<Vec<RequestRecord>, db::Error> {
        let sql = format!(
            "SELECT {COLUMNS} FROM requests WHERE state = ? \
             AND (searched_at IS NULL OR searched_at < ?) ORDER BY created_at, id"
        );
        let rows = self
            .db
            .query(&sql)
            .bind(state::WANTED)
            .bind(before.0)
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan).collect()
    }

    /// Whether another open request wants `metadata_id`.
    pub async fn others_open(&self, metadata_id: &str, except: &str) -> Result<bool, db::Error> {
        let row = self
            .db
            .query(
                "SELECT COUNT(*) AS n FROM requests WHERE metadata_id = ? AND id <> ? \
                 AND state IN (?, ?, ?)",
            )
            .bind(metadata_id)
            .bind(except)
            .bind(state::PENDING)
            .bind(state::WANTED)
            .bind(state::GRABBED)
            .fetch_optional(&self.db)
            .await?;
        let n: i64 = match row {
            Some(row) => row.get("n")?,
            None => 0,
        };
        Ok(n > 0)
    }

    /// Updates the state, reason, grab, approver and search time.
    pub async fn save(&self, r: &RequestRecord) -> Result<(), db::Error> {
        self.db
            .query(
                "UPDATE requests SET state = ?, reason = ?, grab_id = ?, approved_by = ?, \
                 searched_at = ?, updated_at = ? WHERE id = ?",
            )
            .bind(r.state.as_str())
            .bind(r.reason.clone())
            .bind(r.grab_id.clone())
            .bind(r.approved_by.clone())
            .bind(r.searched_at.map(|t| t.0))
            .bind(r.updated_at.0)
            .bind(r.id.as_str())
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

/// What someone asks for.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewRequest {
    /// The titles_metadata row of a film or a series.
    pub metadata_id: String,
    /// The library it goes into; empty takes the default library of the
    /// title's kind (the first by name the caller may see).
    pub library_id: String,
    /// The quality profile; `None` takes the library's default profile,
    /// else the first by name.
    pub profile_id: Option<String>,
    /// One season (series only), with `episodes`.
    pub season: Option<u32>,
    /// Episode numbers of `season`; empty asks for the whole season.
    pub episodes: Vec<u32>,
    /// Several whole seasons (series only); one request is made per season.
    /// With neither `season` nor `seasons`, every season but the specials.
    pub seasons: Vec<u32>,
    /// The other options; their defaults when left out.
    pub options: TitleOptions,
}

/// Who acts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// The user id.
    pub id: String,
    /// Whether the user is an administrator.
    pub is_admin: bool,
}

/// A request that cannot be made or changed.
#[derive(Debug, Error, PartialEq)]
pub enum RequestError {
    /// No such title.
    #[error("request: no such title")]
    NoTitle,
    /// No such library.
    #[error("request: no such library")]
    NoLibrary,
    /// No such quality profile, or none exists.
    #[error("request: no quality profile")]
    NoProfile,
    /// The title does not fit the library or the fields (a season for a
    /// film, a film for a show library).
    #[error("request: {0}")]
    Mismatch(String),
    /// No such request, or not the caller's.
    #[error("request: not found")]
    NotFound,
    /// The request is not in a state that allows this.
    #[error("request: it is {0}")]
    WrongState(String),
    /// A field that breaks a rule: the field and why.
    #[error("request: {1}")]
    Invalid(&'static str, String),
    /// The picked folder already holds files that are not the title's: the
    /// folder.
    #[error("request: the folder {0:?} is taken")]
    FolderTaken(String),
    /// A store failed.
    #[error("request: {0}")]
    Store(String),
}

/// What a caller may pick when requesting a title, with the defaults: the
/// `GET /api/v1/requests/options` answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RequestOptions {
    /// The titles_metadata row.
    pub metadata_id: String,
    /// `movie` or `series`.
    pub kind: String,
    /// Whether the caller may pick the options beyond the library and the
    /// seasons (`request_advanced`). Without it the lists below are empty.
    pub advanced: bool,
    /// The libraries of the title's kind the caller may see, by name.
    pub libraries: Vec<LibraryChoice>,
    /// The quality profiles, by name.
    pub profiles: Vec<NamedChoice>,
    /// The enabled download clients the title's tags allow, by priority
    /// then name. `default` marks the one an unpinned grab picks for each
    /// protocol.
    pub clients: Vec<ClientChoice>,
    /// Every tag in use on a title, an indexer or a client, sorted.
    pub tags: Vec<String>,
    /// The seasons of a series (empty for a film).
    pub seasons: Vec<SeasonFacts>,
    /// The values a request that leaves a field out gets.
    pub defaults: OptionDefaults,
}

/// A library a request may go into.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryChoice {
    /// The library id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// The profile a request into it gets by default.
    pub profile_id: Option<String>,
    /// Whether it is the default library.
    pub default: bool,
}

/// A quality profile.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NamedChoice {
    /// The id.
    pub id: String,
    /// The name.
    pub name: String,
    /// Whether it is the default (of the default library).
    pub default: bool,
}

/// A download client a request may pin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClientChoice {
    /// The id.
    pub id: String,
    /// The name.
    pub name: String,
    /// `usenet` or `torrent`.
    pub protocol: String,
    /// Whether an unpinned grab of this protocol picks it.
    pub default: bool,
}

/// The defaults of a request.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionDefaults {
    /// The default library; `None` when the caller may see none of the kind.
    pub library_id: Option<String>,
    /// The default library's profile.
    pub profile_id: Option<String>,
    /// Always `None`: the client is picked per release by the tag rule and
    /// priority (`clients[].default`).
    pub client_id: Option<String>,
    /// No tags are added.
    pub tags: Vec<String>,
    /// `None`: the naming engine's folder.
    pub folder: Option<String>,
    /// Search when the request is made.
    pub search: bool,
    /// Series: `all`.
    pub monitor: Option<String>,
    /// Series: `all`.
    pub monitor_new_seasons: Option<String>,
    /// Series: `standard`.
    pub series_type: Option<String>,
    /// Film: `released`.
    pub minimum_availability: Option<String>,
    /// Series: every season but the specials.
    pub seasons: Vec<u32>,
}

/// The profile of a request or title that names none: the library's
/// default (`defaults`), else the first quality profile by name. `None`
/// when there is no profile at all.
pub(crate) async fn default_profile_id(
    quality: &QualityStore,
    defaults: Option<&crate::admin::acquisition::store::Store>,
    library_id: &str,
) -> Result<Option<String>, String> {
    if let Some(store) = defaults {
        if let Some(id) = store
            .library_profile(library_id)
            .await
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(id));
        }
    }
    Ok(quality
        .list_profiles()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .map(|p| p.id))
}

fn store_err(e: impl std::fmt::Display) -> RequestError {
    RequestError::Store(e.to_string())
}

/// Runs requests.
pub struct Requests {
    store: RequestStore,
    /// Whether a user's request waits for an administrator.
    approval: std::sync::atomic::AtomicBool,
    titles: Arc<dyn Titles>,
    libraries: Arc<dyn Libraries>,
    quality: QualityStore,
    searcher: Searcher,
    grabber: Grabber,
    /// Libraries' default profiles.
    defaults: Option<crate::admin::acquisition::store::Store>,
    /// Fetches the details of a title only seen in a search.
    details: Option<Arc<dyn TitleDetails>>,
    /// The titles whose details were fetched, so each is fetched once.
    detailed: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Which libraries a user may see; `None` lets everyone see all.
    access: Option<Arc<dyn crate::platform::identity::Access>>,
}

impl Requests {
    /// A request service.
    pub fn new(
        store: RequestStore,
        titles: Arc<dyn Titles>,
        libraries: Arc<dyn Libraries>,
        quality: QualityStore,
        searcher: Searcher,
        grabber: Grabber,
    ) -> Requests {
        Requests {
            store,
            approval: std::sync::atomic::AtomicBool::new(true),
            titles,
            libraries,
            quality,
            searcher,
            grabber,
            defaults: None,
            details: None,
            detailed: std::sync::Mutex::new(std::collections::HashSet::new()),
            access: None,
        }
    }

    /// Limits the libraries a user who is not an administrator may request
    /// into to those `access` lets them see.
    pub fn with_access(mut self, access: Arc<dyn crate::platform::identity::Access>) -> Requests {
        self.access = Some(access);
        self
    }

    /// The grabber (its client store).
    pub fn grabber(&self) -> &Grabber {
        &self.grabber
    }

    /// Fetches a title's details from `details` before its first search
    /// when the row lacks them.
    pub fn with_title_details(mut self, details: Arc<dyn TitleDetails>) -> Requests {
        self.details = Some(details);
        self
    }

    /// Reads libraries' default profiles from `store`.
    pub fn with_library_defaults(
        mut self,
        store: crate::admin::acquisition::store::Store,
    ) -> Requests {
        self.defaults = Some(store);
        self
    }

    /// The service over one database and the catalog, with the real
    /// indexer and client HTTP clients.
    pub fn from_db(db: Db, catalog: Arc<crate::catalog::Store>) -> Requests {
        let clients = crate::admin::acquisition::store::Store::new(db.clone());
        let quality = QualityStore::new(db.clone());
        Requests::new(
            RequestStore::new(db.clone()),
            Arc::clone(&catalog) as Arc<dyn Titles>,
            catalog as Arc<dyn Libraries>,
            quality.clone(),
            Searcher::new(
                clients.clone(),
                quality,
                crate::indexer::client::http_client(),
            ),
            Grabber::new(clients.clone(), super::grab::GrabStore::new(db)),
        )
        .with_library_defaults(clients)
    }

    /// Sets whether a user's request waits for an administrator
    /// (`KOWNIP_ACQUISITION_REQUIRE_APPROVAL`).
    pub fn set_approval(&self, on: bool) {
        self.approval
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    fn approval(&self) -> bool {
        self.approval.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The store, for the routes.
    pub fn store(&self) -> &RequestStore {
        &self.store
    }

    /// The facts of the title `metadata_id`; `None` when there is none.
    pub async fn title_facts(&self, metadata_id: &str) -> Result<Option<TitleFacts>, String> {
        self.titles.title(metadata_id).await
    }

    /// The title and year of each of `metadata_ids` that still exists. A
    /// title that cannot be read is left out.
    pub async fn title_names(
        &self,
        metadata_ids: &[&str],
    ) -> std::collections::HashMap<String, (String, Option<u16>)> {
        let mut out = std::collections::HashMap::new();
        for id in metadata_ids {
            if out.contains_key(*id) {
                continue;
            }
            if let Ok(Some(t)) = self.titles.title(id).await {
                out.insert(id.to_string(), (t.title, t.year));
            }
        }
        out
    }

    /// Makes a request; see [`Self::create_all`]. Returns the first record
    /// (the lowest season).
    pub async fn create(
        &self,
        actor: &Actor,
        new: NewRequest,
    ) -> Result<RequestRecord, RequestError> {
        let mut all = self.create_all(actor, new).await?;
        Ok(all.remove(0))
    }

    /// Whether a library of `library_kind` takes a title of `title_kind`.
    fn fits(title_kind: &str, library_kind: &str) -> bool {
        if title_kind == crate::catalog::TITLE_MOVIE {
            library_kind == "movies"
        } else {
            library_kind != "movies"
        }
    }

    /// The ids of the libraries `actor` may see; `None` is every library
    /// (an administrator, or no access rules).
    async fn visible(
        &self,
        actor: &Actor,
    ) -> Result<Option<std::collections::HashSet<String>>, RequestError> {
        match &self.access {
            Some(access) if !actor.is_admin => Ok(Some(
                access
                    .libraries(&actor.id)
                    .await
                    .map_err(store_err)?
                    .into_iter()
                    .collect(),
            )),
            _ => Ok(None),
        }
    }

    /// The libraries of a title of `title_kind` that `actor` may see, by
    /// name. The first is the default library.
    async fn libraries_for(
        &self,
        actor: &Actor,
        title_kind: &str,
    ) -> Result<Vec<LibraryInfo>, RequestError> {
        let visible = self.visible(actor).await?;
        let mut out: Vec<LibraryInfo> = self
            .libraries
            .libraries()
            .await
            .map_err(store_err)?
            .into_iter()
            .filter(|l| Self::fits(title_kind, &l.kind))
            .filter(|l| visible.as_ref().is_none_or(|v| v.contains(&l.id)))
            .collect();
        out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    /// The seasons of the series `metadata_id`: from its stored guide, else
    /// fetched from its provider once (a failure is logged).
    async fn known_seasons(&self, metadata_id: &str) -> Result<Vec<SeasonFacts>, RequestError> {
        let seasons = self.titles.seasons(metadata_id).await.map_err(store_err)?;
        if !seasons.is_empty() {
            return Ok(seasons);
        }
        let Some(details) = &self.details else {
            return Ok(seasons);
        };
        if let Err(e) = details.fetch_guide(metadata_id).await {
            tracing::warn!(title = %metadata_id, error = %e, "requests: cannot fetch the guide");
            return Ok(seasons);
        }
        self.titles.seasons(metadata_id).await.map_err(store_err)
    }

    /// A grab target naming the title in `library_id`, for its tags.
    fn tag_target(title: &TitleFacts, library_id: &str) -> serde_json::Value {
        serde_json::json!({
            "kind": if title.kind == crate::catalog::TITLE_MOVIE { "movie" } else { "episode" },
            "library_id": library_id,
            "tmdb_id": title.tmdb_id,
            "tvdb_id": title.tvdb_id,
            "imdb_id": title.imdb_id,
        })
    }

    /// Refuses `folder` under `root` when something is there that is not
    /// the title's own folder (`own`): a file, a link, or a folder with
    /// entries. An empty folder is free.
    async fn check_folder(root: &str, folder: &str, own: Option<&str>) -> Result<(), RequestError> {
        if own == Some(folder) {
            return Ok(());
        }
        let path = std::path::Path::new(root).join(folder);
        let taken = tokio::task::spawn_blocking(move || match std::fs::symlink_metadata(&path) {
            Err(_) => false,
            Ok(meta) if meta.is_dir() => std::fs::read_dir(&path)
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(true),
            Ok(_) => true,
        })
        .await
        .map_err(store_err)?;
        if taken {
            return Err(RequestError::FolderTaken(folder.to_string()));
        }
        Ok(())
    }

    /// Makes a request: one record per season asked for (one for a film).
    /// An empty library takes the default library of the title's kind; a
    /// series with neither `season` nor `seasons` asks for every season
    /// but the specials. A user who is not an administrator requests only
    /// into a library they may see. The options are checked (the folder is
    /// free, the pinned client exists, is enabled and the tags allow it)
    /// and kept on every record.
    ///
    /// An administrator's records start `wanted`: what they ask for is
    /// monitored and, unless `search` is false, searched before this
    /// returns. A user's wait as `pending` when approval is on.
    pub async fn create_all(
        &self,
        actor: &Actor,
        new: NewRequest,
    ) -> Result<Vec<RequestRecord>, RequestError> {
        let title = self
            .titles
            .title(&new.metadata_id)
            .await
            .map_err(store_err)?
            .ok_or(RequestError::NoTitle)?;
        let movie = match title.kind.as_str() {
            crate::catalog::TITLE_MOVIE => true,
            crate::catalog::TITLE_SERIES => false,
            _ => {
                return Err(RequestError::Mismatch(
                    "ask for a film or a series, not a season or an episode".into(),
                ))
            }
        };
        let library_id = if new.library_id.is_empty() {
            self.libraries_for(actor, &title.kind)
                .await?
                .into_iter()
                .next()
                .map(|l| l.id)
                .ok_or(RequestError::Invalid(
                    "library_id",
                    "no library of the title's kind is open to you".into(),
                ))?
        } else {
            if let Some(visible) = self.visible(actor).await? {
                if !visible.contains(&new.library_id) {
                    return Err(RequestError::NoLibrary);
                }
            }
            new.library_id.clone()
        };
        let library = self
            .libraries
            .library_root(&library_id)
            .await
            .map_err(store_err)?
            .ok_or(RequestError::NoLibrary)?;
        let mut options = new.options;
        if !movie && options.series_type.is_none() {
            options.series_type = Some(title.default_series_type().into());
        }
        let seasons: Vec<Option<u32>> = if movie {
            if library.kind != "movies" {
                return Err(RequestError::Mismatch(
                    "a film goes into a film library".into(),
                ));
            }
            if new.season.is_some() || !new.episodes.is_empty() || !new.seasons.is_empty() {
                return Err(RequestError::Mismatch("a film has no seasons".into()));
            }
            for (field, set) in [
                ("monitor", options.monitor.is_some()),
                ("monitor_new_seasons", options.monitor_new_seasons.is_some()),
                ("series_type", options.series_type.is_some()),
            ] {
                if set {
                    return Err(RequestError::Invalid(
                        field,
                        format!("a film has no {field}"),
                    ));
                }
            }
            vec![None]
        } else {
            if library.kind == "movies" {
                return Err(RequestError::Mismatch(
                    "a show goes into a show library".into(),
                ));
            }
            if options.minimum_availability.is_some() {
                return Err(RequestError::Invalid(
                    "minimum_availability",
                    "a show has no minimum_availability".into(),
                ));
            }
            match new.season {
                Some(season) => {
                    if !new.seasons.is_empty() {
                        return Err(RequestError::Invalid(
                            "seasons",
                            "name one season with season, or several with seasons, not both".into(),
                        ));
                    }
                    vec![Some(season)]
                }
                None => {
                    if !new.episodes.is_empty() {
                        return Err(RequestError::Invalid(
                            "season",
                            "episodes need their season".into(),
                        ));
                    }
                    let mut list = new.seasons.clone();
                    if list.is_empty() {
                        list = self
                            .known_seasons(&new.metadata_id)
                            .await?
                            .into_iter()
                            .map(|s| s.number)
                            .filter(|n| *n > 0)
                            .collect();
                    }
                    list.sort_unstable();
                    list.dedup();
                    if list.is_empty() {
                        return Err(RequestError::Invalid(
                            "seasons",
                            "no seasons are known for this show; name the seasons".into(),
                        ));
                    }
                    list.into_iter().map(Some).collect()
                }
            }
        };
        if let Some(folder) = &options.folder {
            let own = self
                .titles
                .library_folder(&new.metadata_id, &library_id)
                .await
                .map_err(store_err)?;
            Self::check_folder(&library.root_path, folder, own.as_deref()).await?;
        }
        if let Some(client) = &options.client_id {
            let mut tags =
                super::tags::of_target(&self.store.db(), &Self::tag_target(&title, &library_id))
                    .await
                    .map_err(store_err)?;
            tags.extend(options.tags.iter().cloned());
            tags.sort();
            tags.dedup();
            self.grabber
                .check_request_pin(client, &tags)
                .await
                .map_err(|why| RequestError::Invalid("client_id", why))?;
        }
        let profile_id = match &new.profile_id {
            Some(id) => self
                .quality
                .get_profile(id)
                .await
                .map(|p| p.id)
                .map_err(|_| RequestError::NoProfile)?,
            None => default_profile_id(&self.quality, self.defaults.as_ref(), &library_id)
                .await
                .map_err(RequestError::Store)?
                .ok_or(RequestError::NoProfile)?,
        };
        let mut episodes = new.episodes;
        episodes.sort_unstable();
        episodes.dedup();
        let now = Timestamp::now();
        let mut records = Vec::with_capacity(seasons.len());
        for season in seasons {
            let record = RequestRecord {
                id: crate::catalog::new_id(),
                user_id: actor.id.clone(),
                metadata_id: new.metadata_id.clone(),
                kind: if movie { "movie" } else { "episode" }.into(),
                library_id: library_id.clone(),
                profile_id: profile_id.clone(),
                season,
                episodes: episodes.clone(),
                state: if actor.is_admin || !self.approval() {
                    state::WANTED.into()
                } else {
                    state::PENDING.into()
                },
                reason: None,
                grab_id: None,
                approved_by: actor.is_admin.then(|| actor.id.clone()),
                // (A user's request with approval off has no approver.)
                searched_at: None,
                created_at: now,
                updated_at: now,
                options: options.clone(),
            };
            self.store.insert(&record).await.map_err(store_err)?;
            records.push(record);
        }
        if let Err(e) = self.titles.set_wanted(&new.metadata_id, true).await {
            tracing::warn!(title = %new.metadata_id, error = %e, "requests: cannot mark the title wanted");
        }
        let mut out = Vec::with_capacity(records.len());
        for record in records {
            if record.state != state::WANTED {
                out.push(record);
                continue;
            }
            self.monitor(&record).await;
            if record.options.search {
                out.push(self.run_search(record).await);
            } else {
                // The settings may have been applied: read the record again.
                out.push(self.get(&record.id).await.unwrap_or(record));
            }
        }
        Ok(out)
    }

    /// What `actor` may pick when requesting `metadata_id`, with the
    /// defaults. `advanced` (the `request_advanced` permission) adds the
    /// profiles, clients and tags; without it only the libraries and the
    /// seasons are listed.
    pub async fn options(
        &self,
        actor: &Actor,
        advanced: bool,
        metadata_id: &str,
    ) -> Result<RequestOptions, RequestError> {
        let title = self
            .titles
            .title(metadata_id)
            .await
            .map_err(store_err)?
            .ok_or(RequestError::NoTitle)?;
        let movie = match title.kind.as_str() {
            crate::catalog::TITLE_MOVIE => true,
            crate::catalog::TITLE_SERIES => false,
            _ => {
                return Err(RequestError::Mismatch(
                    "ask for a film or a series, not a season or an episode".into(),
                ))
            }
        };
        let mut libraries = Vec::new();
        for (i, l) in self
            .libraries_for(actor, &title.kind)
            .await?
            .into_iter()
            .enumerate()
        {
            let profile_id = default_profile_id(&self.quality, self.defaults.as_ref(), &l.id)
                .await
                .map_err(RequestError::Store)?;
            libraries.push(LibraryChoice {
                id: l.id,
                name: l.name,
                profile_id,
                default: i == 0,
            });
        }
        let default_library = libraries.first().map(|l| l.id.clone());
        let default_profile = libraries.first().and_then(|l| l.profile_id.clone());
        let seasons = if movie {
            Vec::new()
        } else {
            self.known_seasons(metadata_id).await?
        };
        let (mut profiles, mut clients, mut tags) = (Vec::new(), Vec::new(), Vec::new());
        if advanced {
            profiles = self
                .quality
                .list_profiles()
                .await
                .map_err(store_err)?
                .into_iter()
                .map(|p| NamedChoice {
                    default: default_profile.as_deref() == Some(p.id.as_str()),
                    id: p.id,
                    name: p.profile.name,
                })
                .collect();
            let title_tags = match &default_library {
                Some(library) => {
                    super::tags::of_target(&self.store.db(), &Self::tag_target(&title, library))
                        .await
                        .map_err(store_err)?
                }
                None => Vec::new(),
            };
            let mut seen = Vec::new();
            for c in self
                .grabber
                .eligible_clients(&title_tags)
                .await
                .map_err(store_err)?
            {
                let protocol = super::grab::protocol_key(c.settings.client_kind().protocol());
                let default = !seen.contains(&protocol);
                seen.push(protocol);
                clients.push(ClientChoice {
                    id: c.id,
                    name: c.settings.name,
                    protocol: protocol.to_string(),
                    default,
                });
            }
            tags = self.tags_in_use().await?;
        }
        Ok(RequestOptions {
            metadata_id: metadata_id.to_string(),
            kind: title.kind.clone(),
            advanced,
            libraries,
            profiles,
            clients,
            tags,
            defaults: OptionDefaults {
                library_id: default_library,
                profile_id: default_profile,
                client_id: None,
                tags: Vec::new(),
                folder: None,
                search: true,
                monitor: (!movie).then(|| "all".into()),
                monitor_new_seasons: (!movie).then(|| "all".into()),
                series_type: (!movie).then(|| title.default_series_type().into()),
                minimum_availability: movie.then(|| "released".into()),
                seasons: seasons
                    .iter()
                    .map(|s| s.number)
                    .filter(|n| *n > 0)
                    .collect(),
            },
            seasons,
        })
    }

    /// Every tag in use on a title, an indexer or a download client, sorted.
    async fn tags_in_use(&self) -> Result<Vec<String>, RequestError> {
        let db = self.store.db();
        let mut out: Vec<String> = Vec::new();
        for row in db
            .query("SELECT DISTINCT tag FROM title_tags")
            .fetch_all(&db)
            .await
            .map_err(store_err)?
        {
            out.push(row.get("tag").map_err(store_err)?);
        }
        let clients = self.grabber.client_store();
        for i in clients.list_indexers().await.map_err(store_err)? {
            out.extend(i.row.settings.tags);
        }
        for c in clients.list_clients().await.map_err(store_err)? {
            out.extend(c.settings.tags);
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Monitors what an approved request asks for (design: a request is a
    /// user asking for monitoring). A failure is logged; the request goes on.
    async fn monitor(&self, r: &RequestRecord) {
        if let Err(e) = self.titles.monitor(r).await {
            tracing::warn!(request = %r.id, error = %e, "requests: cannot monitor the title");
        }
    }

    async fn get(&self, id: &str) -> Result<RequestRecord, RequestError> {
        self.store
            .get(id)
            .await
            .map_err(store_err)?
            .ok_or(RequestError::NotFound)
    }

    /// One request; a user sees only their own.
    pub async fn get_for(&self, actor: &Actor, id: &str) -> Result<RequestRecord, RequestError> {
        let r = self.get(id).await?;
        if !actor.is_admin && r.user_id != actor.id {
            return Err(RequestError::NotFound);
        }
        Ok(r)
    }

    async fn close(
        &self,
        mut r: RequestRecord,
        new_state: &str,
        reason: Option<String>,
    ) -> Result<RequestRecord, RequestError> {
        r.state = new_state.into();
        r.reason = reason;
        r.updated_at = Timestamp::now();
        self.store.save(&r).await.map_err(store_err)?;
        let others = self
            .store
            .others_open(&r.metadata_id, &r.id)
            .await
            .map_err(store_err)?;
        if !others {
            if let Err(e) = self.titles.set_wanted(&r.metadata_id, false).await {
                tracing::warn!(request = %r.id, error = %e, "requests: cannot clear the wanted mark");
            }
        }
        Ok(r)
    }

    /// Approves a pending request and searches it.
    pub async fn approve(&self, admin: &Actor, id: &str) -> Result<RequestRecord, RequestError> {
        let mut r = self.get(id).await?;
        if r.state != state::PENDING {
            return Err(RequestError::WrongState(r.state));
        }
        r.state = state::WANTED.into();
        r.approved_by = Some(admin.id.clone());
        r.updated_at = Timestamp::now();
        self.store.save(&r).await.map_err(store_err)?;
        self.monitor(&r).await;
        if !r.options.search {
            return self.get(&r.id).await;
        }
        Ok(self.run_search(r).await)
    }

    /// Declines a pending request.
    pub async fn decline(
        &self,
        id: &str,
        reason: Option<String>,
    ) -> Result<RequestRecord, RequestError> {
        let r = self.get(id).await?;
        if r.state != state::PENDING {
            return Err(RequestError::WrongState(r.state));
        }
        self.close(r, state::DECLINED, reason).await
    }

    /// Cancels an open request (the requester's own, or any for an
    /// administrator). An open download is left in its client.
    pub async fn cancel(&self, actor: &Actor, id: &str) -> Result<RequestRecord, RequestError> {
        let r = self.get_for(actor, id).await?;
        if !r.is_open() {
            return Err(RequestError::WrongState(r.state));
        }
        self.close(r, state::CANCELLED, None).await
    }

    /// Searches a wanted request now.
    pub async fn search_now(&self, id: &str) -> Result<RequestRecord, RequestError> {
        let r = self.get(id).await?;
        if r.state != state::WANTED {
            return Err(RequestError::WrongState(r.state));
        }
        Ok(self.run_search(r).await)
    }

    /// Searches `r` and grabs the best accepted release. Failures are kept
    /// on the request as its reason; the request stays `wanted`.
    pub async fn run_search(&self, mut r: RequestRecord) -> RequestRecord {
        let now = Timestamp::now();
        r.searched_at = Some(now);
        r.updated_at = now;
        match self.search_and_grab(&r).await {
            Ok(grab_id) => {
                r.state = state::GRABBED.into();
                r.grab_id = Some(grab_id);
                r.reason = None;
            }
            Err(reason) => {
                r.state = state::WANTED.into();
                r.reason = Some(reason);
            }
        }
        if let Err(e) = self.store.save(&r).await {
            tracing::error!(request = %r.id, error = %e, "requests: cannot save the request");
        }
        r
    }

    /// Fetches the details of `title` (the row `metadata_id`) when it lacks
    /// them and they were not fetched before. Returns whether they were
    /// fetched. A provider failure is logged; the search goes on with what
    /// the row has.
    async fn ensure_details(&self, r: &RequestRecord, title: &TitleFacts) -> bool {
        let Some(details) = &self.details else {
            return false;
        };
        if !title.needs_details() || self.detailed.lock().unwrap().contains(&r.metadata_id) {
            return false;
        }
        match details.fetch_details(&r.metadata_id).await {
            Ok(()) => {
                self.detailed.lock().unwrap().insert(r.metadata_id.clone());
                true
            }
            Err(e) => {
                tracing::warn!(request = %r.id, title = %r.metadata_id, error = %e,
                    "requests: cannot fetch the title's details; searching with what is known");
                false
            }
        }
    }

    async fn search_and_grab(&self, r: &RequestRecord) -> Result<String, String> {
        let mut title = self
            .titles
            .title(&r.metadata_id)
            .await?
            .ok_or_else(|| "the title is gone".to_string())?;
        if self.ensure_details(r, &title).await {
            match self.titles.title(&r.metadata_id).await {
                Ok(Some(t)) => title = t,
                Ok(None) => return Err("the title is gone".into()),
                Err(e) => {
                    tracing::warn!(request = %r.id, error = %e, "requests: cannot read the title again");
                }
            }
        }
        let (query, target) = if r.kind == "movie" {
            (
                Query::Movie {
                    title: title.title.clone(),
                    year: title.year.map(i32::from),
                    imdb_id: title.imdb_id.clone(),
                    tmdb_id: title.tmdb_id,
                },
                Target::Movie {
                    library_id: r.library_id.clone(),
                    title: title.title.clone(),
                    year: title.year,
                    imdb_id: title.imdb_id.clone(),
                    tmdb_id: title.tmdb_id,
                    folder: r.options.folder.clone(),
                    tags: r.options.tags.clone(),
                    client_id: r.options.client_id.clone(),
                },
            )
        } else {
            let season = r.season.unwrap_or(1);
            (
                Query::Episode {
                    title: title.title.clone(),
                    tvdb_id: title.tvdb_id,
                    tmdb_id: title.tmdb_id,
                    imdb_id: title.imdb_id.clone(),
                    season: Some(season),
                    episode: (r.episodes.len() == 1).then(|| r.episodes[0]),
                    absolute: None,
                },
                Target::Episode {
                    library_id: r.library_id.clone(),
                    title: title.title.clone(),
                    year: title.year,
                    imdb_id: title.imdb_id.clone(),
                    tmdb_id: title.tmdb_id,
                    tvdb_id: title.tvdb_id,
                    season,
                    episodes: r
                        .episodes
                        .iter()
                        .map(|n| TargetEpisode {
                            number: *n,
                            title: String::new(),
                            absolute: None,
                        })
                        .collect(),
                    folder: r.options.folder.clone(),
                    tags: r.options.tags.clone(),
                    client_id: r.options.client_id.clone(),
                },
            )
        };
        let target = serde_json::to_value(&target).expect("a target is JSON");
        // The library title's tags limit the indexers (and, in the grab,
        // the clients); a title not in the library yet has none.
        let tags = super::tags::of_target(&self.store.db(), &target)
            .await
            .map_err(|e| e.to_string())?;
        let input = SearchInput {
            query,
            profile_id: r.profile_id.clone(),
            runtime_minutes: title.runtime_minutes,
            anime: false,
            interactive: false,
            blocklist: Vec::new(),
            refresh: false,
            held: None,
            tags: Some(tags),
        };
        let outcome = self
            .searcher
            .search(&input)
            .await
            .map_err(|e| e.to_string())?;
        if outcome.asked == 0 {
            return Err(
                "no indexer is enabled for automatic search and allowed by the title's tags".into(),
            );
        }
        if outcome.found.is_empty() {
            // No indexer answered at all: say why, from the first one.
            if outcome.failures.len() + outcome.skipped.len() >= outcome.asked {
                let why = match (outcome.failures.first(), outcome.skipped.first()) {
                    (Some(f), _) => f.error.to_string(),
                    (None, Some(s)) => s.reason.text().to_string(),
                    (None, None) => "no answer".to_string(),
                };
                return Err(format!("every indexer failed: {why}"));
            }
            return Err("no releases were found".into());
        }
        match super::titles::grab_best(&self.grabber, outcome.found.iter(), &target, false).await {
            Ok(Some(record)) => Ok(record.id),
            Ok(None) => Err("no release was accepted".into()),
            Err((e, _)) => Err(e.to_string()),
        }
    }

    /// Searches every wanted request not searched for [`RESEARCH_AFTER`].
    pub async fn sweep_once(&self) -> usize {
        let before = Timestamp::now().sub(crate::timestamp::Duration::from_std(RESEARCH_AFTER));
        let due = match self.store.due(before).await {
            Ok(due) => due,
            Err(e) => {
                tracing::error!(error = %e, "requests: cannot list wanted requests");
                return 0;
            }
        };
        // A request made with `search: false` waits one sweep period from
        // when it was made (or approved) before its first search.
        let due: Vec<RequestRecord> = due
            .into_iter()
            .filter(|r| r.options.search || r.searched_at.is_some() || r.updated_at < before)
            .collect();
        let n = due.len();
        for r in due {
            self.run_search(r).await;
        }
        n
    }

    /// Runs the sweep every [`SWEEP_EVERY`] until `cancel`.
    pub fn start_sweep(self: Arc<Self>, cancel: CancellationToken) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SWEEP_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tick.tick() => {}
                }
                self.sweep_once().await;
            }
        })
    }
}

#[async_trait]
impl GrabEvents for Requests {
    async fn imported(&self, grab_id: &str) {
        let Ok(Some(mut r)) = self.store.by_grab(grab_id).await else {
            return;
        };
        r.state = state::AVAILABLE.into();
        r.reason = None;
        r.updated_at = Timestamp::now();
        if let Err(e) = self.store.save(&r).await {
            tracing::error!(request = %r.id, error = %e, "requests: cannot save the request");
        }
    }

    async fn failed(&self, grab_id: &str, reason: &str, research: bool) {
        let Ok(Some(mut r)) = self.store.by_grab(grab_id).await else {
            return;
        };
        r.state = state::WANTED.into();
        r.reason = Some(format!("the download failed: {reason}"));
        r.updated_at = Timestamp::now();
        if let Err(e) = self.store.save(&r).await {
            tracing::error!(request = %r.id, error = %e, "requests: cannot save the request");
            return;
        }
        if research {
            self.run_search(r).await;
        }
    }

    /// The import failed and waits for an administrator: the request keeps
    /// its state and shows why; nothing is searched.
    async fn import_failed(&self, grab_id: &str, reason: &str) {
        let Ok(Some(mut r)) = self.store.by_grab(grab_id).await else {
            return;
        };
        r.reason = Some(format!("the import failed: {reason}"));
        r.updated_at = Timestamp::now();
        if let Err(e) = self.store.save(&r).await {
            tracing::error!(request = %r.id, error = %e, "requests: cannot save the request");
        }
    }

    /// A removed and blocked release counts as a failure: the next release is
    /// searched for. A release removed without blocking cancels the request.
    async fn removed(&self, grab_id: &str, blocked: bool) {
        if blocked {
            return self
                .failed(grab_id, "removed by an administrator", true)
                .await;
        }
        let Ok(Some(mut r)) = self.store.by_grab(grab_id).await else {
            return;
        };
        r.state = state::CANCELLED.into();
        r.reason = Some("an administrator removed the download".into());
        r.updated_at = Timestamp::now();
        if let Err(e) = self.store.save(&r).await {
            tracing::error!(request = %r.id, error = %e, "requests: cannot save the request");
        }
    }
}
