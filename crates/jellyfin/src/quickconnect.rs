//! Quick Connect: a Jellyfin app signs in with a code that a signed-in user
//! approves. It is moss's device sign-in, in Jellyfin's form.
//!
//! 1. The app calls `Initiate` and shows the code it gets.
//! 2. The user approves the code: in kow (Preferences), or in a Jellyfin app
//!    that is signed in (`Authorize`).
//! 3. The app polls `Connect` with its secret until it reads
//!    `Authenticated: true`, then gets a session from
//!    `/Users/AuthenticateWithQuickConnect`.

use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use http::{header, HeaderValue, Method, Uri};
use moss_accounts::devicesignin::{self, Device, State as SignInState, Status};
use serde::Serialize;
use serde_json::Value;

use crate::auth::{query_value, Caller, ClientInfo};
use crate::context::Context;
use crate::dto::{self, AuthenticationResult};
use crate::error::Error;
use crate::routes::Routes;
use crate::users::{authentication_result, field, MAX_SIGN_IN_BODY};

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(&[Method::GET], "/QuickConnect/Enabled", enabled)
        .route(
            &[Method::GET, Method::POST],
            "/QuickConnect/Initiate",
            initiate,
        )
        .route(&[Method::GET], "/QuickConnect/Connect", connect)
        .route(&[Method::POST], "/QuickConnect/Authorize", authorize)
        .route(
            &[Method::POST],
            "/Users/AuthenticateWithQuickConnect",
            authenticate,
        )
}

/// Jellyfin's `QuickConnectResult`: a sign-in as the app sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct QuickConnectResult {
    authenticated: bool,
    secret: String,
    code: String,
    device_id: String,
    device_name: String,
    app_name: String,
    app_version: String,
    date_added: String,
}

impl QuickConnectResult {
    fn of(secret: String, status: Status) -> QuickConnectResult {
        QuickConnectResult {
            authenticated: status.state == SignInState::Approved,
            secret,
            code: status.code,
            device_id: status.device.device_id,
            device_name: status.device.device_name,
            app_name: status.device.app_name,
            app_version: status.device.app_version,
            date_added: dto::date(status.created_at),
        }
    }

    /// The answer, which no cache may keep: it holds the secret.
    fn into_answer(self) -> Response {
        let mut response = Json(self).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

/// `GET /QuickConnect/Enabled`: always true. Device sign-in has no switch.
async fn enabled() -> Json<bool> {
    Json(true)
}

/// `GET|POST /QuickConnect/Initiate`: starts a sign-in for the app and device
/// the authorization header names.
async fn initiate(State(context): State<Context>, client: ClientInfo) -> Result<Response, Error> {
    let device = Device {
        app_name: client.client,
        app_version: client.version,
        device_id: client.device_id,
        device_name: client.device,
    };
    let started = context
        .device_signin
        .start(device, client.address)
        .await
        .map_err(from_device_signin)?;
    let status = Status {
        state: SignInState::Pending,
        code: started.code,
        device: started.device,
        created_at: started.created_at,
        expires_at: started.expires_at,
    };
    Ok(QuickConnectResult::of(started.secret, status).into_answer())
}

/// `GET /QuickConnect/Connect?secret=`: whether the sign-in is approved, with
/// the same code on every poll. An unknown, denied or expired sign-in is 404,
/// and the app stops polling.
async fn connect(State(context): State<Context>, uri: Uri) -> Result<Response, Error> {
    let secret = required(&uri, "secret")?;
    let status = context
        .device_signin
        .poll(&secret)
        .await
        .map_err(from_device_signin)?;
    Ok(QuickConnectResult::of(secret, status).into_answer())
}

/// `POST /QuickConnect/Authorize?code=[&userId=]`: the caller approves the
/// sign-in with the code, for their own account only.
async fn authorize(
    State(context): State<Context>,
    caller: Caller,
    uri: Uri,
) -> Result<Json<bool>, Error> {
    let query = uri.query().unwrap_or_default();
    if let Some(user_id) = query_value(query, "userId") {
        if !dto::same_id(&user_id, &caller.user.id) {
            return Err(Error::Forbidden);
        }
    }
    let code = required(&uri, "code")?;
    let status = context
        .device_signin
        .approve(&caller.user.id, code.trim())
        .await
        .map_err(from_device_signin)?;
    tracing::info!(user = %caller.user.id, app = %status.device.app_name, "jellyfin: quick connect approved");
    Ok(Json(true))
}

/// `POST /Users/AuthenticateWithQuickConnect {Secret}`: the session of an
/// approved sign-in, in the answer of a password sign-in. A retry gives the
/// same session. A sign-in that is not approved is 404, as in Jellyfin.
async fn authenticate(
    State(context): State<Context>,
    client: ClientInfo,
    body: Body,
) -> Result<Json<AuthenticationResult>, Error> {
    let bytes = axum::body::to_bytes(body, MAX_SIGN_IN_BODY)
        .await
        .map_err(|_| Error::PayloadTooLarge)?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::BadRequest("The body must be a JSON object.".to_string()))?;
    let Some(secret) = field(&body, "Secret").filter(|s| !s.is_empty()) else {
        return Err(Error::BadRequest("Give the secret.".to_string()));
    };
    let redeemed = context
        .device_signin
        .redeem(&secret)
        .await
        .map_err(from_device_signin)?;
    // The session is of the device that started the sign-in.
    let device = ClientInfo {
        client: redeemed.device.app_name,
        device: redeemed.device.device_name,
        device_id: redeemed.device.device_id,
        version: redeemed.device.app_version,
        token: String::new(),
        address: client.address,
    };
    Ok(Json(
        authentication_result(&context, &device, redeemed.session).await?,
    ))
}

/// The query parameter `name` (in any case, as Jellyfin binds it), or 400.
fn required(uri: &Uri, name: &str) -> Result<String, Error> {
    query_value(uri.query().unwrap_or_default(), name)
        .ok_or_else(|| Error::BadRequest(format!("Give the {name}.")))
}

/// A device sign-in error in Jellyfin's form.
fn from_device_signin(e: devicesignin::Error) -> Error {
    use devicesignin::Error as E;
    match e {
        E::InvalidDevice(name) => Error::BadRequest(format!(
            "The authorization header must give the {} (1 to 128 characters).",
            match name {
                "app_name" => "Client",
                "app_version" => "Version",
                "device_id" => "DeviceId",
                _ => "Device",
            }
        )),
        E::NotFound | E::Pending => Error::NotFound,
        E::Approved => Error::Conflict("The code is approved already."),
        E::TooManyAttempts(wait) => Error::TooManyRequests(
            "Too many wrong codes. Try again later.",
            std::time::Duration::from_nanos(wait.0.max(0) as u64),
        ),
        E::RateLimited(wait) => {
            Error::TooManyRequests("Too many Quick Connect requests. Try again later.", wait)
        }
        E::Users(e) => e.into(),
        E::Auth(e) => e.into(),
        E::Db(e) => Error::Internal(e.to_string()),
    }
}
