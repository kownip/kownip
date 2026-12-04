//! The user routes of download ahead: `GET /api/v1/fast-start` tells kow
//! whether to warm, `POST /api/v1/items/{id}/warm` queues the file Play would
//! start (a `fast_start.warm` task) and answers at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;

use super::fast_start::{FastStart, Reason, WarmError};
use crate::platform::api::{self, Failure};
use crate::platform::identity;
use crate::platform::tasks::Scheduler;

/// The rate limit window.
const WINDOW: Duration = Duration::from_secs(60);

/// A failure the routes report only through the log.
#[derive(Debug, thiserror::Error)]
#[error("fast start: {0}")]
struct FastStartError(String);

fn internal(e: impl ToString) -> Failure {
    Failure::internal(FastStartError(e.to_string()))
}

/// Requests per (user, client) in the last [`WINDOW`].
#[derive(Default)]
struct Limiter {
    hits: Mutex<HashMap<(String, String), Vec<Instant>>>,
}

impl Limiter {
    /// Counts a request, or returns the seconds until one is allowed.
    fn take(&self, user: &str, client: &str, per_minute: u32, now: Instant) -> Result<(), u64> {
        let mut hits = self.hits.lock().expect("lock");
        hits.retain(|_, list| {
            list.retain(|t| now.duration_since(*t) < WINDOW);
            !list.is_empty()
        });
        let list = hits
            .entry((user.to_string(), client.to_string()))
            .or_default();
        if list.len() >= per_minute as usize {
            // The list is in time order; the oldest leaves the window first.
            let wait = WINDOW.saturating_sub(now.duration_since(list[0]));
            return Err(wait.as_secs_f64().ceil().max(1.0) as u64);
        }
        list.push(now);
        Ok(())
    }
}

/// Serves the download ahead user routes.
pub struct Handler {
    fast: Arc<FastStart>,
    scheduler: Arc<Scheduler>,
    limiter: Limiter,
}

impl Handler {
    pub fn new(fast: Arc<FastStart>, scheduler: Arc<Scheduler>) -> Handler {
        Handler {
            fast,
            scheduler,
            limiter: Limiter::default(),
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
        if let Err(wait) =
            self.limiter
                .take(user_id, &target.client, target.per_minute, Instant::now())
        {
            return Err(api::error(
                api::ErrorCode::RateLimited,
                "too many warm requests, try again later",
            )
            .with_retry_after(wait as i64)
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
        let l = Limiter::default();
        let t0 = Instant::now();
        assert!(l.take("u", "c", 2, t0).is_ok());
        assert!(l.take("u", "c", 2, t0 + Duration::from_secs(10)).is_ok());
        assert_eq!(l.take("u", "c", 2, t0 + Duration::from_secs(20)), Err(40));
        // Another user or client has its own window.
        assert!(l.take("v", "c", 2, t0 + Duration::from_secs(20)).is_ok());
        assert!(l.take("u", "d", 2, t0 + Duration::from_secs(20)).is_ok());
        // The first request leaves the window after a minute.
        assert!(l.take("u", "c", 2, t0 + Duration::from_secs(61)).is_ok());
        // Empty windows are pruned.
        assert!(l.take("x", "c", 1, t0 + Duration::from_secs(200)).is_ok());
        assert_eq!(l.hits.lock().unwrap().len(), 1);
    }
}
