//! Serves the watch-progress and continue-watching endpoints. Port of
//! `internal/playback/progress/http.go`.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::items::{CardArt, Items, Summary};
use super::row::{self, MAX_CONTINUE_SCAN};
use super::series::series_progress;
use super::thresholds::{self, Thresholds};
use super::{Error, SaveOrder, Store, KIND_EPISODE};
use crate::playback::{NextEpisode, NextLookup, SkippedEpisode};
use moss_platform::api::{self, Failure, Level};
use moss_platform::db;
use moss_platform::identity::{self, CurrentUser};
use moss_platform::timestamp::Timestamp;

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 100;

/// Maps an item to the library that holds it. [`moss_catalog::Store`] implements it.
#[async_trait::async_trait]
pub trait OwnerLibraries: Send + Sync {
    /// The library id of the item.
    async fn owner_library_id(
        &self,
        owner_kind: &str,
        owner_id: &str,
    ) -> moss_catalog::Result<String>;
}

#[async_trait::async_trait]
impl OwnerLibraries for moss_catalog::Store {
    async fn owner_library_id(
        &self,
        owner_kind: &str,
        owner_id: &str,
    ) -> moss_catalog::Result<String> {
        moss_catalog::Store::owner_library_id(self, owner_kind, owner_id).await
    }
}

/// Serves the watch-progress and continue-watching endpoints.
pub struct Handler {
    pub(super) store: Arc<Store>,
    pub(super) items: Arc<dyn Items>,
    pub(super) access: Option<Arc<dyn identity::Access>>,
    owners: Option<Arc<dyn OwnerLibraries>>,
    /// Decides what counts as watched and what resumes. `None` means the
    /// built-in thresholds.
    thresholds: Option<Arc<Thresholds>>,
}

impl Handler {
    /// Builds a progress handler.
    pub fn new(store: Arc<Store>, items: Arc<dyn Items>) -> Handler {
        Handler {
            store,
            items,
            access: None,
            owners: None,
            thresholds: None,
        }
    }

    /// Sets the resume and watched percentages. A heartbeat at or above the
    /// watched percentage marks the item watched unless the client says
    /// otherwise; continue-watching leaves out positions below the resume
    /// minimum.
    pub fn with_thresholds(mut self, thresholds: Option<Arc<Thresholds>>) -> Handler {
        self.thresholds = thresholds;
        self
    }

    /// Hides the progress of items in libraries the user may not see: those
    /// routes answer 404 as for a missing item, and continue-watching leaves
    /// such items out.
    pub fn with_access(
        mut self,
        access: Arc<dyn identity::Access>,
        owners: Arc<dyn OwnerLibraries>,
    ) -> Handler {
        self.access = Some(access);
        self.owners = Some(owners);
        self
    }

    /// Registers the progress routes on `mux`.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        api::routes(mux, Arc::clone(self))
            .add("PUT /api/v1/items/{id}/progress", Level::User, put)
            .add("DELETE /api/v1/items/{id}/progress", Level::User, delete)
            .add("GET /api/v1/items/{id}/progress", Level::User, get)
            .add(
                "GET /api/v1/continue-watching",
                Level::User,
                continue_watching,
            )
            .add(
                "GET /api/v1/series/{id}/progress",
                Level::User,
                series_progress,
            );
    }

    /// Whether the user may see the item of the given kind.
    pub(super) async fn can_see_item(
        &self,
        visible: &identity::LibraryFilter,
        kind: &str,
        id: &str,
    ) -> Result<bool, Failure> {
        row::can_see(self.owners.as_deref(), visible, kind, id)
            .await
            .map_err(|e| Failure::internal(ProgressError(e.to_string())))
    }

    /// The kind of the item. Answers not found for an unknown item and for one
    /// in a library the user may not see.
    async fn guard_item(&self, user: &identity::User, id: &str) -> Result<String, Failure> {
        let not_found =
            || -> Failure { api::not_found("item", id, format!("item {id:?} not found")).into() };
        let (kind, exists) = self.items.item_kind(id).await.map_err(catalog_internal)?;
        if !exists {
            return Err(not_found());
        }
        let visible = identity::visible(Some(user), self.access.as_deref())
            .await
            .map_err(boxed)?;
        if self.access.is_some() && !self.can_see_item(&visible, &kind, id).await? {
            return Err(not_found());
        }
        Ok(kind)
    }
}

async fn put(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: PutBody = api::decode_json(request).await?;
    let (Some(position), Some(duration)) = (body.position_ms, body.duration_ms) else {
        let field = if body.position_ms.is_none() {
            "position_ms"
        } else {
            "duration_ms"
        };
        return Err(
            api::Invalid::new(field, api::Expected::Integer, api::Got::Missing)
                .error(
                    api::ErrorCode::InvalidPosition,
                    "position_ms and duration_ms are required",
                )
                .into(),
        );
    };
    if position < 0 || duration <= 0 || position > duration {
        // The field to fix: a bad duration first, since position is
        // checked against it.
        let invalid = if duration <= 0 {
            api::Invalid::new("duration_ms", api::Expected::Integer, api::Got::OutOfRange).min(1)
        } else {
            api::Invalid::new("position_ms", api::Expected::Integer, api::Got::OutOfRange)
                .range(0, duration)
        };
        return Err(invalid
            .error(
                api::ErrorCode::InvalidPosition,
                "duration_ms must be positive and position_ms must be between 0 and duration_ms",
            )
            .into());
    }

    let kind = h.guard_item(&user, &id).await?;
    if !body.file_id.is_empty() {
        let ok = h
            .items
            .file_exists(&kind, &id, &body.file_id)
            .await
            .map_err(catalog_internal)?;
        if !ok {
            return Err(api::error(
                api::ErrorCode::FileNotFound,
                format!("file {:?} not found for item {id:?}", body.file_id),
            )
            .into());
        }
    }

    // A heartbeat is idempotent: reaching the watched percentage marks the
    // item watched unless the client says otherwise.
    let mut watched = thresholds::or_default(h.thresholds.as_ref()).watched(position, duration);
    if let Some(explicit) = body.watched {
        watched = explicit;
    }

    let entry = super::Entry {
        user_id: user.id,
        owner_kind: kind,
        owner_id: id,
        video_file_id: body.file_id,
        position_ms: position,
        duration_ms: duration,
        watched,
        updated_at: Timestamp::ZERO,
    };
    h.store
        .save(entry.clone(), body.player.as_ref())
        .await
        .map_err(internal)?;
    let stored = h
        .store
        .get(&entry.user_id, &entry.owner_kind, &entry.owner_id)
        .await
        .map_err(internal)?;
    Ok(api::write_json(StatusCode::OK, &state_from(&stored)))
}

async fn delete(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let kind = h.guard_item(&user, &id).await?;
    h.store
        .delete(&user.id, &kind, &id)
        .await
        .map_err(internal)?;
    // Cannot fail: the status is a literal and no header value is set.
    Ok(Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(axum::body::Body::empty())
        .expect("valid response"))
}

async fn get(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let kind = h.guard_item(&user, &id).await?;
    // One connection for the read (handoff O34). The item and access checks
    // above are asked of their own sources.
    let mut conn = h
        .store
        .db()
        .acquire()
        .await
        .map_err(|e| internal(Error::Db(e)))?;
    let stored = match h
        .store
        .get_on(&mut db::DbRef::Conn(&mut conn), &user.id, &kind, &id)
        .await
    {
        Ok(stored) => stored,
        Err(Error::NotFound) => {
            return Err(api::error(
                api::ErrorCode::NoProgress,
                format!("no progress stored for item {id:?}"),
            )
            .into())
        }
        Err(e) => return Err(internal(e)),
    };
    api::write_conditional_json(&request, &state_from(&stored))
}

async fn continue_watching(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    // Parse the query ourselves so a bad request does not turn into the
    // default list.
    let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
    let limit = parse_limit(query.get("limit"))?;

    let visible = identity::visible(Some(&user), h.access.as_deref())
        .await
        .map_err(boxed)?;
    // Entries can be filtered or grouped by series after the query, so read
    // further than limit and stop once limit distinct items are kept.
    let entries = h
        .store
        .list_continue(&user.id, MAX_CONTINUE_SCAN)
        .await
        .map_err(internal)?;
    let thresholds = thresholds::or_default(h.thresholds.as_ref());
    let viewer = h.access.is_some().then_some(row::Viewer {
        visible: &visible,
        owners: h.owners.as_deref(),
    });
    let row = row::continue_row(entries, &*h.items, &thresholds, limit as usize, viewer)
        .await
        .map_err(|e| Failure::internal(ProgressError(e.to_string())))?;
    let summaries: Vec<&Summary> = row.iter().map(|r| &r.summary).collect();
    let art = h
        .items
        .card_art(&summaries)
        .await
        .map_err(catalog_internal)?;
    let items = row
        .into_iter()
        .zip(art)
        .map(|(r, art)| continue_item(&r.entry, &r.summary, art, r.next))
        .collect();
    api::write_conditional_json(&request, &ContinueResponse { items })
}

/// A progress failure start reports only through the log.
#[derive(Debug, thiserror::Error)]
#[error("progress: {0}")]
struct ProgressError(String);

fn internal(error: Error) -> Failure {
    match error {
        Error::NotFound => api::error(api::ErrorCode::NoProgress, "no progress stored").into(),
        Error::Db(e) => Failure::internal(ProgressError(e.to_string())),
    }
}

/// The catalog failures a progress route reports only through the log.
fn catalog_internal(error: moss_catalog::Error) -> Failure {
    Failure::internal(ProgressError(error.to_string()))
}

/// The identity layer's boxed failure, which `Failure::internal` cannot take
/// directly.
fn boxed(error: identity::Error) -> Failure {
    Failure::internal(ProgressError(error.to_string()))
}

#[derive(Debug, Default, Deserialize)]
struct PutBody {
    #[serde(default)]
    position_ms: Option<i64>,
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    file_id: String,
    #[serde(default)]
    watched: Option<bool>,
    #[serde(default)]
    player: Option<SaveOrder>,
}

#[derive(Debug, Serialize)]
struct StateResponse {
    item_id: String,
    position_ms: i64,
    duration_ms: i64,
    watched: bool,
    updated_at: Timestamp,
}

fn state_from(entry: &super::Entry) -> StateResponse {
    StateResponse {
        item_id: entry.owner_id.clone(),
        position_ms: entry.position_ms,
        duration_ms: entry.duration_ms,
        watched: entry.watched,
        updated_at: entry.updated_at,
    }
}

/// One card of the continue-watching list.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ContinueItem {
    item_id: String,
    /// `movie` or `episode`, so a client knows which catalog route to call.
    kind: String,
    /// The episode's series; `None` for movies.
    series_id: Option<String>,
    /// The episode's season number; `None` for movies.
    season_number: Option<i64>,
    /// The episode number within its season; `None` for movies.
    episode_number: Option<i64>,
    title: String,
    year: i64,
    /// The movie's or series' library.
    library_id: String,
    /// The movie's or series' genres.
    genres: Vec<String>,
    /// What a card draws, so a client needs no further request. Each is
    /// omitted when the image does not exist. `still_url` is the episode's
    /// still, else its thumbnail (episodes only).
    #[serde(skip_serializing_if = "Option::is_none")]
    poster_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    still_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backdrop_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logo_url: Option<String>,
    /// The hero's text: the movie's, or the series' for an episode, so a
    /// client needs no `getMovie` or `getSeries`. Omitted when empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    tagline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overview: Option<String>,
    position_ms: i64,
    duration_ms: i64,
    updated_at: Timestamp,
    /// `None` for movies and for the last episode, matching the playback
    /// response's `next_episode`.
    next_episode: Option<NextEpisode>,
    /// The first episode without a file when no later episode has one.
    next_missing: Option<SkippedEpisode>,
}

fn continue_item(
    entry: &super::Entry,
    summary: &Summary,
    art: CardArt,
    lookup: NextLookup,
) -> ContinueItem {
    let episode = entry.owner_kind == KIND_EPISODE;
    ContinueItem {
        item_id: entry.owner_id.clone(),
        kind: entry.owner_kind.clone(),
        series_id: episode.then(|| summary.series_id.clone()),
        season_number: episode.then_some(summary.season_number),
        episode_number: episode.then_some(summary.episode_number),
        title: summary.title.clone(),
        year: summary.year,
        library_id: summary.library_id.clone(),
        genres: summary.genres.clone(),
        poster_url: present(art.poster_url),
        still_url: present(art.still_url),
        backdrop_url: present(art.backdrop_url),
        logo_url: present(art.logo_url),
        tagline: present(summary.tagline.clone()),
        overview: present(summary.overview.clone()),
        position_ms: entry.position_ms,
        duration_ms: entry.duration_ms,
        updated_at: entry.updated_at,
        next_missing: lookup.missing(),
        next_episode: lookup.next,
    }
}

fn present(url: String) -> Option<String> {
    (!url.is_empty()).then_some(url)
}

#[derive(Debug, Serialize)]
pub(crate) struct ContinueResponse {
    items: Vec<ContinueItem>,
}

fn parse_limit(raw: Option<&str>) -> Result<i64, Failure> {
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return Ok(DEFAULT_LIMIT);
    };
    match raw.parse::<i64>() {
        Ok(n) if (1..=MAX_LIMIT).contains(&n) => Ok(n),
        _ => Err(
            api::Invalid::new("limit", api::Expected::Integer, api::Got::of_integer(raw))
                .range(1, MAX_LIMIT)
                .error(
                    api::ErrorCode::InvalidLimit,
                    format!("limit must be between 1 and {MAX_LIMIT}"),
                )
                .into(),
        ),
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod http_tests;
