//! Users and password sign-in. A user sees only their own account: the apps
//! get no list of users to pick from.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::Json;
use http::Method;
use moss_accounts::{auth, users};
use serde_json::Value;

use crate::auth::{Caller, ClientInfo};
use crate::context::Context;
use crate::dto::{self, AuthenticationResult, SessionInfo};
use crate::error::Error;
use crate::routes::Routes;

/// The largest sign-in body: a user name and a password.
pub(crate) const MAX_SIGN_IN_BODY: usize = 64 * 1024;

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(&[Method::GET], "/Users/Public", public_users)
        .route(&[Method::GET], "/Users", list)
        .route(&[Method::GET], "/Users/Me", me)
        .route(&[Method::GET], "/Users/{id}", by_id)
        .route(
            &[Method::POST],
            "/Users/AuthenticateByName",
            authenticate_by_name,
        )
}

/// `GET /Users/Public`: no users to pick from; the app asks for a name.
async fn public_users() -> Json<[(); 0]> {
    Json([])
}

/// The DTO of the caller.
async fn caller_dto(context: &Context, caller: &Caller) -> Result<dto::User, Error> {
    let has_password = context.users.has_password(&caller.user.id).await?;
    Ok(dto::User::of(
        &caller.user,
        &caller.session,
        has_password,
        &context.server.id,
        &context.server.name(),
    ))
}

/// `GET /Users`: the caller alone.
async fn list(
    State(context): State<Context>,
    caller: Caller,
) -> Result<Json<Vec<dto::User>>, Error> {
    Ok(Json(vec![caller_dto(&context, &caller).await?]))
}

/// `GET /Users/Me`.
async fn me(State(context): State<Context>, caller: Caller) -> Result<Json<dto::User>, Error> {
    Ok(Json(caller_dto(&context, &caller).await?))
}

/// `GET /Users/{id}`: the caller, by id with or without dashes. Another
/// user's id is not found.
async fn by_id(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<dto::User>, Error> {
    if !dto::same_id(&id, &caller.user.id) {
        return Err(Error::NotFound);
    }
    Ok(Json(caller_dto(&context, &caller).await?))
}

/// `POST /Users/AuthenticateByName {Username, Pw | Password}`: a password
/// sign-in through moss's sign-in service, with its counts of failed
/// sign-ins. The session belongs to the app's `DeviceId`.
async fn authenticate_by_name(
    State(context): State<Context>,
    client: ClientInfo,
    body: Body,
) -> Result<Json<AuthenticationResult>, Error> {
    let bytes = axum::body::to_bytes(body, MAX_SIGN_IN_BODY)
        .await
        .map_err(|_| Error::PayloadTooLarge)?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::BadRequest("The body must be a JSON object.".to_string()))?;
    let username = field(&body, "Username");
    let password = field(&body, "Pw")
        .filter(|p| !p.is_empty())
        .or_else(|| field(&body, "Password"))
        .unwrap_or_default();
    let Some(username) = username.filter(|u| !u.trim().is_empty()) else {
        return Err(Error::BadRequest("Give a user name.".to_string()));
    };
    let login = context
        .auth
        .login_device(
            username.trim(),
            &password,
            client.address,
            &client.device_id,
        )
        .await?;
    Ok(Json(authentication_result(&context, &client, login).await?))
}

/// The text field `name` of a JSON object, matched in any case as Jellyfin
/// reads its bodies.
pub(crate) fn field(body: &Value, name: &str) -> Option<String> {
    body.as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| value.as_str())
        .map(str::to_string)
}

/// The answer to a sign-in that issued `login` to the app `client`.
pub(crate) async fn authentication_result(
    context: &Context,
    client: &ClientInfo,
    login: auth::LoginResult,
) -> Result<AuthenticationResult, Error> {
    let has_password = context.users.has_password(&login.user.id).await?;
    let server_name = context.server.name();
    let user = dto::User::of(
        &login.user,
        &login.session,
        has_password,
        &context.server.id,
        &server_name,
    );
    Ok(AuthenticationResult {
        session_info: session_info(context, client, &login.user, &login.session),
        user,
        access_token: login.token,
        server_id: context.server.id.clone(),
    })
}

/// The session the app `client` signed in with.
fn session_info(
    context: &Context,
    client: &ClientInfo,
    user: &users::User,
    session: &users::AuthSession,
) -> SessionInfo {
    SessionInfo {
        play_state: dto::PlayState::default(),
        additional_users: Vec::new(),
        capabilities: dto::Capabilities::default(),
        remote_end_point: client.address.map(|a| a.to_string()).unwrap_or_default(),
        playable_media_types: Vec::new(),
        id: session.id.clone(),
        user_id: dto::dashless(&user.id),
        user_name: user.username.clone(),
        client: client.client.clone(),
        last_activity_date: dto::date(session.last_seen_at),
        last_playback_check_in: dto::date(session.last_seen_at),
        device_name: client.device.clone(),
        device_id: client.device_id.clone(),
        application_version: client.version.clone(),
        is_active: true,
        supports_media_control: false,
        supports_remote_control: false,
        now_playing_queue: Vec::new(),
        now_playing_queue_full_items: Vec::new(),
        has_custom_device_name: false,
        supported_commands: Vec::new(),
        server_id: context.server.id.clone(),
    }
}
