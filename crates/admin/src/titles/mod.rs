//! Title management: a title's settings and its monitored flags. Design:
//! `docs/title-management.md` (sections 1, 2 and 4).
//!
//! Routes (all administrator only):
//! - `GET`, `PATCH /api/v1/admin/series/{id}/settings` and
//!   `/api/v1/admin/movies/{id}/settings`: monitored, quality profile, tags,
//!   path, and the series or film fields. A different path or library
//!   starts a `title-move` job (`moving.rs`). `tags` replaces the title's
//!   tag list (`acquisition::tags` checks it).
//! - `GET /api/v1/admin/tags`: every tag in use, with counts (`tags.rs`).
//! - `GET /api/v1/admin/series/{id}/monitoring`: the series, season and
//!   episode flags. `POST` applies a preset and answers the flags.
//! - `PATCH /api/v1/admin/seasons/{id}`, `PATCH /api/v1/admin/episodes/{id}`:
//!   one flag. `PUT /api/v1/admin/episodes/monitored`: many episodes.
//! - Files and history (`files.rs`), and searches from the title page
//!   (`search.rs`, section 6).
//!
//! Hierarchy: an episode is searched only when it, its season and its series
//! are all monitored. Turning a season or the series off leaves the episode
//! flags alone; one episode's toggle leaves its season alone. Only a preset
//! makes season flags follow their episodes.

mod files;
pub mod moving;
mod search;
pub mod store;
mod tags;

#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod moving_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use self::store::{Change, Dates, Error, Kind, Preset, Settings, Store, EPISODE_ORDERS, PRESETS};
use moss_acquisition::titles::{MINIMUM_AVAILABILITY, MONITOR_NEW_SEASONS, SERIES_TYPES};
use moss_platform::api::{self, Expected, Failure, Got, Invalid, Level};
use moss_platform::identity::CurrentUser;
use moss_platform::timestamp::{Timestamp, DAY};

/// The most episode ids one bulk change takes.
pub const MAX_BULK_EPISODES: usize = 1000;

/// How far back the `recent` preset reaches, in days.
const RECENT_DAYS: i64 = 90;

/// A title's settings as the routes show them.
#[derive(Serialize)]
struct SettingsBody<'a> {
    id: &'a str,
    library_id: &'a str,
    monitored: bool,
    profile_id: Option<&'a str>,
    tags: &'a [String],
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    monitor_new_seasons: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    episode_order: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    minimum_availability: Option<&'a str>,
}

fn settings_body(s: &Settings) -> SettingsBody<'_> {
    SettingsBody {
        id: &s.id,
        library_id: &s.library_id,
        monitored: s.monitored,
        profile_id: s.profile_id.as_deref(),
        tags: &s.tags,
        path: s.path.as_deref(),
        series_type: s.series_type.as_deref(),
        monitor_new_seasons: s.monitor_new_seasons.as_deref(),
        episode_order: s.episode_order.as_deref(),
        minimum_availability: s.minimum_availability.as_deref(),
    }
}

/// Tells a field that was sent as `null` from one that was not sent.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// A settings change. The series fields are refused for a film and the
/// film field for a series, as unknown fields.
#[derive(Deserialize, Default)]
struct PatchBody {
    #[serde(default)]
    monitored: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    profile_id: Option<Option<String>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    library_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    path: Option<Option<String>>,
    #[serde(default)]
    series_type: Option<String>,
    #[serde(default)]
    monitor_new_seasons: Option<String>,
    #[serde(default)]
    episode_order: Option<String>,
    #[serde(default)]
    minimum_availability: Option<String>,
}

/// Rebuilds a series' seasons and episode rows in its episode order (a
/// metadata refresh of the series). The settings route runs it when the
/// order changes.
pub trait Regroup: Send + Sync {
    /// Refreshes series `series_id` now; the error says why it failed.
    fn regroup<'a>(
        &'a self,
        series_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>>;
}

impl Regroup for moss_metadata::Tasks {
    fn regroup<'a>(
        &'a self,
        series_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            self.refresh_series_now(series_id)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

/// Refuses a value of `field` that is not in `allowed`.
fn check_enum(
    field: &'static str,
    value: &Option<String>,
    allowed: &'static [&'static str],
) -> Result<(), Failure> {
    match value {
        Some(v) if !allowed.contains(&v.as_str()) => {
            Err(Invalid::new(field, Expected::OneOf, Got::Unknown)
                .allowed(allowed.iter().copied())
                .error(
                    moss_acquisition::codes::INVALID_REQUEST,
                    format!("{field} must be one of {}", allowed.join(", ")),
                )
                .into())
        }
        _ => Ok(()),
    }
}

/// A path as sent, compared with the stored one: no leading or trailing
/// slashes, `/` between folders.
fn normal_path(path: &str) -> String {
    path.split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

fn not_found(kind: &'static str, id: &str) -> Failure {
    api::not_found(kind, id, format!("{kind} not found")).into()
}

fn store_error<'a>(kind: &'static str, id: &'a str) -> impl Fn(Error) -> Failure + 'a {
    move |e| match e {
        Error::NotFound => not_found(kind, id),
        other => Failure::internal(other),
    }
}

/// The dates the presets compare air dates with, today in UTC.
fn dates_now() -> Dates {
    let now = Timestamp::now();
    let day = |t: Timestamp| t.rfc3339().chars().take(10).collect::<String>();
    Dates {
        today: day(now),
        recent_from: day(now.sub(moss_platform::timestamp::Duration(RECENT_DAYS * DAY.0))),
    }
}

/// Serves the title management routes.
pub struct Handler {
    store: Store,
    quality: moss_acquisition::quality::Store,
    defaults: moss_acquisition::clients::store::Store,
    /// Talks to download clients (removing a download marked failed).
    client_http: reqwest::Client,
    grabs: moss_acquisition::grab::GrabStore,
    catalog: Option<Arc<moss_catalog::Store>>,
    invalidator: Option<Arc<dyn moss_catalog::libraries::Invalidator>>,
    events: Option<Arc<dyn moss_acquisition::poll::GrabEvents>>,
    search: Option<Arc<moss_acquisition::titles::TitleSearch>>,
    starter: Option<moss_acquisition::titles::Starter>,
    busy: Option<Arc<dyn moss_catalog::libraries::Busy>>,
    mover: Option<Arc<moss_jobs::tasks::Scheduler>>,
    health: Option<Arc<moss_acquisition::usenet_health::UsenetHealth>>,
    regroup: Option<Arc<dyn Regroup>>,
    library_only: bool,
    usenet: Option<Arc<moss_download::engine_usenet::UsenetRuntimes>>,
}

impl Handler {
    /// A handler over `store`. The files routes need [`Self::with_catalog`].
    pub fn new(store: Store) -> Handler {
        let db = store.db().clone();
        Handler {
            quality: moss_acquisition::quality::Store::new(db.clone()),
            defaults: moss_acquisition::clients::store::Store::new(db.clone()),
            client_http: moss_download::http_client(),
            grabs: moss_acquisition::grab::GrabStore::new(db),
            store,
            catalog: None,
            invalidator: None,
            events: None,
            search: None,
            starter: None,
            busy: None,
            mover: None,
            health: None,
            regroup: None,
            library_only: false,
            usenet: None,
        }
    }

    /// Attaches the built-in Usenet downloaders.
    pub fn with_usenet(
        mut self,
        usenet: Arc<moss_download::engine_usenet::UsenetRuntimes>,
    ) -> Handler {
        self.usenet = Some(usenet);
        self
    }

    /// Serves only what manages the library: settings, files and history. Not
    /// searches, health checks, monitoring and tags.
    pub fn library_only(mut self) -> Handler {
        self.library_only = true;
        self
    }

    /// Regroups a series' episodes with `regroup` when its episode order
    /// changes. Without it the next metadata refresh does it.
    pub fn with_regroup(mut self, regroup: Arc<dyn Regroup>) -> Handler {
        self.regroup = Some(regroup);
        self
    }

    /// Serves `POST /api/v1/admin/files/{id}/health-check` with `health`.
    pub fn with_health(
        mut self,
        health: Arc<moss_acquisition::usenet_health::UsenetHealth>,
    ) -> Handler {
        self.health = Some(health);
        self
    }

    /// Serves the files routes over `catalog`.
    pub fn with_catalog(mut self, catalog: Arc<moss_catalog::Store>) -> Handler {
        self.catalog = Some(catalog);
        self
    }

    /// Tells vod about deleted files.
    pub fn with_invalidator(
        mut self,
        invalidator: Option<Arc<dyn moss_catalog::libraries::Invalidator>>,
    ) -> Handler {
        self.invalidator = invalidator;
        self
    }

    /// Tells the requests about a download marked failed, so they search
    /// again.
    pub fn with_events(mut self, events: Arc<dyn moss_acquisition::poll::GrabEvents>) -> Handler {
        self.events = Some(events);
        self
    }

    /// Serves the search routes with `search`; the series and film search
    /// jobs also need `starter` (without it they answer 501).
    pub fn with_search(
        mut self,
        search: Arc<moss_acquisition::titles::TitleSearch>,
        starter: Option<moss_acquisition::titles::Starter>,
    ) -> Handler {
        self.search = Some(search);
        self.starter = starter;
        self
    }

    /// Registers the routes on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        type H = State<Arc<Handler>>;
        type Id = Path<String>;
        let (library_only, catalog, health, search) = (
            self.library_only,
            self.catalog.is_some(),
            self.health.is_some(),
            self.search.is_some(),
        );
        let mut routes = api::routes(mux, Arc::new(self));
        routes
            .add(
                "GET /api/v1/admin/series/{id}/settings",
                Level::Admin,
                |h: H, id: Id| get_settings(h, id, Kind::Series),
            )
            .add(
                "PATCH /api/v1/admin/series/{id}/settings",
                Level::Admin,
                |h: H, user: CurrentUser, id: Id, r: Request| {
                    patch_settings(h, user, id, r, Kind::Series)
                },
            )
            .add(
                "GET /api/v1/admin/movies/{id}/settings",
                Level::Admin,
                |h: H, id: Id| get_settings(h, id, Kind::Movie),
            )
            .add(
                "PATCH /api/v1/admin/movies/{id}/settings",
                Level::Admin,
                |h: H, user: CurrentUser, id: Id, r: Request| {
                    patch_settings(h, user, id, r, Kind::Movie)
                },
            )
            .add(
                "GET /api/v1/admin/series/{id}/history",
                Level::Admin,
                |h: H, id: Id, r: Request| files::list_history(h, id, r, Kind::Series),
            )
            .add(
                "GET /api/v1/admin/movies/{id}/history",
                Level::Admin,
                |h: H, id: Id, r: Request| files::list_history(h, id, r, Kind::Movie),
            );
        if catalog {
            routes
                .add(
                    "GET /api/v1/admin/series/{id}/files",
                    Level::Admin,
                    |h: H, id: Id| files::list_files(h, id, Kind::Series),
                )
                .add(
                    "GET /api/v1/admin/movies/{id}/files",
                    Level::Admin,
                    |h: H, id: Id| files::list_files(h, id, Kind::Movie),
                )
                .add(
                    "PATCH /api/v1/admin/files/{id}",
                    Level::Admin,
                    files::patch_file,
                )
                .add(
                    "POST /api/v1/admin/files/delete",
                    Level::Admin,
                    files::delete_files,
                );
        }
        if library_only {
            return;
        }
        routes
            .add(
                "GET /api/v1/admin/series/{id}/monitoring",
                Level::Admin,
                get_monitoring,
            )
            .add(
                "POST /api/v1/admin/series/{id}/monitoring",
                Level::Admin,
                apply_preset,
            )
            .add(
                "PATCH /api/v1/admin/seasons/{id}",
                Level::Admin,
                patch_season,
            )
            .add(
                "PATCH /api/v1/admin/episodes/{id}",
                Level::Admin,
                patch_episode,
            )
            .add(
                "PUT /api/v1/admin/episodes/monitored",
                Level::Admin,
                put_episodes,
            )
            .add("GET /api/v1/admin/tags", Level::Admin, tags::list_tags)
            .add(
                "POST /api/v1/admin/history/{id}/failed",
                Level::Admin,
                files::mark_failed,
            );
        if health {
            routes.add(
                "POST /api/v1/admin/files/{id}/health-check",
                Level::Admin,
                files::health_check,
            );
        }
        if search {
            use moss_acquisition::titles::TitleKind;
            routes
                .add(
                    "POST /api/v1/admin/series/{id}/search",
                    Level::Admin,
                    |h: H, user: CurrentUser, id: Id| {
                        search::start_search(h, user, id, TitleKind::Series)
                    },
                )
                .add(
                    "POST /api/v1/admin/movies/{id}/search",
                    Level::Admin,
                    |h: H, user: CurrentUser, id: Id| {
                        search::start_search(h, user, id, TitleKind::Movie)
                    },
                )
                .add(
                    "POST /api/v1/admin/episodes/{id}/search",
                    Level::Admin,
                    search::search_episode,
                )
                .add(
                    "POST /api/v1/admin/episodes/{id}/release-search",
                    Level::Admin,
                    |h: H, id: Id, r: Request| search::release_search(h, id, r, TitleKind::Series),
                )
                .add(
                    "POST /api/v1/admin/movies/{id}/release-search",
                    Level::Admin,
                    |h: H, id: Id, r: Request| search::release_search(h, id, r, TitleKind::Movie),
                );
        }
    }

    // --- settings --------------------------------------------------------

    // --- monitoring ------------------------------------------------------
}

async fn get_settings(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    kind: Kind,
) -> Result<Response, Failure> {
    let settings = h
        .store
        .settings(kind, &id)
        .await
        .map_err(store_error(kind.resource(), &id))?;
    Ok(api::write_json(StatusCode::OK, &settings_body(&settings)))
}

async fn patch_settings(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
    kind: Kind,
) -> Result<Response, Failure> {
    let common: PatchBody = api::decode_json(request).await?;
    let wrong_kind = match kind {
        Kind::Series => common
            .minimum_availability
            .is_some()
            .then_some("minimum_availability"),
        Kind::Movie => {
            if common.series_type.is_some() {
                Some("series_type")
            } else if common.monitor_new_seasons.is_some() {
                Some("monitor_new_seasons")
            } else if common.episode_order.is_some() {
                Some("episode_order")
            } else {
                None
            }
        }
    };
    if let Some(field) = wrong_kind {
        return Err(api::unknown_field(field.to_string()).into());
    }
    check_enum("series_type", &common.series_type, SERIES_TYPES)?;
    check_enum(
        "monitor_new_seasons",
        &common.monitor_new_seasons,
        MONITOR_NEW_SEASONS,
    )?;
    check_enum(
        "minimum_availability",
        &common.minimum_availability,
        MINIMUM_AVAILABILITY,
    )?;
    check_enum("episode_order", &common.episode_order, EPISODE_ORDERS)?;
    let mut change = Change {
        series_type: common.series_type.clone(),
        monitor_new_seasons: common.monitor_new_seasons.clone(),
        episode_order: common.episode_order.clone(),
        minimum_availability: common.minimum_availability.clone(),
        ..Change::default()
    };
    let current = h
        .store
        .settings(kind, &id)
        .await
        .map_err(store_error(kind.resource(), &id))?;
    if let Some(tags) = &common.tags {
        let tags =
            moss_acquisition::tags::check(moss_acquisition::codes::INVALID_REQUEST, "tags", tags)?;
        if tags != current.tags {
            change.tags = Some(tags);
        }
    }
    if let Some(profile) = &common.profile_id {
        let profile = profile.as_deref().map(str::trim);
        match profile {
            Some("") => {
                return Err(Invalid::new("profile_id", Expected::String, Got::Missing)
                    .error(
                        moss_acquisition::codes::INVALID_REQUEST,
                        "profile_id is a profile id, or null for the library default",
                    )
                    .into())
            }
            Some(p) => {
                let exists = h.store.profile_exists(p).await.map_err(Failure::internal)?;
                if !exists {
                    return Err(Invalid::new("profile_id", Expected::String, Got::Unknown)
                        .error(
                            moss_acquisition::codes::INVALID_REQUEST,
                            "no quality profile has that id",
                        )
                        .into());
                }
            }
            None => {}
        }
        change.profile_id = Some(profile.map(str::to_string));
    }
    change.monitored = common.monitored;
    let plan = h.check_move(kind, &common, &current).await?;
    let reorder = change
        .episode_order
        .as_ref()
        .is_some_and(|o| current.episode_order.as_ref() != Some(o));
    h.store
        .update(kind, &id, &change)
        .await
        .map_err(store_error(kind.resource(), &id))?;
    if reorder {
        // The rows move now, so the answer and the next page load show
        // the new seasons. A failed refresh keeps the setting: the next
        // metadata refresh moves them.
        if let Some(regroup) = &h.regroup {
            if let Err(error) = regroup.regroup(&id).await {
                tracing::warn!(series = %id, %error, "titles: cannot regroup the episodes now");
            }
        }
    }
    if let Some(plan) = plan {
        return h.start_move(&plan, &user.id).await;
    }
    let settings = h
        .store
        .settings(kind, &id)
        .await
        .map_err(store_error(kind.resource(), &id))?;
    Ok(api::write_json(StatusCode::OK, &settings_body(&settings)))
}

async fn get_monitoring(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let flags = h
        .store
        .flags(&id)
        .await
        .map_err(store_error("series", &id))?;
    Ok(api::write_json(StatusCode::OK, &flags))
}

async fn apply_preset(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    #[derive(Deserialize)]
    struct Body {
        #[serde(default)]
        preset: String,
    }
    let body: Body = api::decode_json(request).await?;
    let Some(preset) = Preset::parse(body.preset.trim()) else {
        let got = if body.preset.trim().is_empty() {
            Got::Missing
        } else {
            Got::Unknown
        };
        return Err(Invalid::new("preset", Expected::OneOf, got)
            .allowed(PRESETS.iter().copied())
            .error(
                moss_acquisition::codes::INVALID_REQUEST,
                format!("preset must be one of {}", PRESETS.join(", ")),
            )
            .into());
    };
    h.store
        .apply_preset(&id, preset, &dates_now())
        .await
        .map_err(store_error("series", &id))?;
    let flags = h
        .store
        .flags(&id)
        .await
        .map_err(store_error("series", &id))?;
    Ok(api::write_json(StatusCode::OK, &flags))
}

async fn patch_season(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let monitored = decode_monitored(request).await?;
    let season = h
        .store
        .set_season(&id, monitored)
        .await
        .map_err(store_error("season", &id))?;
    Ok(api::write_json(StatusCode::OK, &season))
}

async fn patch_episode(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let monitored = decode_monitored(request).await?;
    let mut episodes = h
        .store
        .set_episodes(std::slice::from_ref(&id), monitored)
        .await
        .map_err(|e| match e {
            Error::UnknownEpisodes(_) => not_found("episode", &id),
            other => store_error("episode", &id)(other),
        })?;
    let episode = episodes.pop().ok_or_else(|| not_found("episode", &id))?;
    Ok(api::write_json(StatusCode::OK, &episode))
}

async fn put_episodes(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    #[derive(Deserialize)]
    struct Body {
        #[serde(default)]
        ids: Vec<String>,
        #[serde(default)]
        monitored: Option<bool>,
    }
    let body: Body = api::decode_json(request).await?;
    let Some(monitored) = body.monitored else {
        return Err(missing_monitored());
    };
    let mut ids: Vec<String> = Vec::with_capacity(body.ids.len());
    for id in body.ids {
        let id = id.trim().to_string();
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() || ids.len() > MAX_BULK_EPISODES {
        let got = if ids.is_empty() {
            Got::Missing
        } else {
            Got::TooLong
        };
        return Err(Invalid::new("ids", Expected::List, got)
            .range(1, MAX_BULK_EPISODES)
            .error(
                moss_acquisition::codes::INVALID_REQUEST,
                format!("ids must hold 1 to {MAX_BULK_EPISODES} episode ids"),
            )
            .into());
    }
    let items = h
        .store
        .set_episodes(&ids, monitored)
        .await
        .map_err(|e| -> Failure {
            match e {
                Error::UnknownEpisodes(unknown) => api::bad_request(
                    moss_acquisition::codes::INVALID_REQUEST,
                    format!("no episode has the id {}", unknown.join(", ")),
                )
                .with_details(json!({
                    "field": "ids",
                    "expected": "list",
                    "got_kind": "unknown",
                    "unknown_ids": unknown,
                }))
                .into(),
                other => Failure::internal(other),
            }
        })?;
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

fn missing_monitored() -> Failure {
    Invalid::new("monitored", Expected::OneOf, Got::Missing)
        .allowed(["true", "false"])
        .error(
            moss_acquisition::codes::INVALID_REQUEST,
            "monitored is required",
        )
        .into()
}

/// Reads `{monitored}`.
async fn decode_monitored(request: Request) -> Result<bool, Failure> {
    #[derive(Deserialize)]
    struct Body {
        #[serde(default)]
        monitored: Option<bool>,
    }
    let body: Body = api::decode_json(request).await?;
    body.monitored.ok_or_else(missing_monitored)
}
