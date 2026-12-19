//! `GET /api/v1/admin/services`: the state of the services that are on or off
//! and run no timed work (the NFS export, the library mount and the listener
//! for Jellyfin apps). They are not in the schedules list.

use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use http::StatusCode;

use moss_jobs::services::Services;
use moss_platform::api::{self, Level};

/// Serves the endpoint.
pub struct Handler {
    services: Arc<Services>,
}

impl Handler {
    /// A handler over the services' state.
    pub fn new(services: Arc<Services>) -> Handler {
        Handler { services }
    }

    /// Registers the endpoint on `mux`. Admins only, as for the schedules.
    pub fn routes(self, mux: &mut api::Mux) {
        api::routes(mux, Arc::new(self)).add("GET /api/v1/admin/services", Level::Admin, get);
    }
}

async fn get(State(h): State<Arc<Handler>>) -> Response {
    api::write_json(StatusCode::OK, &h.services.snapshot())
}

#[cfg(test)]
mod tests;
