//! Searching from the title page (`docs/title-management.md`, section 6):
//!
//! - `POST /api/v1/admin/series/{id}/search`, `/movies/{id}/search`: start
//!   a `title-search` job (202) that searches every wanted item.
//! - `POST /api/v1/admin/episodes/{id}/search`: search one episode now and
//!   answer what came of it (200).
//! - `POST /api/v1/admin/episodes/{id}/release-search`,
//!   `/movies/{id}/release-search`: the administrator's release search with
//!   the input filled from the title.

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{id_param, not_found, Handler};
use crate::acquisition::titles::{Error, OutcomeKind, Reason, TitleKind};
use crate::admin::acquisition::{grab_failure, grab_view, release_search_response, GrabView};
use crate::admin::jobsapi::StartedJson;
use crate::platform::api::{self, ErrorCode, Failure};
use crate::platform::identity;

/// What `POST /admin/episodes/{id}/search` answers.
#[derive(Serialize)]
struct EpisodeSearchBody<'a> {
    outcome: OutcomeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    grab: Option<GrabView<'a>>,
    reasons: &'a [Reason],
    releases_found: usize,
    indexers_asked: usize,
}

fn search_failure<'a>(kind: &'static str, id: &'a str) -> impl Fn(Error) -> Failure + 'a {
    move |e| match e {
        Error::NotFound => not_found(kind, id),
        Error::NoProfile => api::conflict(
            ErrorCode::NoProfile,
            "no quality profile exists to judge releases; create one first",
        )
        .into(),
        Error::Grab(e, protocol) => grab_failure(e, protocol),
        e @ Error::Store(_) => Failure::internal(e),
    }
}

fn no_search() -> Failure {
    api::Error::new(
        ErrorCode::NotImplemented,
        "title searches are not configured on this server",
    )
    .into()
}

impl Handler {
    /// `POST /admin/{series,movies}/{id}/search`.
    pub(super) async fn start_search(
        &self,
        request: Request,
        kind: TitleKind,
    ) -> Result<Response, Failure> {
        let id = id_param(&request);
        let resource = match kind {
            TitleKind::Series => "series",
            TitleKind::Movie => "movie",
        };
        let (Some(search), Some(starter)) = (&self.search, &self.starter) else {
            return Err(no_search());
        };
        let subject = search
            .check(kind, &id)
            .await
            .map_err(search_failure(resource, &id))?;
        let created_by = identity::user_from(request.extensions())
            .map(|u| u.id.clone())
            .unwrap_or_default();
        let (job, promoted) = starter
            .start(kind, &id, &subject, &created_by)
            .await
            .map_err(Failure::internal)?;
        let job = crate::admin::jobsapi::Handler::new(starter.scheduler().clone())
            .job(&job)
            .await?;
        let location = format!("/api/v1/jobs/{}", job.id);
        let mut response = api::write_json(StatusCode::ACCEPTED, &StartedJson { job, promoted });
        if let Ok(value) = http::HeaderValue::from_str(&location) {
            response.headers_mut().insert(http::header::LOCATION, value);
        }
        Ok(response)
    }

    /// `POST /admin/episodes/{id}/search`.
    pub(super) async fn search_episode(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let Some(search) = &self.search else {
            return Err(no_search());
        };
        let outcome = search
            .search_episode(&id)
            .await
            .map_err(search_failure("episode", &id))?;
        Ok(api::write_json(
            StatusCode::OK,
            &EpisodeSearchBody {
                outcome: outcome.kind,
                grab: outcome.grab.as_ref().map(grab_view),
                reasons: &outcome.reasons,
                releases_found: outcome.releases,
                indexers_asked: outcome.indexers_asked,
            },
        ))
    }

    /// `POST /admin/{episodes,movies}/{id}/release-search`.
    pub(super) async fn release_search(
        &self,
        request: Request,
        kind: TitleKind,
    ) -> Result<Response, Failure> {
        let id = id_param(&request);
        let Some(search) = &self.search else {
            return Err(no_search());
        };
        let options = release_search_options(request).await?;
        let mut input = match kind {
            TitleKind::Series => search
                .episode_input(&id)
                .await
                .map_err(search_failure("episode", &id))?,
            TitleKind::Movie => search
                .movie_input(&id)
                .await
                .map_err(search_failure("movie", &id))?,
        };
        input.refresh = options.refresh;
        release_search_response(search.searcher(), &input).await
    }
}

/// The optional body of `POST /admin/{episodes,movies}/{id}/release-search`
/// (`TitleReleaseSearchInput`).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseSearchOptions {
    /// Ask every indexer again, even one with cached results.
    #[serde(default)]
    refresh: bool,
}

/// Decodes the optional body; a missing or blank body is the defaults.
async fn release_search_options(request: Request) -> Result<ReleaseSearchOptions, Failure> {
    let body = api::read_request_body(request).await?;
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(ReleaseSearchOptions::default());
    }
    api::decode_json(Request::new(axum::body::Body::from(body))).await
}
