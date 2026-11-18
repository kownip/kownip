//! `GET /api/v1/admin/streams`. Port of `internal/admin/streams/streams.go`'s
//! handler.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;

use crate::platform::api;
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

use super::{body_of, Body, Positions, Source};

/// Serves `GET /api/v1/admin/streams`.
pub struct Handler {
    source: Arc<dyn Source>,
    positions: Option<Arc<dyn Positions>>,
    now: Box<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Handler {
    /// Builds the handler over `source`.
    pub fn new(source: Arc<dyn Source>) -> Handler {
        Handler {
            source,
            positions: None,
            now: Box::new(Timestamp::now),
        }
    }

    /// Adds the saved-position lookup behind `position_ms`. Without it every
    /// position is unset.
    pub fn with_positions(mut self, positions: Option<Arc<dyn Positions>>) -> Handler {
        self.positions = positions;
        self
    }

    /// Replaces the clock; the tests pin it.
    pub fn with_now(mut self, now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Handler {
        self.now = Box::new(now);
        self
    }

    /// Registers the endpoint on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        let h = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/streams",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.get(request).await }
            },
        );
    }

    /// The section at `now`: the same body the endpoint returns.
    pub async fn body(&self, now: Timestamp) -> Body {
        body_of(Arc::clone(&self.source), self.positions.clone(), now).await
    }

    pub(crate) async fn get(&self, _request: Request) -> Response {
        let body = self.body((self.now)()).await;
        api::write_json(StatusCode::OK, &body)
    }
}

/// The section for a source at `now`, without positions, for callers that only
/// need the counts.
pub async fn body_without_positions(source: Arc<dyn Source>, now: Timestamp) -> Body {
    body_of(source, None, now).await
}
