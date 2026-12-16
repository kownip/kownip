//! The administrator's library access endpoints. Port of
//! `internal/admin/accessadmin`.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Deserialize;

use moss_accounts::access;
use moss_platform::api::{self, Failure, Level};
use moss_playback::watch_together::registry::Registry;

/// Serves `/api/v1/admin/libraries/{id}/access` and `/api/v1/admin/users/{id}/libraries`.
pub struct Handler {
    access: Arc<access::Service>,
    watch_together: Option<Registry>,
}

impl Handler {
    /// Builds the handler over `access`.
    pub fn new(access: Arc<access::Service>) -> Handler {
        Handler {
            access,
            watch_together: None,
        }
    }

    /// Has the Watch Together rooms check their members again after a grant changes.
    pub fn with_watch_together(mut self, watch_together: Option<Registry>) -> Handler {
        self.watch_together = watch_together;
        self
    }

    fn access_changed(&self) {
        if let Some(watch_together) = &self.watch_together {
            watch_together.recheck_soon();
        }
    }

    /// Registers the endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        api::routes(mux, Arc::new(self))
            .add(
                "GET /api/v1/admin/libraries/{id}/access",
                Level::Admin,
                get_library_access,
            )
            .add(
                "PUT /api/v1/admin/libraries/{id}/access",
                Level::Admin,
                put_library_access,
            )
            .add(
                "GET /api/v1/admin/users/{id}/libraries",
                Level::Admin,
                get_user_libraries,
            )
            .add(
                "PUT /api/v1/admin/users/{id}/libraries",
                Level::Admin,
                put_user_libraries,
            );
    }
}

async fn get_library_access(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let users = match h.access.library_access(&id).await {
        Ok(users) => users,
        Err(e) => return Err(map_error(e)),
    };
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "user_ids": users }),
    ))
}

async fn put_library_access(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: LibraryAccessBody = api::decode_json(request).await?;
    let Some(user_ids) = body.user_ids else {
        return Err(missing("user_ids"));
    };
    if let Err(e) = h.access.set_library_access(&id, &user_ids).await {
        return Err(map_error(e));
    }
    h.access_changed();
    let users = match h.access.library_access(&id).await {
        Ok(users) => users,
        Err(e) => return Err(map_error(e)),
    };
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "user_ids": users }),
    ))
}

async fn get_user_libraries(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let libraries = match h.access.user_libraries(&id).await {
        Ok(libraries) => libraries,
        Err(e) => return Err(map_error(e)),
    };
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "library_ids": libraries }),
    ))
}

async fn put_user_libraries(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: UserLibrariesBody = api::decode_json(request).await?;
    let Some(library_ids) = body.library_ids else {
        return Err(missing("library_ids"));
    };
    if let Err(e) = h.access.set_user_libraries(&id, &library_ids).await {
        return Err(map_error(e));
    }
    h.access_changed();
    let libraries = match h.access.user_libraries(&id).await {
        Ok(libraries) => libraries,
        Err(e) => return Err(map_error(e)),
    };
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "library_ids": libraries }),
    ))
}

#[derive(Deserialize)]
struct LibraryAccessBody {
    user_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct UserLibrariesBody {
    library_ids: Option<Vec<String>>,
}

/// Rejects a replace request that omits a list, so a typo cannot wipe the
/// existing grants.
fn missing(field: &'static str) -> Failure {
    api::Invalid::new(field, api::Expected::List, api::Got::Missing)
        .error(crate::codes::INVALID_ACCESS, format!("{field} is required"))
        .into()
}

/// Turns an access error into its API error; anything else is internal.
fn map_error(error: access::Error) -> Failure {
    match &error {
        access::Error::NotFound { resource, id } => {
            // Go's message; `details` names the resource.
            api::not_found(resource, id, "not found").into()
        }
        _ => Failure::internal(error),
    }
}
