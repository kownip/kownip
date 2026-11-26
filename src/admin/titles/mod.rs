//! Title management: a title's settings and its monitored flags. Design:
//! `docs/title-management.md` (sections 1, 2 and 4).
//!
//! Routes (all administrator only):
//! - `GET`, `PATCH /api/v1/admin/series/{id}/settings` and
//!   `/api/v1/admin/movies/{id}/settings`: monitored, quality profile, tags,
//!   path, and the series or film fields. Moving a title (a different path
//!   or library) and editing tags are not built yet and are refused.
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
mod search;
pub mod store;

#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use self::store::{
    Change, Dates, Error, Kind, Preset, Settings, Store, MINIMUM_AVAILABILITY, MONITOR_NEW_SEASONS,
    PRESETS, SERIES_TYPES,
};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid};
use crate::server::{add, Level};
use crate::timestamp::{Timestamp, DAY};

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
    minimum_availability: Option<String>,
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
                    ErrorCode::InvalidRequest,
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

/// A tag list as stored: trimmed, lower case, sorted, without repeats.
fn normal_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags.iter().map(|t| t.trim().to_lowercase()).collect();
    out.sort();
    out.dedup();
    out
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

fn id_param(request: &Request) -> String {
    crate::http::path_value(request.extensions(), "id")
        .unwrap_or_default()
        .to_string()
}

/// The dates the presets compare air dates with, today in UTC.
fn dates_now() -> Dates {
    let now = Timestamp::now();
    let day = |t: Timestamp| t.rfc3339().chars().take(10).collect::<String>();
    Dates {
        today: day(now),
        recent_from: day(now.sub(crate::timestamp::Duration(RECENT_DAYS * DAY.0))),
    }
}

/// Serves the title management routes.
pub struct Handler {
    store: Store,
    quality: crate::admin::quality::store::Store,
    defaults: crate::admin::acquisition::store::Store,
    grabs: crate::acquisition::grab::GrabStore,
    blocklist: crate::acquisition::blocklist::Blocklist,
    catalog: Option<Arc<crate::catalog::Store>>,
    invalidator: Option<Arc<dyn crate::catalog::libraries::Invalidator>>,
    events: Option<Arc<dyn crate::acquisition::poll::GrabEvents>>,
    search: Option<Arc<crate::acquisition::titles::TitleSearch>>,
    starter: Option<crate::acquisition::titles::Starter>,
}

impl Handler {
    /// A handler over `store`. The files routes need [`Self::with_catalog`].
    pub fn new(store: Store) -> Handler {
        let db = store.db().clone();
        Handler {
            quality: crate::admin::quality::store::Store::new(db.clone()),
            defaults: crate::admin::acquisition::store::Store::new(db.clone()),
            grabs: crate::acquisition::grab::GrabStore::new(db.clone()),
            blocklist: crate::acquisition::blocklist::Blocklist::new(db),
            store,
            catalog: None,
            invalidator: None,
            events: None,
            search: None,
            starter: None,
        }
    }

    /// Serves the files routes over `catalog`.
    pub fn with_catalog(mut self, catalog: Arc<crate::catalog::Store>) -> Handler {
        self.catalog = Some(catalog);
        self
    }

    /// Tells vod about deleted files.
    pub fn with_invalidator(
        mut self,
        invalidator: Option<Arc<dyn crate::catalog::libraries::Invalidator>>,
    ) -> Handler {
        self.invalidator = invalidator;
        self
    }

    /// Tells the requests about a download marked failed, so they search
    /// again.
    pub fn with_events(mut self, events: Arc<dyn crate::acquisition::poll::GrabEvents>) -> Handler {
        self.events = Some(events);
        self
    }

    /// Serves the search routes with `search`; the series and film search
    /// jobs also need `starter` (without it they answer 501).
    pub fn with_search(
        mut self,
        search: Arc<crate::acquisition::titles::TitleSearch>,
        starter: Option<crate::acquisition::titles::Starter>,
    ) -> Handler {
        self.search = Some(search);
        self.starter = starter;
        self
    }

    /// Registers the routes on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        macro_rules! route {
            ($pattern:literal, $method:ident $(, $arg:expr)?) => {{
                let h = Arc::clone(&handler);
                add(mux, $pattern, Level::Admin, move |request| {
                    let h = Arc::clone(&h);
                    async move { api::finish(h.$method(request $(, $arg)?).await) }
                });
            }};
        }
        route!(
            "GET /api/v1/admin/series/{id}/settings",
            get_settings,
            Kind::Series
        );
        route!(
            "PATCH /api/v1/admin/series/{id}/settings",
            patch_settings,
            Kind::Series
        );
        route!(
            "GET /api/v1/admin/movies/{id}/settings",
            get_settings,
            Kind::Movie
        );
        route!(
            "PATCH /api/v1/admin/movies/{id}/settings",
            patch_settings,
            Kind::Movie
        );
        route!("GET /api/v1/admin/series/{id}/monitoring", get_monitoring);
        route!("POST /api/v1/admin/series/{id}/monitoring", apply_preset);
        route!("PATCH /api/v1/admin/seasons/{id}", patch_season);
        route!("PATCH /api/v1/admin/episodes/{id}", patch_episode);
        route!("PUT /api/v1/admin/episodes/monitored", put_episodes);
        if handler.catalog.is_some() {
            route!(
                "GET /api/v1/admin/series/{id}/files",
                list_files,
                Kind::Series
            );
            route!(
                "GET /api/v1/admin/movies/{id}/files",
                list_files,
                Kind::Movie
            );
            route!("PATCH /api/v1/admin/files/{id}", patch_file);
            route!("POST /api/v1/admin/files/delete", delete_files);
        }
        route!(
            "GET /api/v1/admin/series/{id}/history",
            list_history,
            Kind::Series
        );
        route!(
            "GET /api/v1/admin/movies/{id}/history",
            list_history,
            Kind::Movie
        );
        route!("POST /api/v1/admin/history/{id}/failed", mark_failed);
        if handler.search.is_some() {
            use crate::acquisition::titles::TitleKind;
            route!(
                "POST /api/v1/admin/series/{id}/search",
                start_search,
                TitleKind::Series
            );
            route!(
                "POST /api/v1/admin/movies/{id}/search",
                start_search,
                TitleKind::Movie
            );
            route!("POST /api/v1/admin/episodes/{id}/search", search_episode);
            route!(
                "POST /api/v1/admin/episodes/{id}/release-search",
                release_search,
                TitleKind::Series
            );
            route!(
                "POST /api/v1/admin/movies/{id}/release-search",
                release_search,
                TitleKind::Movie
            );
        }
    }

    // --- settings --------------------------------------------------------

    async fn get_settings(&self, request: Request, kind: Kind) -> Result<Response, Failure> {
        let id = id_param(&request);
        let settings = self
            .store
            .settings(kind, &id)
            .await
            .map_err(store_error(kind.resource(), &id))?;
        Ok(api::write_json(StatusCode::OK, &settings_body(&settings)))
    }

    async fn patch_settings(&self, request: Request, kind: Kind) -> Result<Response, Failure> {
        let id = id_param(&request);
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
        let mut change = Change {
            series_type: common.series_type.clone(),
            monitor_new_seasons: common.monitor_new_seasons.clone(),
            minimum_availability: common.minimum_availability.clone(),
            ..Change::default()
        };
        let current = self
            .store
            .settings(kind, &id)
            .await
            .map_err(store_error(kind.resource(), &id))?;
        let moved = common
            .library_id
            .as_deref()
            .is_some_and(|l| l.trim() != current.library_id)
            || common
                .path
                .as_ref()
                .is_some_and(|p| p.as_deref().map(normal_path) != current.path);
        if moved {
            let field = if common
                .library_id
                .as_deref()
                .is_some_and(|l| l.trim() != current.library_id)
            {
                "library_id"
            } else {
                "path"
            };
            return Err(Invalid::new(field, Expected::String, Got::Invalid)
                .error(
                    ErrorCode::InvalidRequest,
                    "moving a title to another folder or library is not built yet",
                )
                .into());
        }
        if let Some(tags) = &common.tags {
            if normal_tags(tags) != current.tags {
                return Err(Invalid::new("tags", Expected::List, Got::Invalid)
                    .error(
                        ErrorCode::InvalidRequest,
                        "editing tags is not built yet; send the current tags or leave tags out",
                    )
                    .into());
            }
        }
        if let Some(profile) = &common.profile_id {
            let profile = profile.as_deref().map(str::trim);
            match profile {
                Some("") => {
                    return Err(Invalid::new("profile_id", Expected::String, Got::Missing)
                        .error(
                            ErrorCode::InvalidRequest,
                            "profile_id is a profile id, or null for the library default",
                        )
                        .into())
                }
                Some(p) => {
                    let exists = self
                        .store
                        .profile_exists(p)
                        .await
                        .map_err(Failure::internal)?;
                    if !exists {
                        return Err(Invalid::new("profile_id", Expected::String, Got::Unknown)
                            .error(ErrorCode::InvalidRequest, "no quality profile has that id")
                            .into());
                    }
                }
                None => {}
            }
            change.profile_id = Some(profile.map(str::to_string));
        }
        change.monitored = common.monitored;
        self.store
            .update(kind, &id, &change)
            .await
            .map_err(store_error(kind.resource(), &id))?;
        let settings = self
            .store
            .settings(kind, &id)
            .await
            .map_err(store_error(kind.resource(), &id))?;
        Ok(api::write_json(StatusCode::OK, &settings_body(&settings)))
    }

    // --- monitoring ------------------------------------------------------

    async fn get_monitoring(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let flags = self
            .store
            .flags(&id)
            .await
            .map_err(store_error("series", &id))?;
        Ok(api::write_json(StatusCode::OK, &flags))
    }

    async fn apply_preset(&self, request: Request) -> Result<Response, Failure> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default)]
            preset: String,
        }
        let id = id_param(&request);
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
                    ErrorCode::InvalidRequest,
                    format!("preset must be one of {}", PRESETS.join(", ")),
                )
                .into());
        };
        self.store
            .apply_preset(&id, preset, &dates_now())
            .await
            .map_err(store_error("series", &id))?;
        let flags = self
            .store
            .flags(&id)
            .await
            .map_err(store_error("series", &id))?;
        Ok(api::write_json(StatusCode::OK, &flags))
    }

    async fn patch_season(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let monitored = decode_monitored(request).await?;
        let season = self
            .store
            .set_season(&id, monitored)
            .await
            .map_err(store_error("season", &id))?;
        Ok(api::write_json(StatusCode::OK, &season))
    }

    async fn patch_episode(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let monitored = decode_monitored(request).await?;
        let mut episodes = self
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

    async fn put_episodes(&self, request: Request) -> Result<Response, Failure> {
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
                    ErrorCode::InvalidRequest,
                    format!("ids must hold 1 to {MAX_BULK_EPISODES} episode ids"),
                )
                .into());
        }
        let items = self
            .store
            .set_episodes(&ids, monitored)
            .await
            .map_err(|e| -> Failure {
                match e {
                    Error::UnknownEpisodes(unknown) => api::bad_request(
                        ErrorCode::InvalidRequest,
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
}

fn missing_monitored() -> Failure {
    Invalid::new("monitored", Expected::OneOf, Got::Missing)
        .allowed(["true", "false"])
        .error(ErrorCode::InvalidRequest, "monitored is required")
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
