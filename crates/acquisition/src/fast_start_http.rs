//! The user routes of download ahead: `GET /api/v1/fast-start` tells kow
//! whether to warm, `POST /api/v1/items/{id}/warm` queues the file Play would
//! start (a `fast_start.warm` task) and answers at once.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;

use super::fast_start::{FastStart, Reason, WarmError};
use moss_jobs::tasks::Scheduler;
use moss_platform::api::{self, Failure, Level};
use moss_platform::identity::CurrentUser;
use moss_platform::ratelimit::{self, SlidingWindow};

/// The rate limit window.
const WINDOW: Duration = Duration::from_secs(60);
/// The most (user, client) pairs the rate limit tracks at once.
const MAX_LIMITED: usize = 10_000;

/// A failure the routes report only through the log.
#[derive(Debug, thiserror::Error)]
#[error("fast start: {0}")]
struct FastStartError(String);

fn internal(e: impl ToString) -> Failure {
    Failure::internal(FastStartError(e.to_string()))
}

/// Serves the download ahead user routes.
pub struct Handler {
    fast: Arc<FastStart>,
    scheduler: Arc<Scheduler>,
    /// Requests per (user, client) in the last [`WINDOW`].
    limiter: SlidingWindow<(String, String)>,
}

impl Handler {
    pub fn new(fast: Arc<FastStart>, scheduler: Arc<Scheduler>) -> Handler {
        Handler {
            fast,
            scheduler,
            limiter: SlidingWindow::new(WINDOW, MAX_LIMITED),
        }
    }

    /// Registers the routes on `mux`.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        api::routes(mux, Arc::clone(self))
            .add("GET /api/v1/fast-start", Level::User, client)
            .add("POST /api/v1/items/{id}/warm", Level::User, warm);
    }
}

async fn client(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let client = h.fast.client().await.map_err(internal)?;
    Ok(api::write_json(StatusCode::OK, &client))
}

async fn warm(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
    let reason = parse_reason(query.get("reason"))?;
    let target = match h.fast.warm_target(Some(&user), &id, reason).await {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(accepted()),
        Err(WarmError::Missing) => {
            return Err(api::not_found("item", &id, format!("item {id:?} not found")).into())
        }
        Err(WarmError::Failed(e)) => return Err(internal(e)),
    };
    // Queued already: enqueueing again adds nothing, so it is free.
    let live = h
        .scheduler
        .store()
        .live_task(reason.kind(), &target.queued.key())
        .await
        .map_err(internal)?;
    if live {
        return Ok(accepted());
    }
    let key = (user.id, target.client.clone());
    if let Err(wait) = h.limiter.take(&key, target.per_minute as usize) {
        return Err(api::error(
            api::codes::RATE_LIMITED,
            "too many warm requests, try again later",
        )
        .with_retry_after(ratelimit::retry_after_secs(wait))
        .into());
    }
    h.fast
        .queue_warm(&h.scheduler, &target)
        .await
        .map_err(internal)?;
    Ok(accepted())
}

fn accepted() -> Response {
    // Cannot fail: the status is a literal and no header value is set.
    Response::builder()
        .status(StatusCode::ACCEPTED)
        .body(axum::body::Body::empty())
        .expect("valid response")
}

const REASONS: [&str; 2] = ["hover", "title_open"];

fn parse_reason(raw: Option<&str>) -> Result<Reason, Failure> {
    match raw.unwrap_or_default() {
        "hover" => Ok(Reason::Hover),
        "title_open" => Ok(Reason::TitleOpen),
        other => {
            let got = if other.is_empty() {
                api::Got::Missing
            } else {
                api::Got::Unknown
            };
            Err(api::Invalid::new("reason", api::Expected::OneOf, got)
                .allowed(REASONS)
                .error(
                    crate::codes::INVALID_REASON,
                    "reason must be \"hover\" or \"title_open\"",
                )
                .into())
        }
    }
}
