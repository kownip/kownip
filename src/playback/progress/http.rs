//! Serves the watch-progress and continue-watching endpoints. Port of
//! `internal/playback/progress/http.go`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::items::{Items, Summary};
use super::thresholds::{self, Thresholds};
use super::{Error, Store, KIND_EPISODE, KIND_MOVIE};
use crate::catalog;
use crate::platform::api::{self, Failure};
use crate::platform::db;
use crate::platform::identity;
use crate::playback::{NextEpisode, NextLookup, SkippedEpisode};
use crate::timestamp::Timestamp;

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 100;
/// Bounds how many entries continue-watching reads while skipping those in
/// libraries the user cannot see.
const MAX_CONTINUE_SCAN: i64 = 500;

/// Maps an item to the library that holds it. [`catalog::Store`] implements it.
#[async_trait::async_trait]
pub trait OwnerLibraries: Send + Sync {
    /// The library id of the item.
    async fn owner_library_id(&self, owner_kind: &str, owner_id: &str) -> catalog::Result<String>;
}

#[async_trait::async_trait]
impl OwnerLibraries for catalog::Store {
    async fn owner_library_id(&self, owner_kind: &str, owner_id: &str) -> catalog::Result<String> {
        catalog::Store::owner_library_id(self, owner_kind, owner_id).await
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
        macro_rules! route {
            ($pattern:literal, $method:ident) => {{
                let handler = Arc::clone(self);
                crate::server::add(mux, $pattern, crate::server::Level::User, move |request| {
                    let handler = Arc::clone(&handler);
                    async move { api::finish(handler.$method(request).await) }
                });
            }};
        }
        route!("PUT /api/v1/items/{id}/progress", put);
        route!("DELETE /api/v1/items/{id}/progress", delete);
        route!("GET /api/v1/items/{id}/progress", get);
        route!("GET /api/v1/continue-watching", continue_watching);
        route!("GET /api/v1/series/{id}/progress", series_progress);
    }

    /// Whether the user may see the item of the given kind.
    pub(super) async fn can_see_item(
        &self,
        visible: &identity::LibraryFilter,
        kind: &str,
        id: &str,
    ) -> Result<bool, Failure> {
        let Some(owners) = &self.owners else {
            return Ok(true);
        };
        match owners.owner_library_id(kind, id).await {
            Ok(library_id) => Ok(visible(&library_id)),
            Err(catalog::Error::NotFound) => Ok(false),
            Err(e) => Err(Failure::internal(ProgressError(format!(
                "library of {kind} {id}: {e}"
            )))),
        }
    }

    async fn put(&self, request: Request) -> Result<Response, Failure> {
        let id = path_id(&request)?;
        let user = identity::user_from(request.extensions()).cloned();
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
                api::Invalid::new("duration_ms", api::Expected::Integer, api::Got::OutOfRange)
                    .min(1)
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

        let (kind, exists) = self.items.item_kind(&id).await.map_err(catalog_internal)?;
        if !exists {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into());
        }
        // The guard needs the request's identity, which decoding consumed.
        let visible = identity::visible(user.as_ref(), self.access.as_deref())
            .await
            .map_err(boxed)?;
        if self.access.is_some() && !self.can_see_item(&visible, &kind, &id).await? {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into());
        }
        if !body.file_id.is_empty() {
            let ok = self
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
        let mut watched =
            thresholds::or_default(self.thresholds.as_ref()).watched(position, duration);
        if let Some(explicit) = body.watched {
            watched = explicit;
        }

        let entry = super::Entry {
            user_id: user.map(|u| u.id).unwrap_or_default(),
            owner_kind: kind,
            owner_id: id,
            video_file_id: body.file_id,
            position_ms: position,
            duration_ms: duration,
            watched,
            updated_at: Timestamp::ZERO,
        };
        self.store.upsert(entry.clone()).await.map_err(internal)?;
        let stored = self
            .store
            .get(&entry.user_id, &entry.owner_kind, &entry.owner_id)
            .await
            .map_err(internal)?;
        Ok(api::write_json(StatusCode::OK, &state_from(&stored)))
    }

    async fn delete(&self, request: Request) -> Result<Response, Failure> {
        let id = path_id(&request)?;
        let user = identity::user_from(request.extensions()).cloned();
        let (kind, exists) = self.items.item_kind(&id).await.map_err(catalog_internal)?;
        if !exists {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into());
        }
        let visible = identity::visible(user.as_ref(), self.access.as_deref())
            .await
            .map_err(boxed)?;
        if self.access.is_some() && !self.can_see_item(&visible, &kind, &id).await? {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into());
        }
        self.store
            .delete(&user.map(|u| u.id).unwrap_or_default(), &kind, &id)
            .await
            .map_err(internal)?;
        // Cannot fail: the status is a literal and no header value is set.
        Ok(Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(axum::body::Body::empty())
            .expect("valid response"))
    }

    async fn get(&self, request: Request) -> Result<Response, Failure> {
        let id = path_id(&request)?;
        let user = identity::user_from(request.extensions()).cloned();
        let (kind, exists) = self.items.item_kind(&id).await.map_err(catalog_internal)?;
        if !exists {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into());
        }
        let visible = identity::visible(user.as_ref(), self.access.as_deref())
            .await
            .map_err(boxed)?;
        if self.access.is_some() && !self.can_see_item(&visible, &kind, &id).await? {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into());
        }
        let user_id = user.map(|u| u.id).unwrap_or_default();
        // One connection for the read (handoff O34). The item and access checks
        // above are asked of their own sources.
        let mut conn = self
            .store
            .db()
            .acquire()
            .await
            .map_err(|e| internal(Error::Db(e)))?;
        let stored = match self
            .store
            .get_on(&mut db::DbRef::Conn(&mut conn), &user_id, &kind, &id)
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

    async fn continue_watching(&self, request: Request) -> Result<Response, Failure> {
        // Parse the query ourselves so a bad request does not turn into the
        // default list.
        let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
        let limit = parse_limit(query.get("limit"))?;

        let user = identity::user_from(request.extensions()).cloned();
        let visible = identity::visible(user.as_ref(), self.access.as_deref())
            .await
            .map_err(boxed)?;
        let user_id = user.map(|u| u.id).unwrap_or_default();
        // Entries can be filtered or grouped by series after the query, so read
        // further than limit and stop once limit distinct items are kept.
        let entries = self
            .store
            .list_continue(&user_id, MAX_CONTINUE_SCAN)
            .await
            .map_err(internal)?;
        let thresholds = thresholds::or_default(self.thresholds.as_ref());
        let mut items: Vec<ContinueItem> = Vec::with_capacity(limit as usize);
        let mut seen_series: std::collections::HashSet<String> = std::collections::HashSet::new();
        for entry in entries {
            if items.len() == limit as usize {
                break;
            }
            if entry.owner_kind != KIND_MOVIE && entry.owner_kind != KIND_EPISODE {
                continue;
            }
            if !thresholds.resumable(entry.position_ms, entry.duration_ms) {
                continue;
            }
            if self.access.is_some()
                && !self
                    .can_see_item(&visible, &entry.owner_kind, &entry.owner_id)
                    .await?
            {
                continue;
            }
            let summary = match self.items.summary(&entry.owner_kind, &entry.owner_id).await {
                Ok(summary) => summary,
                Err(catalog::Error::NotFound) => continue,
                Err(e) => {
                    tracing::warn!(item_id = %entry.owner_id, owner_kind = %entry.owner_kind, error = %e, "progress: continue-watching: load item");
                    continue;
                }
            };
            if entry.owner_kind == KIND_EPISODE && !summary.series_id.is_empty() {
                if seen_series.contains(&summary.series_id) {
                    continue;
                }
                seen_series.insert(summary.series_id.clone());
            }
            let next = if entry.owner_kind == KIND_EPISODE {
                match self.items.next_episode(&entry.owner_id).await {
                    Ok(next) => next,
                    Err(e) => {
                        // A failed next-episode lookup must not hide the
                        // episode the user is already watching; keep it with no
                        // continuation.
                        tracing::warn!(item_id = %entry.owner_id, error = %e, "progress: continue-watching: next episode");
                        NextLookup::default()
                    }
                }
            } else {
                NextLookup::default()
            };
            items.push(continue_item(&entry, &summary, next));
        }
        api::write_conditional_json(&request, &ContinueResponse { items })
    }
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
fn catalog_internal(error: catalog::Error) -> Failure {
    Failure::internal(ProgressError(error.to_string()))
}

/// The identity layer's boxed failure, which `Failure::internal` cannot take
/// directly.
fn boxed(error: identity::Error) -> Failure {
    Failure::internal(ProgressError(error.to_string()))
}

fn path_id(request: &Request) -> Result<String, Failure> {
    Ok(request
        .extensions()
        .get::<crate::http::PathParams>()
        .and_then(|params| params.get("id"))
        .unwrap_or_default()
        .to_string())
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
    position_ms: i64,
    duration_ms: i64,
    updated_at: Timestamp,
    /// `None` for movies and for the last episode, matching the playback
    /// response's `next_episode`.
    next_episode: Option<NextEpisode>,
    /// The first episode without a file when no later episode has one.
    next_missing: Option<SkippedEpisode>,
}

fn continue_item(entry: &super::Entry, summary: &Summary, lookup: NextLookup) -> ContinueItem {
    let episode = entry.owner_kind == KIND_EPISODE;
    ContinueItem {
        item_id: entry.owner_id.clone(),
        kind: entry.owner_kind.clone(),
        series_id: episode.then(|| summary.series_id.clone()),
        season_number: episode.then_some(summary.season_number),
        episode_number: episode.then_some(summary.episode_number),
        title: summary.title.clone(),
        year: summary.year,
        position_ms: entry.position_ms,
        duration_ms: entry.duration_ms,
        updated_at: entry.updated_at,
        next_missing: lookup.missing(),
        next_episode: lookup.next,
    }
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
