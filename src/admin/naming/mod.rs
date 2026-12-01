//! The file naming API: the naming settings, a route that shows what they
//! make, and the rename of a library's files.
//!
//! Routes (all administrator only):
//! - `GET`, `PUT /api/v1/admin/naming`: the formats and options, one set for
//!   movies and shows. `GET` also lists the tokens each format accepts.
//! - `POST /api/v1/admin/naming/test`: the names the settings (the saved ones,
//!   or a `config` in the body) make for a sample or for a real movie or
//!   episode. Reads nothing from disk and writes nothing.
//! - `POST /api/v1/admin/libraries/{id}/rename-preview`: what a rename of the
//!   library would do. Changes nothing; returns a `plan_id`.
//! - `POST /api/v1/admin/libraries/{id}/rename`: does a plan.

mod facts;
pub(crate) mod plan;
mod samples;
pub mod store;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use self::plan::{Item, Proposal, Status};
use self::store::Store;
use crate::catalog::libraries::{can_delete_files, Busy, Invalidator};
use crate::catalog::Store as Catalog;
use crate::naming::{Config, FormatKind, Limits};
use crate::platform::api::{self, Failure};
use crate::release::{CustomFormat, Quality};
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

/// How long a plan can be applied after its preview.
const PLAN_TTL: Duration = Duration::from_secs(600);

/// Plans kept at once; the oldest goes when a new one would pass it.
const MAX_PLANS: usize = 16;

struct StoredPlan {
    library_id: String,
    items: Vec<Item>,
    made: Instant,
}

/// Serves the naming routes.
pub struct Handler {
    store: Store,
    quality: crate::admin::quality::store::Store,
    catalog: Arc<Catalog>,
    busy: Option<Arc<dyn Busy>>,
    invalidator: Option<Arc<dyn Invalidator>>,
    plans: Mutex<HashMap<String, StoredPlan>>,
}

impl Handler {
    /// A handler reading the library from `catalog`.
    pub fn new(
        store: Store,
        quality: crate::admin::quality::store::Store,
        catalog: Arc<Catalog>,
    ) -> Handler {
        Handler {
            store,
            quality,
            catalog,
            busy: None,
            invalidator: None,
            plans: Mutex::new(HashMap::new()),
        }
    }

    /// Refuses a rename while a scan or refresh of the library is queued,
    /// running or paused.
    pub fn with_busy(mut self, busy: Option<Arc<dyn Busy>>) -> Handler {
        self.busy = busy;
        self
    }

    /// Drops vod's cache for a file that moved.
    pub fn with_invalidator(mut self, invalidator: Option<Arc<dyn Invalidator>>) -> Handler {
        self.invalidator = invalidator;
        self
    }

    /// Registers the routes on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        macro_rules! route {
            ($pattern:literal, $method:ident) => {{
                let h = Arc::clone(&handler);
                add(mux, $pattern, Level::Admin, move |request| {
                    let h = Arc::clone(&h);
                    async move { api::finish(h.$method(request).await) }
                });
            }};
        }
        route!("GET /api/v1/admin/naming", get_config);
        route!("PUT /api/v1/admin/naming", put_config);
        route!("POST /api/v1/admin/naming/test", test_names);
        route!(
            "POST /api/v1/admin/libraries/{id}/rename-preview",
            rename_preview
        );
        route!("POST /api/v1/admin/libraries/{id}/rename", rename);
    }
}

fn internal(error: impl std::error::Error + Send + Sync + 'static) -> Failure {
    Failure::internal(error)
}

fn library_error(error: crate::catalog::Error) -> Failure {
    match error {
        crate::catalog::Error::NotFound => {
            api::not_found("library", "", "library not found").into()
        }
        other => Failure::internal(other),
    }
}

fn id_param(request: &Request) -> String {
    crate::http::path_value(request.extensions(), "id")
        .unwrap_or_default()
        .to_string()
}

/// The tokens each kind of format accepts.
#[derive(Serialize)]
struct Tokens {
    movie_file: &'static [&'static str],
    movie_folder: &'static [&'static str],
    episode_file: &'static [&'static str],
    series_folder: &'static [&'static str],
    season_folder: &'static [&'static str],
}

#[derive(Serialize)]
struct ConfigBody<'a> {
    #[serde(flatten)]
    config: &'a Config,
    tokens: Tokens,
}

fn tokens() -> Tokens {
    Tokens {
        movie_file: crate::naming::known_tokens(FormatKind::MovieFile),
        movie_folder: crate::naming::known_tokens(FormatKind::MovieFolder),
        episode_file: crate::naming::known_tokens(FormatKind::EpisodeFile),
        series_folder: crate::naming::known_tokens(FormatKind::SeriesFolder),
        season_folder: crate::naming::known_tokens(FormatKind::SeasonFolder),
    }
}

fn config_response(config: &Config) -> Response {
    api::write_json(
        StatusCode::OK,
        &ConfigBody {
            config,
            tokens: tokens(),
        },
    )
}

/// A config that breaks a rule is a 400 `invalid_naming` whose
/// `details.violations` list each field and the apps' message.
fn check(config: &Config) -> Result<(), Failure> {
    let violations = config.validate();
    if violations.is_empty() {
        return Ok(());
    }
    let list: Vec<_> = violations
        .iter()
        .map(|v| serde_json::json!({ "field": v.field, "message": v.message }))
        .collect();
    Err(
        api::bad_request(api::ErrorCode::InvalidNaming, violations[0].message.clone())
            .with_details(serde_json::json!({ "violations": list }))
            .into(),
    )
}

impl Handler {
    async fn get_config(&self, _request: Request) -> Result<Response, Failure> {
        let config = self.store.get().await.map_err(internal)?;
        Ok(config_response(&config))
    }

    async fn put_config(&self, request: Request) -> Result<Response, Failure> {
        let config: Config = api::decode_json(request).await?;
        check(&config)?;
        self.store
            .put(&config, Timestamp::now())
            .await
            .map_err(internal)?;
        Ok(config_response(&config))
    }

    /// The saved custom formats, and the titles set for qualities.
    async fn name_sources(&self) -> Result<(Vec<CustomFormat>, HashMap<Quality, String>), Failure> {
        let formats = self
            .quality
            .list_formats()
            .await
            .map_err(internal)?
            .into_iter()
            .map(|f| f.format)
            .collect();
        let titles = self.quality.titles().await.map_err(internal)?;
        Ok((formats, titles))
    }
}

/// The body of `POST /naming/test`. With neither id, the built-in samples are
/// used.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TestBody {
    config: Option<Config>,
    movie_id: Option<String>,
    episode_id: Option<String>,
}

impl Handler {
    async fn test_names(&self, request: Request) -> Result<Response, Failure> {
        let body: TestBody = api::decode_json(request).await?;
        let config = match body.config {
            Some(config) => {
                check(&config)?;
                config
            }
            None => self.store.get().await.map_err(internal)?,
        };
        let (formats, titles) = self.name_sources().await?;
        let formats = facts::Formats::new(&formats);
        let limits = Limits::default();
        let mut names = samples::Names::default();
        match (&body.movie_id, &body.episode_id) {
            (None, None) => names = samples::names(&config, &limits),
            (Some(movie_id), _) => {
                let movie = self
                    .catalog
                    .get_movie(movie_id)
                    .await
                    .map_err(library_error)?;
                let ids = self
                    .catalog
                    .external_ids("movie", &movie.id)
                    .await
                    .map_err(library_error)?;
                let info = facts::movie_info(&movie, &ids);
                let files = self
                    .catalog
                    .list_movie_files(&movie.id)
                    .await
                    .map_err(library_error)?;
                if let Some(file) = files.first() {
                    let tracks = self
                        .catalog
                        .list_tracks(&file.id)
                        .await
                        .map_err(library_error)?;
                    let file_info = facts::file_info(file, &tracks, &titles, &formats);
                    names.movie_file = Some(config.movie_file_name(&info, &file_info));
                }
                names.movie_folder = Some(config.movie_folder_name(&info));
            }
            (None, Some(episode_id)) => {
                let episode = self
                    .catalog
                    .get_episode(episode_id)
                    .await
                    .map_err(library_error)?;
                let series = self
                    .catalog
                    .get_series(&episode.series_id)
                    .await
                    .map_err(library_error)?;
                let season = self
                    .catalog
                    .get_season(&episode.season_id)
                    .await
                    .map_err(library_error)?;
                let ids = self
                    .catalog
                    .external_ids("series", &series.id)
                    .await
                    .map_err(library_error)?;
                let series_info = facts::series_info(&series, &ids);
                let episode_info = facts::episode_info(season.number, &episode);
                let files = self
                    .catalog
                    .list_episode_files(&episode.id)
                    .await
                    .map_err(library_error)?;
                if let Some(file) = files.first() {
                    let tracks = self
                        .catalog
                        .list_tracks(&file.id)
                        .await
                        .map_err(library_error)?;
                    let file_info = facts::file_info(file, &tracks, &titles, &formats);
                    names.episode_file = config
                        .episode_file_name(
                            &series_info,
                            std::slice::from_ref(&episode_info),
                            &file_info,
                            0,
                            &limits,
                        )
                        .ok();
                }
                names.series_folder = Some(config.series_folder_name(&series_info));
                names.season_folder = Some(config.season_folder_name(
                    &series_info,
                    episode_info.season,
                    Some(season.title.as_str()).filter(|t| !t.is_empty()),
                ));
            }
        }
        Ok(api::write_json(StatusCode::OK, &names))
    }
}

/// The body of `rename-preview`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PreviewBody {
    /// Also move files into the folders the folder formats make. Without it
    /// every file keeps its folder, as in Sonarr's and Radarr's rename.
    folders: bool,
}

#[derive(Serialize)]
struct Counts {
    #[serde(rename = "move")]
    moves: usize,
    unchanged: usize,
    collision: usize,
    too_long: usize,
    missing_metadata: usize,
    #[serde(rename = "unsafe")]
    unsafe_path: usize,
}

#[derive(Serialize)]
struct PreviewResponse<'a> {
    plan_id: &'a str,
    library_id: &'a str,
    folders: bool,
    counts: Counts,
    /// Every file that is not already named right.
    items: &'a [Item],
}

fn counts(items: &[Item]) -> Counts {
    let of = |s: Status| items.iter().filter(|i| i.status == s).count();
    Counts {
        moves: of(Status::Move),
        unchanged: of(Status::Unchanged),
        collision: of(Status::Collision),
        too_long: of(Status::TooLong),
        missing_metadata: of(Status::MissingMetadata),
        unsafe_path: of(Status::Unsafe),
    }
}

fn parent(rel: &str) -> &str {
    rel.rfind('/').map(|i| &rel[..i]).unwrap_or("")
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

impl Handler {
    async fn rename_preview(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        // The body is optional: no body, or one that does not parse, is the
        // defaults.
        let body: PreviewBody = api::decode_json(request).await.unwrap_or_default();
        let library = self.catalog.get_library(&id).await.map_err(library_error)?;
        let config = self.store.get().await.map_err(internal)?;
        let (formats, titles) = self.name_sources().await?;
        let formats = facts::Formats::new(&formats);
        let limits = Limits::default();
        let mut proposals = Vec::new();
        if library.kind == "movies" {
            for movie in self.catalog.list_movies(&id).await.map_err(library_error)? {
                let ids = self
                    .catalog
                    .external_ids("movie", &movie.id)
                    .await
                    .map_err(library_error)?;
                let info = facts::movie_info(&movie, &ids);
                let files = self
                    .catalog
                    .list_movie_files(&movie.id)
                    .await
                    .map_err(library_error)?;
                for file in files {
                    let tracks = self
                        .catalog
                        .list_tracks(&file.id)
                        .await
                        .map_err(library_error)?;
                    let file_info = facts::file_info(&file, &tracks, &titles, &formats);
                    let name = config.movie_file_name(&info, &file_info);
                    let to = (!name.is_empty()).then(|| {
                        let dir = if body.folders {
                            config.movie_folder_name(&info)
                        } else {
                            parent(&file.rel_path).to_string()
                        };
                        join(&dir, &format!("{name}{}", file_info.extension))
                    });
                    proposals.push(Proposal {
                        file_id: file.id,
                        from: file.rel_path,
                        to,
                    });
                }
            }
        } else {
            for series in self.catalog.list_series(&id).await.map_err(library_error)? {
                let ids = self
                    .catalog
                    .external_ids("series", &series.id)
                    .await
                    .map_err(library_error)?;
                let series_info = facts::series_info(&series, &ids);
                for season in self
                    .catalog
                    .list_seasons(&series.id)
                    .await
                    .map_err(library_error)?
                {
                    let title = Some(season.title.as_str()).filter(|t| !t.is_empty());
                    for episode in self
                        .catalog
                        .list_episodes(&season.id)
                        .await
                        .map_err(library_error)?
                    {
                        let episode_info = facts::episode_info(season.number, &episode);
                        let files = self
                            .catalog
                            .list_episode_files(&episode.id)
                            .await
                            .map_err(library_error)?;
                        for file in files {
                            let tracks = self
                                .catalog
                                .list_tracks(&file.id)
                                .await
                                .map_err(library_error)?;
                            let file_info = facts::file_info(&file, &tracks, &titles, &formats);
                            let to = config
                                .episode_file_name(
                                    &series_info,
                                    std::slice::from_ref(&episode_info),
                                    &file_info,
                                    0,
                                    &limits,
                                )
                                .ok()
                                .filter(|name| !name.is_empty())
                                .map(|name| {
                                    let dir = if body.folders {
                                        join(
                                            &config.series_folder_name(&series_info),
                                            &config.season_folder_name(
                                                &series_info,
                                                episode_info.season,
                                                title,
                                            ),
                                        )
                                    } else {
                                        parent(&file.rel_path).to_string()
                                    };
                                    join(&dir, &format!("{name}{}", file_info.extension))
                                });
                            proposals.push(Proposal {
                                file_id: file.id,
                                from: file.rel_path,
                                to,
                            });
                        }
                    }
                }
            }
        }
        let root = library.root_path.clone();
        let items = tokio::task::spawn_blocking(move || {
            plan::classify(Path::new(&root), proposals, &limits)
        })
        .await
        .map_err(|e| internal(JoinFailed(e.to_string())))?;
        let summary = counts(&items);
        let shown: Vec<Item> = items
            .into_iter()
            .filter(|i| i.status != Status::Unchanged)
            .collect();
        let plan_id = crate::catalog::new_id();
        {
            let mut plans = self.plans.lock().expect("plans lock");
            plans.retain(|_, p| p.made.elapsed() < PLAN_TTL);
            while plans.len() >= MAX_PLANS {
                let oldest = plans
                    .iter()
                    .min_by_key(|(_, p)| p.made)
                    .map(|(id, _)| id.clone());
                match oldest {
                    Some(oldest) => plans.remove(&oldest),
                    None => break,
                };
            }
            plans.insert(
                plan_id.clone(),
                StoredPlan {
                    library_id: id.clone(),
                    items: shown.clone(),
                    made: Instant::now(),
                },
            );
        }
        Ok(api::write_json(
            StatusCode::OK,
            &PreviewResponse {
                plan_id: &plan_id,
                library_id: &id,
                folders: body.folders,
                counts: summary,
                items: &shown,
            },
        ))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("rename: {0}")]
struct JoinFailed(String);

/// The body of `rename`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameBody {
    plan_id: String,
}

/// What happened to one file.
#[derive(Debug, Serialize)]
struct Outcome {
    file_id: String,
    from: String,
    to: String,
    /// `moved`, `changed` (the file or its row changed since the preview) or
    /// `failed`.
    result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct RenameResponse {
    moved: usize,
    changed: usize,
    failed: usize,
    results: Vec<Outcome>,
}

impl Handler {
    async fn rename(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let body: RenameBody = api::decode_json(request).await?;
        let plan = {
            let mut plans = self.plans.lock().expect("plans lock");
            plans.retain(|_, p| p.made.elapsed() < PLAN_TTL);
            match plans.get(&body.plan_id) {
                Some(p) if p.library_id == id => plans.remove(&body.plan_id),
                _ => None,
            }
        };
        let Some(plan) = plan else {
            return Err(api::not_found(
                "rename_plan",
                &body.plan_id,
                "no such plan, or it is too old: preview again",
            )
            .into());
        };
        let library = self.catalog.get_library(&id).await.map_err(library_error)?;
        if let Some(busy) = &self.busy {
            if busy.busy(&id).await {
                return Err(api::conflict(
                    api::ErrorCode::LibraryBusy,
                    "a scan or metadata refresh is queued, running or paused",
                )
                .into());
            }
        }
        if !can_delete_files(&library.root_path) {
            return Err(api::error(
                api::ErrorCode::FilesNotWritable,
                "the server cannot write to the library's folder, so it cannot rename its files",
            )
            .into());
        }
        let root = std::path::PathBuf::from(&library.root_path);
        let mut response = RenameResponse {
            moved: 0,
            changed: 0,
            failed: 0,
            results: Vec::new(),
        };
        for item in plan.items.into_iter().filter(|i| i.status == Status::Move) {
            let outcome = self.apply_one(&root, &item).await;
            match outcome.result {
                "moved" => response.moved += 1,
                "changed" => response.changed += 1,
                _ => response.failed += 1,
            }
            response.results.push(outcome);
        }
        Ok(api::write_json(StatusCode::OK, &response))
    }

    /// Moves one file and its row; puts the file back if the row cannot follow.
    async fn apply_one(&self, root: &Path, item: &Item) -> Outcome {
        let outcome = |result, error: Option<String>| Outcome {
            file_id: item.file_id.clone(),
            from: item.from.clone(),
            to: item.to.clone(),
            result,
            error,
        };
        match self.catalog.get_video_file(&item.file_id).await {
            Ok(file) if file.rel_path == item.from && file.removed_at.0 == 0 => {
                // A file whose size is not the scanned size changed on disk
                // after the preview: the next scan decides, not a rename.
                // A marker is compared by its stream size, as the scan recorded it.
                let on_disk = root.join(&item.from);
                let size = tokio::task::spawn_blocking(move || {
                    std::fs::metadata(&on_disk)
                        .ok()
                        .map(|meta| crate::storage::stream::recorded_size(&on_disk, &meta))
                })
                .await
                .ok()
                .flatten();
                if let Some(size) = size {
                    if file.size >= 0 && size as i64 != file.size {
                        return outcome("changed", None);
                    }
                }
            }
            Ok(_) | Err(crate::catalog::Error::NotFound) => return outcome("changed", None),
            Err(e) => return outcome("failed", Some(e.to_string())),
        }
        let (r, from, to) = (root.to_path_buf(), item.from.clone(), item.to.clone());
        let moved = tokio::task::spawn_blocking(move || plan::move_file(&r, &from, &to)).await;
        match moved {
            Ok(Ok(())) => {}
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return outcome("changed", None)
            }
            Ok(Err(e)) => return outcome("failed", Some(e.to_string())),
            Err(e) => return outcome("failed", Some(e.to_string())),
        }
        let saved = self
            .catalog
            .rename_video_file(&item.file_id, &item.from, &item.to)
            .await;
        if !matches!(saved, Ok(true)) {
            let (r, from, to) = (root.to_path_buf(), item.to.clone(), item.from.clone());
            let _ = tokio::task::spawn_blocking(move || plan::move_file(&r, &from, &to)).await;
            let why = match saved {
                Err(e) => e.to_string(),
                _ => "the file's record changed".to_string(),
            };
            return outcome("failed", Some(why));
        }
        crate::catalog::history::file_renamed_by_id(
            self.catalog.db(),
            &item.file_id,
            &item.from,
            &item.to,
        )
        .await;
        if let Some(invalidator) = &self.invalidator {
            invalidator.invalidate(&item.file_id).await;
        }
        let (r, extras, from) = (root.to_path_buf(), item.extras.clone(), item.from.clone());
        let _ = tokio::task::spawn_blocking(move || {
            for extra in &extras {
                if let Err(e) = plan::move_file(&r, &extra.from, &extra.to) {
                    tracing::warn!(from = %extra.from, to = %extra.to, error = %e, "naming: move extra file");
                }
            }
            plan::prune_empty(&r, &from)
        })
        .await;
        outcome("moved", None)
    }
}
