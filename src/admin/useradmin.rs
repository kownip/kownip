//! The administrator's user endpoints: list, create, read and update accounts.
//! Port of `internal/admin/useradmin`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use base64::Engine as _;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::accounts::access;
use crate::accounts::permissions;
use crate::accounts::users::{self, User};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid, Query};
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

/// The page size a request gets when it names none.
pub const DEFAULT_LIMIT: i64 = 50;
/// The largest page a request may ask for.
pub const MAX_LIMIT: i64 = 200;

/// Serves `/api/v1/admin/users`.
pub struct Handler {
    users: Arc<users::Service>,
    access: Arc<access::Service>,
    lounges: Option<crate::lounge::registry::Registry>,
    permissions: Option<permissions::Store>,
}

/// Checks a list of permission names: each must be known.
fn check_permissions(list: &[String]) -> Result<(), Failure> {
    match list.iter().find(|p| !permissions::known(p)) {
        None => Ok(()),
        Some(p) => Err(Invalid::new("permissions", Expected::OneOf, Got::Unknown)
            .allowed(permissions::ALL.iter().copied())
            .error(
                ErrorCode::InvalidRequest,
                format!("{p:?} is not a permission"),
            )
            .into()),
    }
}

impl Handler {
    /// Builds the handler over `users` and `grants`.
    pub fn new(users: Arc<users::Service>, grants: Arc<access::Service>) -> Handler {
        Handler {
            users,
            access: grants,
            lounges: None,
            permissions: None,
        }
    }

    /// Reads and sets users' permissions in `store`.
    pub fn with_permissions(mut self, store: permissions::Store) -> Handler {
        self.permissions = Some(store);
        self
    }

    /// Stores `list` as the permissions of `user_id`.
    async fn set_permissions(&self, user_id: &str, list: &[String]) -> Result<(), Failure> {
        let Some(store) = &self.permissions else {
            return Err(api::error(ErrorCode::Internal, "permissions are not wired").into());
        };
        store.set(user_id, list).await.map_err(Failure::internal)
    }

    /// Has the Lounge Rooms check their members again after a user changes.
    pub fn with_lounges(mut self, lounges: Option<crate::lounge::registry::Registry>) -> Handler {
        self.lounges = lounges;
        self
    }

    /// Registers the user admin endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        // When user deletion exists, call lounges to send Event::UserDeleted for that user.
        let handler = Arc::new(self);
        let h = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/users",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.list(request).await }
            },
        );
        let h = Arc::clone(&handler);
        add(
            mux,
            "POST /api/v1/admin/users",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.create(request).await }
            },
        );
        let h = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/users/{id}",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.get(request).await }
            },
        );
        let h = Arc::clone(&handler);
        add(
            mux,
            "PATCH /api/v1/admin/users/{id}",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.patch(request).await }
            },
        );
    }

    /// The wire shape of `us`, with their sign-in and grant summaries read in
    /// one pass over the sessions and grants tables.
    async fn bodies(&self, us: &[User]) -> Result<Vec<UserBody>, Failure> {
        let grants = self.access.all_grants().await.map_err(Failure::internal)?;
        let seen = self.users.last_seen().await.map_err(Failure::internal)?;
        let mut held = match &self.permissions {
            Some(store) => store.all().await.map_err(Failure::internal)?,
            None => Default::default(),
        };
        let mut out = Vec::with_capacity(us.len());
        for user in us {
            let mut body = user_body(user, &grants, &seen);
            body.permissions =
                permissions::effective(user.is_admin, held.remove(&user.id).unwrap_or_default());
            out.push(body);
        }
        Ok(out)
    }

    async fn body(&self, user: &User) -> Result<UserBody, Failure> {
        let mut bodies = self.bodies(std::slice::from_ref(user)).await?;
        Ok(bodies.remove(0))
    }

    pub(crate) async fn list(&self, request: Request) -> Response {
        match self.list_result(request).await {
            Ok(response) => response,
            Err(failure) => api::write_error(failure),
        }
    }

    async fn list_result(&self, request: Request) -> Result<Response, Failure> {
        let query = Query::parse(request.uri().query().unwrap_or_default())?;
        let mut limit = DEFAULT_LIMIT;
        if let Some(raw) = query.get("limit") {
            if !raw.is_empty() {
                let invalid = |got| {
                    api::Invalid::new("limit", api::Expected::Integer, got)
                        .range(1, MAX_LIMIT)
                        .error(
                            api::ErrorCode::InvalidLimit,
                            format!("limit must be between 1 and {MAX_LIMIT}"),
                        )
                };
                let n: i64 = raw.parse().map_err(|_| invalid(api::Got::NotANumber))?;
                if !(1..=MAX_LIMIT).contains(&n) {
                    return Err(invalid(api::Got::OutOfRange).into());
                }
                limit = n;
            }
        }
        let mut after = String::new();
        if let Some(raw) = query.get("cursor") {
            if !raw.is_empty() {
                let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(raw)
                    .map_err(|_| api::invalid_cursor())?;
                after = String::from_utf8(decoded).map_err(|_| api::invalid_cursor())?;
            }
        }
        let mut page = self
            .users
            .list_page(&after, limit + 1)
            .await
            .map_err(Failure::internal)?;
        let mut response = ListResponse {
            items: Vec::new(),
            next_cursor: None,
        };
        if page.len() as i64 > limit {
            page.truncate(limit as usize);
            let last = &page[limit as usize - 1];
            response.next_cursor = Some(
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(last.username.as_bytes()),
            );
        }
        response.items = self.bodies(&page).await?;
        Ok(api::write_json(StatusCode::OK, &response))
    }

    pub(crate) async fn create(&self, request: Request) -> Response {
        let body: CreateRequest = match api::decode_json(request).await {
            Ok(body) => body,
            Err(failure) => return api::write_error(failure),
        };
        if let Some(list) = &body.permissions {
            if let Err(failure) = check_permissions(list) {
                return api::write_error(failure);
            }
        }
        let user = match self
            .users
            .create_with_email(
                &body.username,
                &body.display_name,
                &body.password,
                body.is_admin,
                body.email.as_deref(),
            )
            .await
        {
            Ok(user) => user,
            Err(e) => return api::write_error(map_error(e, None)),
        };
        if let Some(list) = &body.permissions {
            if let Err(failure) = self.set_permissions(&user.id, list).await {
                return api::write_error(failure);
            }
        }
        match self.body(&user).await {
            Ok(out) => api::write_json(StatusCode::CREATED, &out),
            Err(failure) => api::write_error(failure),
        }
    }

    pub(crate) async fn get(&self, request: Request) -> Response {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let user = match self.users.by_id(&id).await {
            Ok(user) => user,
            Err(e) => return api::write_error(map_error(e, Some(&id))),
        };
        match self.body(&user).await {
            Ok(out) => api::write_json(StatusCode::OK, &out),
            Err(failure) => api::write_error(failure),
        }
    }

    pub(crate) async fn patch(&self, request: Request) -> Response {
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let body: PatchRequest = match api::decode_json(request).await {
            Ok(body) => body,
            Err(failure) => return api::write_error(failure),
        };
        if let Some(list) = &body.permissions {
            if let Err(failure) = check_permissions(list) {
                return api::write_error(failure);
            }
        }
        let user = match self
            .users
            .update(
                &id,
                users::Update {
                    display_name: body.display_name,
                    is_admin: body.is_admin,
                    disabled: body.disabled,
                    email: body.email,
                    email_verified: body.email_verified,
                    password: body.password,
                },
            )
            .await
        {
            Ok(user) => user,
            Err(e) => return api::write_error(map_error(e, Some(&id))),
        };
        if let Some(list) = &body.permissions {
            if let Err(failure) = self.set_permissions(&user.id, list).await {
                return api::write_error(failure);
            }
        }
        if let Some(lounges) = &self.lounges {
            lounges.recheck_soon();
        }
        match self.body(&user).await {
            Ok(out) => api::write_json(StatusCode::OK, &out),
            Err(failure) => api::write_error(failure),
        }
    }
}

/// The wire shape of a user. It carries no credential data. `last_seen_at` is
/// null until the user signs in; `role_ids` and `library_ids` are the direct
/// grants, so a user with neither sees nothing.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UserBody {
    /// The user id.
    pub id: String,
    /// The sign-in name.
    pub username: String,
    /// The shown name.
    pub display_name: String,
    /// Whether the user is an administrator.
    pub is_admin: bool,
    /// Whether the account is disabled.
    pub disabled: bool,
    /// When the account was created.
    pub created_at: Timestamp,
    /// When the account last changed.
    pub updated_at: Timestamp,
    /// The email address, or null.
    pub email: Option<String>,
    /// Whether the email address is verified.
    pub email_verified: bool,
    /// When the user last signed in, or null.
    pub last_seen_at: Option<Timestamp>,
    /// The roles the user holds.
    pub role_ids: Vec<String>,
    /// The libraries granted to the user directly.
    pub library_ids: Vec<String>,
    /// The permissions the user has; an administrator has them all.
    pub permissions: Vec<String>,
}

fn user_body(
    user: &User,
    grants: &access::Grants,
    seen: &std::collections::HashMap<String, Timestamp>,
) -> UserBody {
    UserBody {
        id: user.id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        is_admin: user.is_admin,
        disabled: user.disabled,
        created_at: user.created_at,
        updated_at: user.updated_at,
        email: user.email.clone(),
        email_verified: user.email_verified,
        last_seen_at: seen.get(&user.id).copied(),
        role_ids: or_empty(grants.user_roles.get(&user.id)),
        library_ids: or_empty(grants.user_libraries.get(&user.id)),
        permissions: Vec::new(),
    }
}

/// Turns a missing list into an empty one, so the JSON is `[]` not `null`.
pub(crate) fn or_empty(ids: Option<&Vec<String>>) -> Vec<String> {
    ids.cloned().unwrap_or_default()
}

#[derive(Serialize)]
struct ListResponse {
    items: Vec<UserBody>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct CreateRequest {
    #[serde(default)]
    username: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    is_admin: bool,
    #[serde(default)]
    email: Option<String>,
    /// The permissions to give; absent gives none.
    #[serde(default)]
    permissions: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PatchRequest {
    display_name: Option<String>,
    is_admin: Option<bool>,
    disabled: Option<bool>,
    /// Absent leaves the email alone; null clears it.
    #[serde(default, deserialize_with = "present")]
    email: Option<Option<String>>,
    email_verified: Option<bool>,
    password: Option<String>,
    /// Replaces the user's permissions; absent leaves them alone.
    permissions: Option<Vec<String>>,
}

/// Reads a field that is present, null or a value into `Some(None)` or
/// `Some(Some(v))`; an absent field stays `None` through `default`.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Turns a users error into its API error; anything else is internal. `id`
/// is the user the request named; without one a `NotFound` is internal.
fn map_error(error: users::Error, id: Option<&str>) -> Failure {
    let invalid = |field: &'static str, message: String| {
        api::Invalid::new(field, api::Expected::String, api::Got::Invalid)
            .error(api::ErrorCode::InvalidUser, message)
            .into()
    };
    match &error {
        users::Error::NotFound => match id {
            Some(id) => api::not_found("user", id, "no such user").into(),
            None => Failure::internal(error),
        },
        users::Error::UsernameTaken => api::conflict(
            api::ErrorCode::UsernameTaken,
            "that username is already in use",
        )
        .into(),
        users::Error::LastAdmin => api::conflict(
            api::ErrorCode::LastAdmin,
            "this would leave no enabled administrator",
        )
        .into(),
        // Go passes `err.Error()`: the whole "users: invalid password: ..."
        // text, not just the reason (parity #221).
        users::Error::InvalidUsername(_) => invalid("username", error.to_string()),
        users::Error::InvalidPassword(_) => invalid("password", error.to_string()),
        users::Error::InvalidDisplayName(_) => invalid("display_name", error.to_string()),
        users::Error::InvalidEmail(_) => {
            api::Invalid::new("email", api::Expected::String, api::Got::Invalid)
                .error(api::ErrorCode::InvalidEmail, error.to_string())
                .into()
        }
        users::Error::EmailTaken => api::conflict(
            api::ErrorCode::EmailTaken,
            "that email address is already in use",
        )
        .into(),
        _ => Failure::internal(error),
    }
}
