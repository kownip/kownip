//! `GET /api/v1/admin/fs`. Port of `internal/admin/fs/http.go`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::admin::peer;
use crate::platform::api::{self, Failure, Query};
use crate::server::{add, Level};

use super::service::{Listing, Service, MAX_ENTRIES};

/// Serves `GET /api/v1/admin/fs`.
pub struct Handler {
    svc: Service,
}

impl Handler {
    /// A handler with the default entry cap.
    pub fn new() -> Handler {
        Handler {
            svc: Service::new(MAX_ENTRIES),
        }
    }

    /// A handler with a chosen cap; tests use a small one.
    pub fn with_limit(limit: usize) -> Handler {
        Handler {
            svc: Service::new(limit),
        }
    }

    /// Registers the endpoint on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        let h = Arc::clone(&handler);
        add(mux, "GET /api/v1/admin/fs", Level::Admin, move |request| {
            let h = Arc::clone(&h);
            async move { h.list(request).await }
        });
    }

    pub(crate) async fn list(&self, request: Request) -> Response {
        // A directory listing is served only to the machine running moss, like
        // settings writes. It names host directories.
        if !peer::request_is_loopback(&request) {
            return api::write_error(Failure::Api(api::error(
                StatusCode::FORBIDDEN,
                "loopback_only",
                "the directory browser is available only from a loopback address until accounts exist",
            )));
        }
        let values = match Query::parse(request.uri().query().unwrap_or_default()) {
            Ok(values) => values,
            Err(failure) => return api::write_error(failure),
        };
        // `path` present but empty is the empty path, not the default.
        let path = if values.has("path") {
            values.get("path").unwrap_or("").to_string()
        } else {
            "/".to_string()
        };
        match self.svc.list(&path) {
            Ok(listing) => api::write_json(StatusCode::OK, &to_json(&listing)),
            Err(failure) => api::write_error(failure),
        }
    }
}

impl Default for Handler {
    fn default() -> Self {
        Handler::new()
    }
}

/// The wire shape of one entry.
#[derive(Serialize)]
struct EntryJson {
    name: String,
    path: String,
}

#[derive(Serialize)]
struct ListingJson {
    path: String,
    parent: Option<String>,
    entries: Vec<EntryJson>,
    truncated: bool,
}

fn to_json(listing: &Listing) -> ListingJson {
    ListingJson {
        path: listing.path.clone(),
        parent: listing.parent.clone(),
        entries: listing
            .entries
            .iter()
            .map(|e| EntryJson {
                name: e.name.clone(),
                path: e.path.clone(),
            })
            .collect(),
        truncated: listing.truncated,
    }
}
