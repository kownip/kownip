//! The one error type of the layer, answered in Jellyfin's form: a status and
//! `{"Error": <code>, "Message": <text>}`.

use axum::response::{IntoResponse, Response};
use http::{header, HeaderValue, StatusCode};
use moss_accounts::{auth, users};
use moss_platform::ratelimit;
use moss_platform::timestamp::Duration;

/// Why a request failed.
#[derive(Debug)]
pub enum Error {
    /// No token, or a token of no open session.
    Unauthorized,
    /// A sign-in with a wrong user name or password.
    InvalidCredentials,
    /// The caller may not do this.
    Forbidden,
    /// Nothing has this id, or the caller may not see it.
    NotFound,
    /// The thing is done already; the text says what.
    Conflict(&'static str),
    /// The request is malformed; the text says why.
    BadRequest(String),
    /// The body is larger than the route accepts.
    PayloadTooLarge,
    /// Too many failed sign-ins; retry after the wait.
    TooManyAttempts(Duration),
    /// Too many requests of another kind; the text says which. Retry after
    /// the wait.
    TooManyRequests(&'static str, std::time::Duration),
    /// A moss service failed; the text goes to the log, not to the app.
    Internal(String),
}

impl Error {
    fn parts(&self) -> (StatusCode, &'static str, String) {
        match self {
            Error::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "Unauthorized",
                "Sign in again.".to_string(),
            ),
            Error::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "InvalidUsernameOrPassword",
                "The user name or the password is not correct.".to_string(),
            ),
            Error::Forbidden => (
                StatusCode::FORBIDDEN,
                "Forbidden",
                "You may not do this.".to_string(),
            ),
            Error::NotFound => (StatusCode::NOT_FOUND, "NotFound", "Not found.".to_string()),
            Error::Conflict(why) => (StatusCode::CONFLICT, "Conflict", why.to_string()),
            Error::BadRequest(why) => (StatusCode::BAD_REQUEST, "BadRequest", why.clone()),
            Error::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "PayloadTooLarge",
                "The request body is too large.".to_string(),
            ),
            Error::TooManyAttempts(_) => (
                StatusCode::TOO_MANY_REQUESTS,
                "TooManyRequests",
                "Too many failed sign-ins. Try again later.".to_string(),
            ),
            Error::TooManyRequests(why, _) => (
                StatusCode::TOO_MANY_REQUESTS,
                "TooManyRequests",
                why.to_string(),
            ),
            Error::Internal(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "InternalServerError",
                "The server cannot do this now.".to_string(),
            ),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        if let Error::Internal(why) = &self {
            tracing::error!(error = %why, "jellyfin: request failed");
        }
        let (status, code, message) = self.parts();
        let mut response = (
            status,
            axum::Json(serde_json::json!({ "Error": code, "Message": message })),
        )
            .into_response();
        let wait = match self {
            Error::TooManyAttempts(wait) => {
                Some(std::time::Duration::from_nanos(wait.0.max(0) as u64))
            }
            Error::TooManyRequests(_, wait) => Some(wait),
            _ => None,
        };
        if let Some(wait) = wait {
            let seconds = ratelimit::retry_after_secs(wait);
            if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        response
    }
}

impl From<auth::Error> for Error {
    fn from(e: auth::Error) -> Error {
        match e {
            auth::Error::TooManyAttempts(wait) => Error::TooManyAttempts(wait),
            auth::Error::Users(e) => e.into(),
            other => Error::Internal(other.to_string()),
        }
    }
}

impl From<users::Error> for Error {
    fn from(e: users::Error) -> Error {
        match e {
            users::Error::InvalidCredentials => Error::InvalidCredentials,
            users::Error::NotFound => Error::NotFound,
            other => Error::Internal(other.to_string()),
        }
    }
}
