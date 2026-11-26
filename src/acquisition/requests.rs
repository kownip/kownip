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

use super::grab::Grabber;
use super::import::{Libraries, Target, TargetEpisode};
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
}

impl TitleFacts {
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
        }))
    }

    async fn set_wanted(&self, id: &str, wanted: bool) -> Result<(), String> {
        self.set_title_wanted(id, wanted)
            .await
            .map_err(|e| e.to_string())
    }

    async fn monitor(&self, r: &RequestRecord) -> Result<(), String> {
        let wanted = crate::catalog::monitoring::Wanted {
            kind: r.kind.clone(),
            season: r.season.map(i64::from),
            episodes: r.episodes.iter().map(|n| i64::from(*n)).collect(),
        };
        self.monitor_wanted(&r.metadata_id, &r.library_id, &wanted)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Fetches a title's full details from its metadata provider.
#[async_trait]
pub trait TitleDetails: Send + Sync {
    /// Fetches the details of the titles_metadata row `id` and stores them
    /// (a detailed row and its external ids), so [`Titles::title`] then
    /// returns the IMDb id, TVDB id and runtime the provider knows.
    async fn fetch_details(&self, id: &str) -> Result<(), String>;
}

#[async_trait]
impl TitleDetails for crate::metadata::Service {
    async fn fetch_details(&self, id: &str) -> Result<(), String> {
        self.fetch_title_details(id)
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
     state, reason, grab_id, approved_by, searched_at, created_at, updated_at";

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
            "INSERT INTO requests ({COLUMNS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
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
#[derive(Debug, Clone, PartialEq)]
pub struct NewRequest {
    /// The titles_metadata row of a film or a series.
    pub metadata_id: String,
    /// The library it goes into.
    pub library_id: String,
    /// The quality profile; `None` takes the first profile by name.
    pub profile_id: Option<String>,
    /// The season (series only; required for them).
    pub season: Option<u32>,
    /// Episode numbers; empty asks for the whole season.
    pub episodes: Vec<u32>,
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
    /// A store failed.
    #[error("request: {0}")]
    Store(String),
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
        }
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

    /// Makes a request. An administrator's starts `wanted` and is searched
    /// before this returns; a user's waits as `pending`.
    pub async fn create(
        &self,
        actor: &Actor,
        new: NewRequest,
    ) -> Result<RequestRecord, RequestError> {
        let title = self
            .titles
            .title(&new.metadata_id)
            .await
            .map_err(store_err)?
            .ok_or(RequestError::NoTitle)?;
        let library = self
            .libraries
            .library_root(&new.library_id)
            .await
            .map_err(store_err)?
            .ok_or(RequestError::NoLibrary)?;
        let kind = match title.kind.as_str() {
            crate::catalog::TITLE_MOVIE => {
                if library.kind != "movies" {
                    return Err(RequestError::Mismatch(
                        "a film goes into a film library".into(),
                    ));
                }
                if new.season.is_some() || !new.episodes.is_empty() {
                    return Err(RequestError::Mismatch("a film has no seasons".into()));
                }
                "movie"
            }
            crate::catalog::TITLE_SERIES => {
                if library.kind == "movies" {
                    return Err(RequestError::Mismatch(
                        "a show goes into a show library".into(),
                    ));
                }
                if new.season.is_none() {
                    return Err(RequestError::Mismatch(
                        "a show request names a season".into(),
                    ));
                }
                "episode"
            }
            _ => {
                return Err(RequestError::Mismatch(
                    "ask for a film or a series, not a season or an episode".into(),
                ))
            }
        };
        let profile_id = match new.profile_id {
            Some(id) => self
                .quality
                .get_profile(&id)
                .await
                .map(|p| p.id)
                .map_err(|_| RequestError::NoProfile)?,
            None => default_profile_id(&self.quality, self.defaults.as_ref(), &new.library_id)
                .await
                .map_err(RequestError::Store)?
                .ok_or(RequestError::NoProfile)?,
        };
        let mut episodes = new.episodes;
        episodes.sort_unstable();
        episodes.dedup();
        let now = Timestamp::now();
        let record = RequestRecord {
            id: crate::catalog::new_id(),
            user_id: actor.id.clone(),
            metadata_id: new.metadata_id.clone(),
            kind: kind.into(),
            library_id: new.library_id,
            profile_id,
            season: new.season,
            episodes,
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
        };
        self.store.insert(&record).await.map_err(store_err)?;
        if let Err(e) = self.titles.set_wanted(&record.metadata_id, true).await {
            tracing::warn!(request = %record.id, error = %e, "requests: cannot mark the title wanted");
        }
        if record.state == state::WANTED {
            self.monitor(&record).await;
            return Ok(self.run_search(record).await);
        }
        Ok(record)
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
                        })
                        .collect(),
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

    async fn failed(&self, grab_id: &str, reason: &str) {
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
        self.run_search(r).await;
    }

    /// A removed and blocked release counts as a failure: the next release is
    /// searched for. A release removed without blocking cancels the request.
    async fn removed(&self, grab_id: &str, blocked: bool) {
        if blocked {
            return self.failed(grab_id, "removed by an administrator").await;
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
