//! The administrator's user endpoints: list, create, read and update accounts.
//! Port of `internal/admin/useradmin`.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use base64::Engine as _;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use moss_accounts::access;
use moss_accounts::permissions;
use moss_accounts::users::{self, User};
use moss_platform::api::{self, Expected, Failure, Got, Invalid, Level, Query};
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;

/// The page size a request gets when it names none.
pub const DEFAULT_LIMIT: i64 = 50;
/// The largest page a request may ask for.
pub const MAX_LIMIT: i64 = 200;

/// Serves `/api/v1/admin/users`.
pub struct Handler {
    users: Arc<users::Service>,
    access: Arc<access::Service>,
    watch_together: Option<moss_playback::watch_together::registry::Registry>,
    permissions: Option<permissions::Store>,
    history: Option<moss_playback::history::Store>,
    preferences: Option<moss_accounts::preferences::Store>,
}

/// Checks a list of permission names: each must be known.
fn check_permissions(list: &[String]) -> Result<(), Failure> {
    match list.iter().find(|p| !permissions::known(p)) {
        None => Ok(()),
        Some(p) => Err(Invalid::new("permissions", Expected::OneOf, Got::Unknown)
            .allowed(permissions::ALL.iter().copied())
            .error(
                moss_acquisition::codes::INVALID_REQUEST,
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
            watch_together: None,
            permissions: None,
            history: None,
            preferences: None,
        }
    }

    /// Reads the addresses users played from in `store`.
    pub fn with_history(mut self, store: moss_playback::history::Store) -> Handler {
        self.history = Some(store);
        self
    }

    /// Reads users' stored preferences in `store`.
    pub fn with_preferences(mut self, store: moss_accounts::preferences::Store) -> Handler {
        self.preferences = Some(store);
        self
    }

    /// Reads and sets users' permissions in `store`.
    pub fn with_permissions(mut self, store: permissions::Store) -> Handler {
        self.permissions = Some(store);
        self
    }

    /// Stores `list` as the permissions of `user_id`.
    async fn set_permissions(&self, user_id: &str, list: &[String]) -> Result<(), Failure> {
        let Some(store) = &self.permissions else {
            return Err(api::error(api::codes::INTERNAL, "permissions are not wired").into());
        };
        store.set(user_id, list).await.map_err(Failure::internal)
    }

    /// Has the Watch Together rooms check their members again after a user changes.
    pub fn with_watch_together(
        mut self,
        watch_together: Option<moss_playback::watch_together::registry::Registry>,
    ) -> Handler {
        self.watch_together = watch_together;
        self
    }

    /// Registers the user admin endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        // When user deletion exists, have the Watch Together rooms send Event::UserDeleted for that user.
        api::routes(mux, Arc::new(self))
            .add("GET /api/v1/admin/users", Level::Admin, list)
            .add("POST /api/v1/admin/users", Level::Admin, create)
            .add("GET /api/v1/admin/users/{id}", Level::Admin, get)
            .add("PATCH /api/v1/admin/users/{id}", Level::Admin, patch)
            .add(
                "GET /api/v1/admin/users/{id}/addresses",
                Level::Admin,
                addresses,
            )
            .add(
                "GET /api/v1/admin/users/{id}/preferences",
                Level::Admin,
                preferences,
            );
    }

    /// The wire shape of `us`, with their sign-in and grant summaries read in
    /// one pass over the sessions and grants tables.
    async fn bodies(&self, us: &[User]) -> Result<Vec<UserBody>, Failure> {
        let user_libraries = self
            .access
            .user_library_map()
            .await
            .map_err(Failure::internal)?;
        let seen = self.users.last_seen().await.map_err(Failure::internal)?;
        let with_password = self
            .users
            .ids_with_password()
            .await
            .map_err(Failure::internal)?;
        let mut held = match &self.permissions {
            Some(store) => store.all().await.map_err(Failure::internal)?,
            None => Default::default(),
        };
        let mut out = Vec::with_capacity(us.len());
        for user in us {
            let mut body = user_body(user, &user_libraries, &seen);
            body.has_password = with_password.contains(&user.id);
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
}

async fn list(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let query = Query::parse(request.uri().query().unwrap_or_default())?;
    let mut limit = DEFAULT_LIMIT;
    if let Some(raw) = query.get("limit") {
        if !raw.is_empty() {
            let invalid = |got| {
                api::Invalid::new("limit", api::Expected::Integer, got)
                    .range(1, MAX_LIMIT)
                    .error(
                        api::codes::INVALID_LIMIT,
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
    let mut page = h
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
        response.next_cursor =
            Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(last.username.as_bytes()));
    }
    response.items = h.bodies(&page).await?;
    Ok(api::write_json(StatusCode::OK, &response))
}

async fn create(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    // A new account is a lasting way in, so a stolen session must not make one.
    identity::require_recent_sign_in(request.extensions(), "creating a user")?;
    let body: CreateRequest = api::decode_json(request).await?;
    if let Some(list) = &body.permissions {
        check_permissions(list)?;
    }
    let user = h
        .users
        .create_with_email(
            &body.username,
            &body.display_name,
            &body.password,
            body.is_admin,
            body.email.as_deref(),
        )
        .await
        .map_err(|e| map_error(e, None))?;
    if let Some(list) = &body.permissions {
        h.set_permissions(&user.id, list).await?;
    }
    let out = h.body(&user).await?;
    Ok(api::write_json(StatusCode::CREATED, &out))
}

async fn get(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Result<Response, Failure> {
    let user = h
        .users
        .by_id(&id)
        .await
        .map_err(|e| map_error(e, Some(&id)))?;
    let out = h.body(&user).await?;
    Ok(api::write_json(StatusCode::OK, &out))
}

async fn addresses(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    h.users
        .by_id(&id)
        .await
        .map_err(|e| map_error(e, Some(&id)))?;
    let Some(history) = &h.history else {
        return Err(api::error(api::codes::INTERNAL, "history is not wired").into());
    };
    let items: Vec<AddressBody> = history
        .addresses(&id, MAX_ADDRESSES)
        .await
        .map_err(Failure::internal)?
        .into_iter()
        .map(|a| AddressBody {
            address: a.address,
            remote: a.remote,
            sessions: a.sessions,
            first_seen_at: a.first_seen_at,
            last_seen_at: a.last_seen_at,
            client_name: a.client_name,
        })
        .collect();
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "items": items }),
    ))
}

async fn preferences(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    h.users
        .by_id(&id)
        .await
        .map_err(|e| map_error(e, Some(&id)))?;
    let Some(store) = &h.preferences else {
        return Err(api::error(api::codes::INTERNAL, "preferences are not wired").into());
    };
    let listing = store.list_for_admin(&id).await.map_err(Failure::internal)?;
    let mut items = Vec::with_capacity(listing.items.len());
    for entry in listing.items {
        let value =
            serde_json::value::RawValue::from_string(entry.value).map_err(Failure::internal)?;
        items.push(PreferenceBody {
            key: entry.key,
            value,
            updated_at: entry.updated_at,
        });
    }
    Ok(api::write_json(
        StatusCode::OK,
        &PreferencesBody {
            items,
            title_count: listing.title_count,
        },
    ))
}

/// The most addresses `listUserAddresses` answers.
const MAX_ADDRESSES: i64 = 100;

#[derive(Serialize)]
struct AddressBody {
    address: String,
    remote: bool,
    sessions: i64,
    first_seen_at: Timestamp,
    last_seen_at: Timestamp,
    client_name: String,
}

#[derive(Serialize)]
struct PreferenceBody {
    key: String,
    value: Box<serde_json::value::RawValue>,
    updated_at: Timestamp,
}

#[derive(Serialize)]
struct PreferencesBody {
    items: Vec<PreferenceBody>,
    title_count: i64,
}

async fn patch(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    // A stolen session must not grant admin power or a way into an account;
    // `update` decides under its lock whether the change does.
    let stale_sign_in = !identity::signed_in_recently(request.extensions());
    let body: PatchRequest = api::decode_json(request).await?;
    if let Some(list) = &body.permissions {
        check_permissions(list)?;
    }
    let user = h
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
                stale_sign_in,
            },
        )
        .await
        .map_err(|e| map_error(e, Some(&id)))?;
    if let Some(list) = &body.permissions {
        h.set_permissions(&user.id, list).await?;
    }
    if let Some(watch_together) = &h.watch_together {
        watch_together.recheck_soon();
    }
    let out = h.body(&user).await?;
    Ok(api::write_json(StatusCode::OK, &out))
}

/// The wire shape of a user. It carries no credential data. `last_seen_at` is
/// null until the user signs in; `library_ids` are the direct grants, so a
/// non-admin user with none sees nothing.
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
    /// Whether the user has a password.
    pub has_password: bool,
    /// When the user last signed in, or null.
    pub last_seen_at: Option<Timestamp>,
    /// The libraries granted to the user directly.
    pub library_ids: Vec<String>,
    /// The permissions the user has; an administrator has them all.
    pub permissions: Vec<String>,
}

fn user_body(
    user: &User,
    user_libraries: &std::collections::HashMap<String, Vec<String>>,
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
        has_password: false,
        last_seen_at: seen.get(&user.id).copied(),
        library_ids: or_empty(user_libraries.get(&user.id)),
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
            .error(api::codes::INVALID_USER, message)
            .into()
    };
    match &error {
        users::Error::NotFound => match id {
            Some(id) => api::not_found("user", id, "no such user").into(),
            None => Failure::internal(error),
        },
        users::Error::UsernameTaken => api::conflict(
            crate::codes::USERNAME_TAKEN,
            "that username is already in use",
        )
        .into(),
        users::Error::RecentSignInRequired(change) => {
            identity::recent_sign_in_required(match change {
                users::SensitiveChange::Promotion => "making a user an admin",
                users::SensitiveChange::Password => "setting a password",
                users::SensitiveChange::Email => "changing or verifying an email address",
            })
        }
        users::Error::LastAdmin => api::conflict(
            crate::codes::LAST_ADMIN,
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
                .error(crate::codes::INVALID_EMAIL, error.to_string())
                .into()
        }
        users::Error::EmailTaken => api::conflict(
            crate::codes::EMAIL_TAKEN,
            "that email address is already in use",
        )
        .into(),
        _ => Failure::internal(error),
    }
}
