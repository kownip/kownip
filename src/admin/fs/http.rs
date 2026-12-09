//! `GET /api/v1/admin/fs`. Port of `internal/admin/fs/http.go`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::platform::api::{self, Failure, Query};
use crate::server::{self, Level};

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
        server::routes(mux, Arc::new(self)).add("GET /api/v1/admin/fs", Level::Admin, list);
    }
}

pub(super) async fn list(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let values = Query::parse(request.uri().query().unwrap_or_default())?;
    // `path` present but empty is the empty path, not the default.
    let path = if values.has("path") {
        values.get("path").unwrap_or("").to_string()
    } else {
        "/".to_string()
    };
    let listing = h.svc.list(&path)?;
    Ok(api::write_json(StatusCode::OK, &to_json(&listing)))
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
