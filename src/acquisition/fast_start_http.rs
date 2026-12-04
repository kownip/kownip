//! The user routes of download ahead: `GET /api/v1/fast-start` tells kow
//! whether to warm, `POST /api/v1/items/{id}/warm` queues the file Play would
//! start (a `fast_start.warm` task) and answers at once.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;

use super::fast_start::{FastStart, Reason, WarmError};
use crate::platform::api::{self, Failure};
use crate::platform::identity;
use crate::platform::ratelimit::{self, SlidingWindow};
use crate::platform::tasks::Scheduler;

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
        macro_rules! route {
            ($pattern:literal, $method:ident) => {{
                let handler = Arc::clone(self);
                crate::server::add(mux, $pattern, crate::server::Level::User, move |request| {
                    let handler = Arc::clone(&handler);
                    async move { api::finish(handler.$method(request).await) }
                });
            }};
        }
        route!("GET /api/v1/fast-start", client);
        route!("POST /api/v1/items/{id}/warm", warm);
    }

    async fn client(&self, _request: Request) -> Result<Response, Failure> {
        let client = self.fast.client().await.map_err(internal)?;
        Ok(api::write_json(StatusCode::OK, &client))
    }

    async fn warm(&self, request: Request) -> Result<Response, Failure> {
        let id = request
            .extensions()
            .get::<crate::http::PathParams>()
            .and_then(|params| params.get("id"))
            .unwrap_or_default()
            .to_string();
        let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
        let reason = parse_reason(query.get("reason"))?;
        let user = identity::user_from(request.extensions());
        let target = match self.fast.warm_target(user, &id, reason).await {
            Ok(Some(t)) => t,
            Ok(None) => return Ok(accepted()),
            Err(WarmError::Missing) => {
                return Err(api::not_found("item", &id, format!("item {id:?} not found")).into())
            }
            Err(WarmError::Failed(e)) => return Err(internal(e)),
        };
        // Queued already: enqueueing again adds nothing, so it is free.
        let live = self
            .scheduler
            .store()
            .live_task(reason.kind(), &target.queued.key())
            .await
            .map_err(internal)?;
        if live {
            return Ok(accepted());
        }
        let user_id = user.map(|u| u.id.as_str()).unwrap_or_default();
        let key = (user_id.to_string(), target.client.clone());
        if let Err(wait) = self.limiter.take(&key, target.per_minute as usize) {
            return Err(api::error(
                api::ErrorCode::RateLimited,
                "too many warm requests, try again later",
            )
            .with_retry_after(ratelimit::retry_after_secs(wait))
            .into());
        }
        self.fast
            .queue_warm(&self.scheduler, &target)
            .await
            .map_err(internal)?;
        Ok(accepted())
    }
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
                    api::ErrorCode::InvalidReason,
                    "reason must be \"hover\" or \"title_open\"",
                )
                .into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limiter_counts_per_user_and_client_and_slides() {
        use crate::timestamp::Timestamp;
        let at = Arc::new(std::sync::Mutex::new(Timestamp(1_000_000)));
        let read = Arc::clone(&at);
        let l: SlidingWindow<(String, String)> =
            SlidingWindow::with_clock(WINDOW, MAX_LIMITED, Arc::new(move || *read.lock().unwrap()));
        let set = |secs: i64| *at.lock().unwrap() = Timestamp(1_000_000 + secs * 1_000);
        let key = |user: &str, client: &str| (user.to_string(), client.to_string());
        let take = |user: &str, client: &str, limit: usize| {
            l.take(&key(user, client), limit)
                .map_err(ratelimit::retry_after_secs)
        };
        assert!(take("u", "c", 2).is_ok());
        set(10);
        assert!(take("u", "c", 2).is_ok());
        set(20);
        assert_eq!(take("u", "c", 2), Err(40));
        // Another user or client has its own window.
        assert!(take("v", "c", 2).is_ok());
        assert!(take("u", "d", 2).is_ok());
        // The first request leaves the window after a minute.
        set(61);
        assert!(take("u", "c", 2).is_ok());
        // An empty window is removed when it is touched.
        set(200);
        l.check(&key("v", "c"), 2).unwrap();
        l.check(&key("u", "d"), 2).unwrap();
        l.check(&key("u", "c"), 2).unwrap();
        assert!(take("x", "c", 1).is_ok());
        assert_eq!(l.keys(), 1);
    }
}
