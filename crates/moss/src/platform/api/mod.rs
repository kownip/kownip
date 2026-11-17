//! What every HTTP feature shares: the error envelope, JSON responses, request
//! decoding and a route registry. Port of `internal/platform/api`.

pub mod conditional;
pub mod query;

use std::fmt;

use ::http::{header, HeaderValue, StatusCode};
use axum::body::Body;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde::Serialize;
use thiserror::Error as ThisError;

pub use conditional::{revalidate_version, write_conditional_json, Revalidate};
pub use query::{bad_query_string, Query};

/// The largest accepted JSON request body.
pub const MAX_BODY_BYTES: usize = 1 << 20;

/// An error with an HTTP status and a stable, machine-readable code. Clients
/// branch on `code`, never on `message`.
#[derive(Debug, Clone, ThisError)]
#[error("{code}: {message}")]
pub struct Error {
    /// The HTTP status.
    pub status: StatusCode,
    /// The stable, machine-readable code.
    pub code: String,
    /// The human-readable message.
    pub message: String,
    /// Optional extra body, for example the job that is already running.
    ///
    /// Raw JSON so the bytes keep the order they were serialised in, as Go's
    /// `Details any` does for a struct.
    pub details: Option<Box<serde_json::value::RawValue>>,
    /// Whole seconds for a `Retry-After` header, for 429 answers.
    pub retry_after: Option<i64>,
}

impl Error {
    /// A new error.
    pub fn new(status: StatusCode, code: &str, message: impl Into<String>) -> Error {
        Error {
            status,
            code: code.to_string(),
            message: message.into(),
            details: None,
            retry_after: None,
        }
    }

    /// A copy of the error carrying a `Retry-After` header.
    pub fn with_retry_after(mut self, seconds: i64) -> Error {
        self.retry_after = Some(seconds);
        self
    }

    /// A copy of the error carrying `details`, serialised now so its field
    /// order survives.
    pub fn with_details<T: serde::Serialize>(mut self, details: T) -> Error {
        self.details = serde_json::value::to_raw_value(&details).ok();
        self
    }
}

/// An error with `status` and `code`.
pub fn error(status: StatusCode, code: &str, message: impl Into<String>) -> Error {
    Error::new(status, code, message)
}

/// A 400 with `code`.
pub fn bad_request(code: &str, message: impl Into<String>) -> Error {
    Error::new(StatusCode::BAD_REQUEST, code, message)
}

/// A 404 `not_found`.
pub fn not_found(message: impl Into<String>) -> Error {
    Error::new(StatusCode::NOT_FOUND, "not_found", message)
}

/// A 409 with `code`.
pub fn conflict(code: &str, message: impl Into<String>) -> Error {
    Error::new(StatusCode::CONFLICT, code, message)
}

/// What a handler returns when it fails: a client-facing [`Error`], or an
/// internal failure whose details stay in the log.
#[derive(Debug)]
pub enum Failure {
    /// The client sees this error's status, code and message.
    Api(Error),
    /// The client sees a generic 500; the cause is logged.
    Internal(Box<dyn std::error::Error + Send + Sync>),
}

impl Failure {
    /// An internal failure.
    pub fn internal(error: impl std::error::Error + Send + Sync + 'static) -> Failure {
        Failure::Internal(Box::new(error))
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure::Api(error)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Api(error) => write!(f, "{error}"),
            Failure::Internal(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Failure {}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        write_error(self)
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Box<serde_json::value::RawValue>>,
}

/// Writes `value` as the response body with the given status, through the
/// Go-compatible JSON encoder.
pub fn write_json<T>(status: StatusCode, value: &T) -> Response
where
    T: Serialize + ?Sized,
{
    match crate::json::encode(value) {
        Ok(body) => {
            let mut response = Response::new(Body::from(body));
            *response.status_mut() = status;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            response
        }
        Err(error) => {
            // The status line would already be out in Go; there is nothing
            // useful left to send.
            tracing::warn!(error = %error, "api: write response");
            let mut response = Response::new(Body::empty());
            *response.status_mut() = status;
            response
        }
    }
}

/// Writes the standard error body. A [`Failure::Api`] keeps its status and code;
/// anything else is an internal error whose details stay in the log.
pub fn write_error(failure: Failure) -> Response {
    let mut internal_cause: Option<String> = None;
    let error = match failure {
        Failure::Api(error) => error,
        Failure::Internal(cause) => {
            // Go's `api.WriteError(w, log, err)` logged the cause through the
            // app's logger. The response carries it in an extension instead,
            // so the server's request log can report it per request.
            internal_cause = Some(cause.to_string());
            Error::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "internal error",
            )
        }
    };
    let body = ErrorBody {
        error: ErrorDetail {
            code: error.code,
            message: error.message,
            details: error.details,
        },
    };
    let mut response = write_json(error.status, &body);
    if let Some(cause) = internal_cause {
        response.extensions_mut().insert(InternalCause(cause));
    }
    if let Some(seconds) = error.retry_after {
        if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
    }
    response
}

/// The cause behind an internal 500, carried on the response so the server's
/// request log can report what the client must not see.
#[derive(Debug, Clone)]
pub struct InternalCause(pub String);

/// Adapts a handler result to a response, as `api.Handle` adapts a handler
/// that returns an error.
pub fn finish(result: Result<Response, Failure>) -> Response {
    match result {
        Ok(response) => response,
        Err(failure) => write_error(failure),
    }
}

/// Reads one JSON value into `T`. Unknown fields, a second value and bodies
/// over [`MAX_BODY_BYTES`] are rejected, so a typo in a field name is an error
/// instead of a silently ignored setting.
pub async fn decode_json<T>(request: Request) -> Result<T, Failure>
where
    T: DeserializeOwned,
{
    let body = read_body(request.into_body()).await?;
    let text = std::str::from_utf8(&body).map_err(|e| {
        Failure::Api(bad_request(
            "invalid_json",
            format!("invalid JSON body: {e}"),
        ))
    })?;

    let mut unknown: Option<String> = None;
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = serde_ignored::deserialize(&mut deserializer, |path| {
        if unknown.is_none() {
            unknown = Some(path.to_string());
        }
    })
    .map_err(|e| {
        Failure::Api(bad_request(
            "invalid_json",
            format!("invalid JSON body: {e}"),
        ))
    })?;
    if let Some(path) = unknown {
        return Err(Failure::Api(bad_request(
            "invalid_json",
            format!("invalid JSON body: unknown field {path:?}"),
        )));
    }
    deserializer.end().map_err(|e| {
        tracing::debug!(error = %e, "api: extra JSON value");
        Failure::Api(bad_request(
            "invalid_json",
            "request body must hold a single JSON value",
        ))
    })?;
    Ok(value)
}

/// Reads up to [`MAX_BODY_BYTES`] of the request body, for handlers that
/// validate the document themselves.
pub async fn read_request_body(request: Request) -> Result<Vec<u8>, Failure> {
    read_body(request.into_body()).await
}

/// Reads the request body, enforcing [`MAX_BODY_BYTES`] exactly as
/// `http.MaxBytesReader` does.
async fn read_body(body: Body) -> Result<Vec<u8>, Failure> {
    use http_body_util::BodyExt;

    let mut body = body;
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| Failure::internal(BodyReadError(e.to_string())))?;
        if let Some(data) = frame.data_ref() {
            if out.len() + data.len() > MAX_BODY_BYTES {
                return Err(Failure::Api(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "body_too_large",
                    format!("request body exceeds {MAX_BODY_BYTES} bytes"),
                )));
            }
            out.extend_from_slice(data);
        }
    }
    Ok(out)
}

/// A body read failure. Kept as its own type so the log names the cause.
#[derive(Debug, ThisError)]
#[error("api: read request body: {0}")]
struct BodyReadError(String);

/// A [`serde::de::DeserializeOwned`] body decoded the way Go's `DecodeJSON`
/// does.
pub struct DecodeJson<T>(pub T);

impl<T, S> axum::extract::FromRequest<S> for DecodeJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Failure;

    async fn from_request(request: Request, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(DecodeJson(decode_json(request).await?))
    }
}

/// The route registry every feature registers on, with Go's pattern syntax. It
/// remembers every pattern so a test can pin the full route list.
#[derive(Clone, Default)]
pub struct Mux {
    inner: crate::http::Mux,
    patterns: Vec<String>,
}

impl Mux {
    /// An empty registry.
    pub fn new() -> Mux {
        Mux {
            inner: crate::http::Mux::new(),
            patterns: Vec::new(),
        }
    }

    /// Registers `handler` for `pattern`, such as `"GET /api/v1/libraries/{id}"`.
    pub fn handle<H, T>(&mut self, pattern: &str, handler: H) -> &mut Mux
    where
        H: axum::handler::Handler<T, ()> + Clone + Send + Sync + 'static,
        T: 'static,
    {
        self.inner.handle(pattern, handler);
        self.patterns.push(pattern.to_string());
        self
    }

    /// Registers an already built axum router for `pattern`.
    pub fn handle_router(&mut self, pattern: &str, router: axum::routing::Router) -> &mut Mux {
        self.inner.handle_router(pattern, router);
        self.patterns.push(pattern.to_string());
        self
    }

    /// The registered patterns, sorted.
    pub fn routes(&self) -> Vec<String> {
        let _ = self.inner.routes();
        let mut out = self.patterns.clone();
        out.sort();
        out
    }

    /// The axum router to serve.
    pub fn router(self) -> axum::routing::Router {
        self.inner.router()
    }
}

#[cfg(test)]
mod tests;
