//! The admin segment routes:
//!
//! - `GET /api/v1/admin/segments/files/{id}`: a file's resolved segments,
//!   every source's candidates (stale ones flagged) and its locked kinds.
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

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid};
use crate::platform::db::Db;
use crate::platform::identity;
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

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
        let h = Arc::clone(self);
        macro_rules! route {
            ($pattern:literal, $method:ident) => {{
                let h = Arc::clone(&h);
                add(mux, $pattern, Level::Admin, move |request| {
                    let h = Arc::clone(&h);
                    async move { api::finish(h.$method(request).await) }
                });
            }};
        }
        route!("GET /api/v1/admin/segments/files/{id}", file);
        route!("PUT /api/v1/admin/segments/files/{id}/{kind}", set_kind);
        route!("POST /api/v1/admin/segments/files/{id}/{kind}/lock", lock);
        route!("DELETE /api/v1/admin/segments/files/{id}/{kind}", unlock);
        route!("POST /api/v1/admin/segments/files/{id}/resolve", resolve);
        route!("GET /api/v1/admin/segments/series/{id}", series);
        route!("GET /api/v1/admin/segments/scope", get_scope);
        route!(
            "PUT /api/v1/admin/segments/scope/libraries/{id}",
            put_library
        );
        route!("PUT /api/v1/admin/segments/scope/series/{id}", put_series);
        route!("POST /api/v1/admin/segments/detect", detect);
    }

    async fn file(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        Ok(api::write_json(StatusCode::OK, &self.file_view(&id).await?))
    }

    async fn set_kind(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        let kind = path_kind(&request)?;
        let by = user_id(&request);
        let body: SetBody = api::decode_json(request).await?;
        let info = self.file_info(&id).await?;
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
                .error(ErrorCode::InvalidSegments, message)
                .into());
        }
        store::set_manual(&self.db, &id, kind, &spans, &by)
            .await
            .map_err(internal)?
            .ok_or_else(|| not_probed(&id))?;
        Ok(api::write_json(StatusCode::OK, &self.file_view(&id).await?))
    }

    async fn lock(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        let kind = path_kind(&request)?;
        let by = user_id(&request);
        self.file_info(&id).await?;
        store::lock(&self.db, &id, kind, &by)
            .await
            .map_err(internal)?
            .ok_or_else(|| not_probed(&id))?;
        Ok(api::write_json(StatusCode::OK, &self.file_view(&id).await?))
    }

    async fn unlock(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        let kind = path_kind(&request)?;
        self.file_info(&id).await?;
        store::unlock(&self.db, &id, kind).await.map_err(internal)?;
        Ok(api::write_json(StatusCode::OK, &self.file_view(&id).await?))
    }

    async fn resolve(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        self.file_info(&id).await?;
        store::resolve_file(&self.db, &id).await.map_err(internal)?;
        Ok(api::write_json(StatusCode::OK, &self.file_view(&id).await?))
    }

    async fn series(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        let files = store::series_season_files(&self.db, &id)
            .await
            .map_err(internal)?;
        let mut episodes = Vec::with_capacity(files.len());
        for f in &files {
            let key = f.content_key();
            let segments = store::segments(&self.db, &f.file.file_id)
                .await
                .map_err(internal)?
                .into_iter()
                .filter(|(k, _)| *k == key)
                .map(|(_, s)| SegmentJson::from(&s))
                .collect();
            let locked = store::locked_kinds(&self.db, &f.file.file_id, &key)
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

    async fn get_scope(&self, _request: Request) -> Result<Response, Failure> {
        let scope = scope::load(&self.db).await.map_err(internal)?;
        let libraries = store::segment_libraries(&self.db).await.map_err(internal)?;
        let day = scope::today(self.zone(), Timestamp::now());
        let mut out = ScopeJson::default();
        for (id, kind) in libraries {
            let lib = scope.library(&id);
            let read_today = scope::bytes_read(&self.db, &id, &day)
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

    async fn put_library(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        let body: LibraryBody = api::decode_json(request).await?;
        let Some(mode) = LibraryMode::parse(&body.mode) else {
            return Err(Invalid::new("mode", Expected::OneOf, Got::Unknown)
                .allowed(["off", "new", "all"])
                .error(ErrorCode::InvalidSegments, "mode is not off, new or all")
                .into());
        };
        if body.budget_bytes.is_some_and(|b| b <= 0) {
            return Err(
                Invalid::new("budget_bytes", Expected::Integer, Got::OutOfRange)
                    .min(1)
                    .error(
                        ErrorCode::InvalidSegments,
                        "budget_bytes must be positive or null",
                    )
                    .into(),
            );
        }
        let libraries = store::segment_libraries(&self.db).await.map_err(internal)?;
        let Some((_, kind)) = libraries.into_iter().find(|(l, _)| *l == id) else {
            return Err(api::not_found("library", &id, "shows or movies library not found").into());
        };
        let lib = scope::set_library(&self.db, &id, mode, body.budget_bytes)
            .await
            .map_err(internal)?;
        let day = scope::today(self.zone(), Timestamp::now());
        let read_today = scope::bytes_read(&self.db, &id, &day)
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

    async fn put_series(&self, request: Request) -> Result<Response, Failure> {
        let id = path(&request, "id");
        let body: SeriesBody = api::decode_json(request).await?;
        scope::set_series(&self.db, &id, body.include)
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

    async fn detect(&self, request: Request) -> Result<Response, Failure> {
        let by = user_id(&request);
        let body: DetectBody = api::decode_json(request).await?;
        let Some(tasks) = &self.tasks else {
            return Err(api::conflict(
                ErrorCode::DetectionOff,
                "detection is switched off (KOWNIP_SEGMENTS_DETECT) or ffmpeg is missing",
            )
            .into());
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
                        ErrorCode::InvalidKind,
                        "kind is not series, season, movie or file",
                    )
                    .into())
            }
        };
        let (job, promoted) = tasks.detect_now(&target, &by).await.map_err(internal)?;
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

fn path(request: &Request, name: &str) -> String {
    crate::http::path_value(request.extensions(), name)
        .unwrap_or_default()
        .to_string()
}

fn path_kind(request: &Request) -> Result<Kind, Failure> {
    let raw = path(request, "kind");
    Kind::parse(&raw).ok_or_else(|| {
        Invalid::new("kind", Expected::OneOf, Got::Unknown)
            .allowed(Kind::ALL.map(Kind::as_str))
            .error(
                ErrorCode::InvalidKind,
                format!("unknown segment kind {raw:?}"),
            )
            .into()
    })
}

fn user_id(request: &Request) -> String {
    identity::user_from(request.extensions())
        .map(|u| u.id.clone())
        .unwrap_or_default()
}

fn not_probed(id: &str) -> Failure {
    api::conflict(
        ErrorCode::NotProbed,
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
