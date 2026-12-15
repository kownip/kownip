//! The admin segment routes:
//!
//! - `GET /api/v1/admin/segments/files/{id}`: a file's resolved segments,
//!   every source's candidates (stale ones flagged) and its locked kinds.
//! - `GET .../files/{id}/frames?start_ms&len_ms&count`: a JPEG strip of
//!   pictures of a stretch of the file, for the times editor.
//! - `PUT .../files/{id}/{kind}`: set a kind's spans by hand (locks it).
//! - `POST .../files/{id}/{kind}/lock`: keep the kind's current segments.
//! - `DELETE .../files/{id}/{kind}`: drop the manual spans and the lock, so
//!   the sources decide again.
//! - `POST .../files/{id}/resolve`: resolve the file again from its
//!   candidates.
//! - `GET .../series/{id}`: every episode file of a series with its segments.
//! - `GET .../scope`, `PUT .../scope/libraries/{id}`,
//!   `PUT .../scope/series/{id}`: what detection reads, and the daily budget.
//! - `POST .../detect`: "detect now" on a series, season, movie or file; answers the
//!   job (progress at `GET /api/v1/jobs/{id}`).
//!
//! Players read segments through the playback start and
//! `GET /api/v1/items/{id}/segments` (`playback::start`).

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use moss_catalog::tables::TitleTable;
use moss_platform::api::{self, Expected, Failure, Got, Invalid, Level};
use moss_platform::db::Db;
use moss_platform::identity::CurrentUser;
use moss_platform::timestamp::Timestamp;

use super::detect;
use super::scope::{self, LibraryMode};
use super::store::{self, Span};
use super::tasks::{Target, Tasks};
use super::{content_key, Kind, Segment};

/// A failure the client sees only as a 500.
#[derive(Debug, thiserror::Error)]
#[error("segments: {0}")]
struct HttpError(String);

fn internal(e: impl std::fmt::Display) -> Failure {
    Failure::internal(HttpError(e.to_string()))
}

/// Serves the admin segment routes.
pub struct Handler {
    db: Db,
    /// `None` when detection is off: "detect now" answers 409.
    tasks: Option<Arc<Tasks>>,
}

impl Handler {
    pub fn new(db: Db, tasks: Option<Arc<Tasks>>) -> Handler {
        Handler { db, tasks }
    }

    /// Registers the routes, all for admins.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        api::routes(mux, Arc::clone(self))
            .add("GET /api/v1/admin/segments/files/{id}", Level::Admin, file)
            .add(
                "GET /api/v1/admin/segments/files/{id}/frames",
                Level::Admin,
                frames,
            )
            .add(
                "PUT /api/v1/admin/segments/files/{id}/{kind}",
                Level::Admin,
                set_kind,
            )
            .add(
                "POST /api/v1/admin/segments/files/{id}/{kind}/lock",
                Level::Admin,
                lock,
            )
            .add(
                "DELETE /api/v1/admin/segments/files/{id}/{kind}",
                Level::Admin,
                unlock,
            )
            .add(
                "POST /api/v1/admin/segments/files/{id}/resolve",
                Level::Admin,
                resolve,
            )
            .add(
                "GET /api/v1/admin/segments/series/{id}",
                Level::Admin,
                series,
            )
            .add("GET /api/v1/admin/segments/scope", Level::Admin, get_scope)
            .add(
                "PUT /api/v1/admin/segments/scope/libraries/{id}",
                Level::Admin,
                put_library,
            )
            .add(
                "PUT /api/v1/admin/segments/scope/series/{id}",
                Level::Admin,
                put_series,
            )
            .add("POST /api/v1/admin/segments/detect", Level::Admin, detect);
    }

    fn zone(&self) -> chrono_tz::Tz {
        self.tasks
            .as_ref()
            .map(|t| t.zone())
            .unwrap_or(chrono_tz::UTC)
    }

    async fn file_info(&self, id: &str) -> Result<store::FileInfo, Failure> {
        store::file(&self.db, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| api::not_found("file", id, "file not found").into())
    }

    async fn known_series(&self, id: &str) -> Result<(), Failure> {
        self.known(TitleTable::Series, "series", id).await
    }

    /// A 404 for `resource` unless a row of `table` has `id`.
    async fn known(
        &self,
        table: TitleTable,
        resource: &'static str,
        id: &str,
    ) -> Result<(), Failure> {
        let row = self
            .db
            .query(&format!("SELECT id FROM {} WHERE id = ?", table.as_sql()))
            .bind(id)
            .fetch_optional(&self.db)
            .await
            .map_err(internal)?;
        match row {
            Some(_) => Ok(()),
            None => Err(api::not_found(resource, id, format!("{resource} not found")).into()),
        }
    }

    async fn file_view(&self, id: &str) -> Result<FileJson, Failure> {
        let info = self.file_info(id).await?;
        let key = info.content_key();
        let current = |k: &str| key.as_deref() == Some(k);
        let segments = store::segments(&self.db, id)
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|(k, _)| current(k))
            .map(|(_, s)| SegmentJson::from(&s))
            .collect();
        let candidates = store::candidates(&self.db, id)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|c| CandidateJson {
                source: c.candidate.source.as_str(),
                kind: c.candidate.kind.as_str(),
                start_ms: c.candidate.start_ms,
                end_ms: c.candidate.end_ms,
                is_final: c.candidate.is_final,
                confidence: c.candidate.confidence,
                stale: !current(&c.content_key),
                detail: c
                    .candidate
                    .detail
                    .as_deref()
                    .and_then(|d| serde_json::from_str(d).ok()),
            })
            .collect();
        let locked_kinds = match &key {
            Some(k) => store::locked_kinds(&self.db, id, k)
                .await
                .map_err(internal)?
                .into_iter()
                .map(Kind::as_str)
                .collect(),
            None => Vec::new(),
        };
        Ok(FileJson {
            file_id: id.to_string(),
            duration_ms: info.duration_ms,
            content_key: info.duration_ms.map(|d| content_key(info.size, d)),
            segments,
            candidates,
            locked_kinds,
        })
    }
}

async fn file(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Result<Response, Failure> {
    Ok(api::write_json(StatusCode::OK, &h.file_view(&id).await?))
}

/// The longest stretch one strip covers.
const MAX_STRIP_MS: i64 = 1_200_000;

async fn frames(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let start_ms = ms_param(&request, "start_ms")?;
    let len_ms = ms_param(&request, "len_ms")?;
    let count = ms_param(&request, "count")?;
    let info = h.file_info(&id).await?;
    let Some(duration) = info.duration_ms else {
        return Err(not_probed(&id));
    };
    if start_ms >= duration {
        return Err(bad_ms("start_ms", "start_ms is past the end of the file"));
    }
    if !(100..=MAX_STRIP_MS).contains(&len_ms) {
        return Err(bad_ms(
            "len_ms",
            format!("len_ms is not 100 to {MAX_STRIP_MS}"),
        ));
    }
    if !(1..=i64::from(detect::frames::MAX_TILES)).contains(&count) {
        return Err(bad_ms(
            "count",
            format!("count is not 1 to {}", detect::frames::MAX_TILES),
        ));
    }
    let Some(tasks) = &h.tasks else {
        return Err(detection_off());
    };
    let window = detect::Window {
        kind: detect::WindowKind::Intro,
        start_ms,
        len_ms: len_ms.min(duration - start_ms),
    };
    let strip = tasks
        .frames(std::path::Path::new(&info.path), window, count as u32)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, path = %info.path, "segments: pictures not read");
            api::conflict(
                crate::codes::FRAMES_UNREADABLE,
                format!("the pictures of file {id} cannot be read"),
            )
        })?;
    let mut response = Response::new(axum::body::Body::from(strip));
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("image/jpeg"),
    );
    // Only the file's bytes decide the picture; the page asks again for a new file.
    response.headers_mut().insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(response)
}

/// A needed query parameter that counts ms from 0.
fn ms_param(request: &Request, name: &'static str) -> Result<i64, Failure> {
    api::query::query_param(request, name)?
        .and_then(|raw| raw.parse().ok())
        .filter(|ms| *ms >= 0)
        .ok_or_else(|| bad_ms(name, format!("{name} is not a number of ms")))
}

fn bad_ms(field: &'static str, message: impl Into<String>) -> Failure {
    Invalid::new(field, Expected::Integer, Got::Invalid)
        .error(crate::codes::INVALID_SEGMENTS, message)
        .into()
}

async fn set_kind(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(FileKind { id, kind }): Path<FileKind>,
    request: Request,
) -> Result<Response, Failure> {
    let kind = parse_kind(&kind)?;
    let body: SetBody = api::decode_json(request).await?;
    let info = h.file_info(&id).await?;
    let Some(duration) = info.duration_ms else {
        return Err(not_probed(&id));
    };
    let spans: Vec<Span> = body
        .spans
        .iter()
        .map(|s| Span {
            start_ms: s.start_ms,
            end_ms: s.end_ms,
            is_final: s.is_final,
        })
        .collect();
    if let Err(message) = store::check_spans(&spans, duration) {
        return Err(Invalid::new("spans", Expected::List, Got::Invalid)
            .error(crate::codes::INVALID_SEGMENTS, message)
            .into());
    }
    store::set_manual(&h.db, &id, kind, &spans, &user.id)
        .await
        .map_err(internal)?
        .ok_or_else(|| not_probed(&id))?;
    Ok(api::write_json(StatusCode::OK, &h.file_view(&id).await?))
}

async fn lock(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(FileKind { id, kind }): Path<FileKind>,
) -> Result<Response, Failure> {
    let kind = parse_kind(&kind)?;
    h.file_info(&id).await?;
    store::lock(&h.db, &id, kind, &user.id)
        .await
        .map_err(internal)?
        .ok_or_else(|| not_probed(&id))?;
    Ok(api::write_json(StatusCode::OK, &h.file_view(&id).await?))
}

async fn unlock(
    State(h): State<Arc<Handler>>,
    Path(FileKind { id, kind }): Path<FileKind>,
) -> Result<Response, Failure> {
    let kind = parse_kind(&kind)?;
    h.file_info(&id).await?;
    store::unlock(&h.db, &id, kind).await.map_err(internal)?;
    Ok(api::write_json(StatusCode::OK, &h.file_view(&id).await?))
}

async fn resolve(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    h.file_info(&id).await?;
    store::resolve_file(&h.db, &id).await.map_err(internal)?;
    Ok(api::write_json(StatusCode::OK, &h.file_view(&id).await?))
}

async fn series(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    h.known_series(&id).await?;
    let files = store::series_season_files(&h.db, &id)
        .await
        .map_err(internal)?;
    let mut episodes = Vec::with_capacity(files.len());
    for f in &files {
        let key = f.content_key();
        let segments = store::segments(&h.db, &f.file.file_id)
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|(k, _)| *k == key)
            .map(|(_, s)| SegmentJson::from(&s))
            .collect();
        let locked = store::locked_kinds(&h.db, &f.file.file_id, &key)
            .await
            .map_err(internal)?
            .into_iter()
            .map(Kind::as_str)
            .collect();
        episodes.push(EpisodeJson {
            season_id: f.season_id.clone(),
            episode_id: f.episode_id.clone(),
            episode: f.episode,
            file_id: f.file.file_id.clone(),
            duration_ms: f.file.duration_ms,
            segments,
            locked_kinds: locked,
        });
    }
    Ok(api::write_json(
        StatusCode::OK,
        &SeriesJson {
            series_id: id,
            episodes,
        },
    ))
}

async fn get_scope(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let scope = scope::load(&h.db).await.map_err(internal)?;
    let libraries = store::segment_libraries(&h.db).await.map_err(internal)?;
    let day = scope::today(h.zone(), Timestamp::now());
    let mut out = ScopeJson::default();
    for (id, kind) in libraries {
        let lib = scope.library(&id);
        let read_today = scope::bytes_read(&h.db, &id, &day)
            .await
            .map_err(internal)?;
        out.libraries.push(LibraryJson {
            library_id: id,
            kind,
            mode: lib.mode.as_str(),
            since: lib.since,
            budget_bytes: lib.budget_bytes,
            read_today_bytes: read_today,
        });
    }
    let mut series: Vec<_> = scope.series.into_iter().collect();
    series.sort();
    out.series = series
        .into_iter()
        .map(|(series_id, include)| SeriesScopeJson {
            series_id,
            include: Some(include),
        })
        .collect();
    Ok(api::write_json(StatusCode::OK, &out))
}

async fn put_library(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: LibraryBody = api::decode_json(request).await?;
    let Some(mode) = LibraryMode::parse(&body.mode) else {
        return Err(Invalid::new("mode", Expected::OneOf, Got::Unknown)
            .allowed(["off", "new", "all"])
            .error(
                crate::codes::INVALID_SEGMENTS,
                "mode is not off, new or all",
            )
            .into());
    };
    if body.budget_bytes.is_some_and(|b| b <= 0) {
        return Err(
            Invalid::new("budget_bytes", Expected::Integer, Got::OutOfRange)
                .min(1)
                .error(
                    crate::codes::INVALID_SEGMENTS,
                    "budget_bytes must be positive or null",
                )
                .into(),
        );
    }
    let libraries = store::segment_libraries(&h.db).await.map_err(internal)?;
    let Some((_, kind)) = libraries.into_iter().find(|(l, _)| *l == id) else {
        return Err(api::not_found("library", &id, "shows or movies library not found").into());
    };
    let lib = scope::set_library(&h.db, &id, mode, body.budget_bytes)
        .await
        .map_err(internal)?;
    let day = scope::today(h.zone(), Timestamp::now());
    let read_today = scope::bytes_read(&h.db, &id, &day)
        .await
        .map_err(internal)?;
    Ok(api::write_json(
        StatusCode::OK,
        &LibraryJson {
            library_id: id,
            kind,
            mode: lib.mode.as_str(),
            since: lib.since,
            budget_bytes: lib.budget_bytes,
            read_today_bytes: read_today,
        },
    ))
}

async fn put_series(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: SeriesBody = api::decode_json(request).await?;
    // The entry of a series that is gone can still be cleared.
    if body.include.is_some() {
        h.known_series(&id).await?;
    }
    scope::set_series(&h.db, &id, body.include)
        .await
        .map_err(internal)?;
    Ok(api::write_json(
        StatusCode::OK,
        &SeriesScopeJson {
            series_id: id,
            include: body.include,
        },
    ))
}

async fn detect(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    let body: DetectBody = api::decode_json(request).await?;
    let Some(tasks) = &h.tasks else {
        return Err(detection_off());
    };
    let target = match body.kind.as_str() {
        "series" => Target::Series(body.id),
        "season" => Target::Season(body.id),
        "movie" => Target::Movie(body.id),
        "file" => Target::File(body.id),
        _ => {
            return Err(Invalid::new("kind", Expected::OneOf, Got::Unknown)
                .allowed(["series", "season", "movie", "file"])
                .error(
                    api::codes::INVALID_KIND,
                    "kind is not series, season, movie or file",
                )
                .into())
        }
    };
    match &target {
        Target::Series(id) => h.known_series(id).await?,
        Target::Season(id) => h.known(TitleTable::Seasons, "season", id).await?,
        Target::Movie(id) => h.known(TitleTable::Movies, "movie", id).await?,
        Target::File(id) => h.file_info(id).await.map(drop)?,
    }
    // The job names what it runs on, as a title search does.
    let subject = store::subject(&h.db, &body.kind, target.id())
        .await
        .map_err(internal)?;
    let (job, promoted) = tasks
        .detect_now(&target, subject, &user.id)
        .await
        .map_err(internal)?;
    let location = format!("/api/v1/jobs/{}", job.id);
    let mut response = api::write_json(
        StatusCode::ACCEPTED,
        &DetectJson {
            job_id: job.id,
            promoted,
        },
    );
    if let Ok(value) = http::HeaderValue::from_str(&location) {
        response.headers_mut().insert(http::header::LOCATION, value);
    }
    Ok(response)
}

/// A kind of segments of one file.
#[derive(Deserialize)]
struct FileKind {
    id: String,
    kind: String,
}

fn parse_kind(raw: &str) -> Result<Kind, Failure> {
    Kind::parse(raw).ok_or_else(|| {
        Invalid::new("kind", Expected::OneOf, Got::Unknown)
            .allowed(Kind::ALL.map(Kind::as_str))
            .error(
                api::codes::INVALID_KIND,
                format!("unknown segment kind {raw:?}"),
            )
            .into()
    })
}

fn detection_off() -> Failure {
    api::conflict(
        crate::codes::DETECTION_OFF,
        "detection is switched off (KOWNIP_SEGMENTS_DETECT) or ffmpeg is missing",
    )
    .into()
}

fn not_probed(id: &str) -> Failure {
    api::conflict(
        crate::codes::NOT_PROBED,
        format!("file {id} has no probed duration yet"),
    )
    .into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBody {
    spans: Vec<SpanBody>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpanBody {
    start_ms: i64,
    #[serde(default)]
    end_ms: Option<i64>,
    #[serde(default, rename = "final")]
    is_final: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryBody {
    mode: String,
    #[serde(default)]
    budget_bytes: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeriesBody {
    /// `true` include, `false` exclude, `null` follow the library.
    include: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DetectBody {
    kind: String,
    id: String,
}

#[derive(Serialize)]
struct SegmentJson {
    kind: &'static str,
    start_ms: i64,
    end_ms: Option<i64>,
    #[serde(rename = "final")]
    is_final: bool,
    source: &'static str,
    confidence: f64,
    locked: bool,
}

impl From<&Segment> for SegmentJson {
    fn from(s: &Segment) -> SegmentJson {
        SegmentJson {
            kind: s.kind.as_str(),
            start_ms: s.start_ms,
            end_ms: s.end_ms,
            is_final: s.is_final,
            source: s.source.as_str(),
            confidence: s.confidence,
            locked: s.locked,
        }
    }
}

#[derive(Serialize)]
struct CandidateJson {
    source: &'static str,
    kind: &'static str,
    start_ms: i64,
    end_ms: Option<i64>,
    #[serde(rename = "final")]
    is_final: bool,
    confidence: f64,
    /// Made for an earlier version of the file (another content key).
    stale: bool,
    /// Source-specific facts, as the source stored them.
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct FileJson {
    file_id: String,
    duration_ms: Option<i64>,
    content_key: Option<String>,
    segments: Vec<SegmentJson>,
    candidates: Vec<CandidateJson>,
    locked_kinds: Vec<&'static str>,
}

#[derive(Serialize)]
struct EpisodeJson {
    season_id: String,
    episode_id: String,
    episode: i64,
    file_id: String,
    duration_ms: Option<i64>,
    segments: Vec<SegmentJson>,
    locked_kinds: Vec<&'static str>,
}

#[derive(Serialize)]
struct SeriesJson {
    series_id: String,
    episodes: Vec<EpisodeJson>,
}

#[derive(Serialize, Default)]
struct ScopeJson {
    libraries: Vec<LibraryJson>,
    series: Vec<SeriesScopeJson>,
}

#[derive(Serialize)]
struct LibraryJson {
    library_id: String,
    /// `shows` or `movies`.
    kind: String,
    mode: &'static str,
    since: Option<i64>,
    budget_bytes: Option<i64>,
    read_today_bytes: i64,
}

#[derive(Serialize)]
struct SeriesScopeJson {
    series_id: String,
    include: Option<bool>,
}

#[derive(Serialize)]
struct DetectJson {
    job_id: String,
    promoted: bool,
}
