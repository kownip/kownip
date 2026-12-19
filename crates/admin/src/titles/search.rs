//! Searching from the title page (`docs/title-management.md`, section 6):
//!
//! - `POST /api/v1/admin/series/{id}/search`, `/movies/{id}/search`: start
//!   a `title-search` job (202) that searches every wanted item.
//! - `POST /api/v1/admin/episodes/{id}/search`: search one episode now and
//!   answer what came of it (200).
//! - `POST /api/v1/admin/episodes/{id}/release-search`,
//!   `/movies/{id}/release-search`: the administrator's release search with
//!   the input filled from the title.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{not_found, Handler};
use crate::acquisition::{grab_failure, grab_view, release_search_response, GrabView};
use crate::jobsapi::StartedJson;
use moss_acquisition::clients::store::ClientNames;
use moss_acquisition::holds::How;
use moss_acquisition::titles::{Error, OutcomeKind, Reason, TitleKind};
use moss_platform::api::{self, Failure};
use moss_platform::identity::CurrentUser;
use moss_platform::timestamp::Timestamp;

/// What `POST /admin/episodes/{id}/search` answers.
#[derive(Serialize)]
struct EpisodeSearchBody<'a> {
    outcome: OutcomeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    grab: Option<GrabView<'a>>,
    reasons: &'a [Reason],
    /// When a held release may be downloaded, for `held`.
    #[serde(skip_serializing_if = "Option::is_none")]
    held_until: Option<Timestamp>,
    releases_found: usize,
    indexers_asked: usize,
}

fn search_failure<'a>(kind: &'static str, id: &'a str) -> impl Fn(Error) -> Failure + 'a {
    move |e| match e {
        Error::NotFound => not_found(kind, id),
        Error::NoProfile => api::conflict(
            crate::codes::NO_PROFILE,
            "no quality profile exists to judge releases; create one first",
        )
        .into(),
        Error::Grab(e, protocol) => grab_failure(e, protocol),
        e @ Error::Store(_) => Failure::internal(e),
    }
}

fn no_search() -> Failure {
    api::Error::new(
        api::codes::NOT_IMPLEMENTED,
        "title searches are not configured on this server",
    )
    .into()
}

/// `POST /admin/{series,movies}/{id}/search`.
pub(super) async fn start_search(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    kind: TitleKind,
) -> Result<Response, Failure> {
    let resource = match kind {
        TitleKind::Series => "series",
        TitleKind::Movie => "movie",
    };
    let (Some(search), Some(starter)) = (&h.search, &h.starter) else {
        return Err(no_search());
    };
    let subject = search
        .check(kind, &id)
        .await
        .map_err(search_failure(resource, &id))?;
    let (job, promoted) = starter
        .start(kind, &id, &subject, &user.id)
        .await
        .map_err(Failure::internal)?;
    let job = crate::jobsapi::Handler::new(starter.scheduler().clone())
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
pub(super) async fn search_episode(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let Some(search) = &h.search else {
        return Err(no_search());
    };
    let outcome = search
        .search_episode(&id, How::ByHand)
        .await
        .map_err(search_failure("episode", &id))?;
    // A grab made now kept its client's name now: no names to look up.
    let names = ClientNames::default();
    Ok(api::write_json(
        StatusCode::OK,
        &EpisodeSearchBody {
            outcome: outcome.kind,
            grab: outcome.grab.as_ref().map(|g| grab_view(g, &names)),
            reasons: &outcome.reasons,
            held_until: outcome.held_until,
            releases_found: outcome.releases,
            indexers_asked: outcome.indexers_asked,
        },
    ))
}

/// `POST /admin/{episodes,movies}/{id}/release-search`.
pub(super) async fn release_search(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
    kind: TitleKind,
) -> Result<Response, Failure> {
    let Some(search) = &h.search else {
        return Err(no_search());
    };
    let options = api::decode_optional_json::<ReleaseSearchOptions>(request).await?;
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

/// The optional body of `POST /admin/{episodes,movies}/{id}/release-search`
/// (`TitleReleaseSearchInput`).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseSearchOptions {
    /// Ask every indexer again, even one with cached results.
    #[serde(default)]
    refresh: bool,
}
