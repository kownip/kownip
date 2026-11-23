//! The administrator's role and library access endpoints. Port of
//! `internal/admin/accessadmin`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::accounts::access;
use crate::lounge::registry::Registry;
use crate::platform::api::{self, Failure};
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

use super::useradmin::or_empty;

/// Serves `/api/v1/admin/roles` and the per-user and per-library grants.
pub struct Handler {
    access: Arc<access::Service>,
    lounges: Option<Registry>,
}

impl Handler {
    /// Builds the handler over `access`.
    pub fn new(access: Arc<access::Service>) -> Handler {
        Handler {
            access,
            lounges: None,
        }
    }

    /// Has the Lounge Rooms check their members again after a grant changes.
    pub fn with_lounges(mut self, lounges: Option<Registry>) -> Handler {
        self.lounges = lounges;
        self
    }

    fn access_changed(&self) {
        if let Some(lounges) = &self.lounges {
            lounges.recheck_soon();
        }
    }

    /// Registers the endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        macro_rules! route {
            ($pattern:literal, $method:ident, $level:expr) => {{
                let h = Arc::clone(&handler);
                add(mux, $pattern, $level, move |request| {
                    let h = Arc::clone(&h);
                    async move {
                        match h.$method(request).await {
                            Ok(response) => response,
                            Err(failure) => api::write_error(failure),
                        }
                    }
                });
            }};
        }
        route!("GET /api/v1/admin/roles", list_roles, Level::Admin);
        route!("POST /api/v1/admin/roles", create_role, Level::Admin);
        route!("PATCH /api/v1/admin/roles/{id}", rename_role, Level::Admin);
        route!("DELETE /api/v1/admin/roles/{id}", delete_role, Level::Admin);
        route!(
            "GET /api/v1/admin/users/{id}/roles",
            get_user_roles,
            Level::Admin
        );
        route!(
            "PUT /api/v1/admin/users/{id}/roles",
            put_user_roles,
            Level::Admin
        );
        route!(
            "GET /api/v1/admin/libraries/{id}/access",
            get_library_access,
            Level::Admin
        );
        route!(
            "PUT /api/v1/admin/libraries/{id}/access",
            put_library_access,
            Level::Admin
        );
    }

    /// The wire shape of `roles`, with their member counts and library grants
    /// read in one pass over the grants.
    async fn bodies(&self, roles: &[access::Role]) -> Result<Vec<RoleBody>, Failure> {
        let grants = self.access.all_grants().await.map_err(Failure::internal)?;
        let mut out = Vec::with_capacity(roles.len());
        for role in roles {
            out.push(RoleBody {
                id: role.id.clone(),
                name: role.name.clone(),
                created_at: role.created_at,
                member_count: grants
                    .role_members
                    .get(&role.id)
                    .map(|members| members.len() as i64)
                    .unwrap_or(0),
                library_ids: or_empty(grants.role_libraries.get(&role.id)),
            });
        }
        Ok(out)
    }

    async fn list_roles(&self, _request: Request) -> Result<Response, Failure> {
        let roles = self.access.list_roles().await.map_err(Failure::internal)?;
        let items = self.bodies(&roles).await?;
        Ok(api::write_json(
            StatusCode::OK,
            &serde_json::json!({ "items": items }),
        ))
    }

    async fn create_role(&self, request: Request) -> Result<Response, Failure> {
        let body: NameRequest = api::decode_json(request).await?;
        let role = match self.access.create_role(&body.name).await {
            Ok(role) => role,
            Err(e) => return Err(map_error(e)),
        };
        self.write_role(&role, StatusCode::CREATED).await
    }

    async fn rename_role(&self, request: Request) -> Result<Response, Failure> {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let body: NameRequest = api::decode_json(request).await?;
        let role = match self.access.rename_role(&id, &body.name).await {
            Ok(role) => role,
            Err(e) => return Err(map_error(e)),
        };
        self.write_role(&role, StatusCode::OK).await
    }

    /// The answer with one role in its wire shape.
    async fn write_role(
        &self,
        role: &access::Role,
        status: StatusCode,
    ) -> Result<Response, Failure> {
        let mut bodies = self.bodies(std::slice::from_ref(role)).await?;
        Ok(api::write_json(status, &bodies.remove(0)))
    }

    async fn delete_role(&self, request: Request) -> Result<Response, Failure> {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        if let Err(e) = self.access.delete_role(&id).await {
            return Err(map_error(e));
        }
        self.access_changed();
        let mut response = Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        Ok(response)
    }

    async fn get_user_roles(&self, request: Request) -> Result<Response, Failure> {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let ids = match self.access.user_roles(&id).await {
            Ok(ids) => ids,
            Err(e) => return Err(map_error(e)),
        };
        Ok(api::write_json(
            StatusCode::OK,
            &serde_json::json!({ "role_ids": ids }),
        ))
    }

    async fn put_user_roles(&self, request: Request) -> Result<Response, Failure> {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let body: RolesBody = api::decode_json(request).await?;
        let Some(role_ids) = body.role_ids else {
            return Err(missing("role_ids"));
        };
        if let Err(e) = self.access.set_user_roles(&id, &role_ids).await {
            return Err(map_error(e));
        }
        self.access_changed();
        let ids = match self.access.user_roles(&id).await {
            Ok(ids) => ids,
            Err(e) => return Err(map_error(e)),
        };
        Ok(api::write_json(
            StatusCode::OK,
            &serde_json::json!({ "role_ids": ids }),
        ))
    }

    async fn get_library_access(&self, request: Request) -> Result<Response, Failure> {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let (roles, users) = match self.access.library_access(&id).await {
            Ok(pair) => pair,
            Err(e) => return Err(map_error(e)),
        };
        Ok(api::write_json(
            StatusCode::OK,
            &serde_json::json!({ "role_ids": roles, "user_ids": users }),
        ))
    }

    async fn put_library_access(&self, request: Request) -> Result<Response, Failure> {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let body: LibraryAccessBody = api::decode_json(request).await?;
        let Some(role_ids) = body.role_ids else {
            return Err(missing("role_ids"));
        };
        let Some(user_ids) = body.user_ids else {
            return Err(missing("user_ids"));
        };
        if let Err(e) = self
            .access
            .set_library_access(&id, &role_ids, &user_ids)
            .await
        {
            return Err(map_error(e));
        }
        self.access_changed();
        let (roles, users) = match self.access.library_access(&id).await {
            Ok(pair) => pair,
            Err(e) => return Err(map_error(e)),
        };
        Ok(api::write_json(
            StatusCode::OK,
            &serde_json::json!({ "role_ids": roles, "user_ids": users }),
        ))
    }
}

/// The wire shape of a role. `member_count` and `library_ids` are the users
/// holding it and the libraries granted to it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RoleBody {
    /// The role id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// When it was created.
    pub created_at: Timestamp,
    /// How many users hold it.
    pub member_count: i64,
    /// The libraries granted to it.
    pub library_ids: Vec<String>,
}

#[derive(Deserialize)]
struct NameRequest {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct RolesBody {
    role_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct LibraryAccessBody {
    role_ids: Option<Vec<String>>,
    user_ids: Option<Vec<String>>,
}

/// Rejects a replace request that omits a list, so a typo cannot wipe the
/// existing grants.
fn missing(field: &'static str) -> Failure {
    api::Invalid::new(field, api::Expected::List, api::Got::Missing)
        .error(
            api::ErrorCode::InvalidAccess,
            format!("{field} is required"),
        )
        .into()
}

/// Turns an access error into its API error; anything else is internal.
fn map_error(error: access::Error) -> Failure {
    match &error {
        access::Error::NotFound { resource, id } => {
            // Go's message; `details` names the resource.
            api::not_found(resource, id, "not found").into()
        }
        access::Error::NameTaken => api::conflict(
            api::ErrorCode::RoleNameTaken,
            "that role name is already in use",
        )
        .into(),
        access::Error::RoleRestrictsClient => api::conflict(
            api::ErrorCode::RoleRestrictsClient,
            "an app lets only this role sign in; remove the role from the app first",
        )
        .into(),
        access::Error::InvalidName(message) => {
            api::Invalid::new("name", api::Expected::String, api::Got::Invalid)
                .error(api::ErrorCode::InvalidRole, message.clone())
                .into()
        }
        _ => Failure::internal(error),
    }
}
