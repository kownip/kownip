//! Request ids. The server makes one id per request and never trusts the one
//! a client sends: that one is kept only as `client_request_id` for the log.
//! The id lives in a task-local while the request runs, so
//! [`super::write_error`] and the request log read it without plumbing.

use ::http::{HeaderName, HeaderValue};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use tracing::Instrument as _;

/// The response header that carries the id.
pub const HEADER: HeaderName = HeaderName::from_static("x-request-id");

/// The longest client id kept for the log.
const MAX_CLIENT_ID: usize = 128;

tokio::task_local! {
    static REQUEST_ID: RequestId;
}

/// The ids of the request in flight.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestId {
    /// The id the server made.
    pub id: String,
    /// The `X-Request-Id` the client sent, cleaned. Log only.
    pub client: Option<String>,
    /// The client address
    /// ([`crate::platform::http::client_addr::client_addr`]). Log only.
    pub addr: Option<std::net::IpAddr>,
}

/// The ids of the current request, if this task serves one.
pub fn current() -> Option<RequestId> {
    REQUEST_ID.try_with(Clone::clone).ok()
}

/// The server-made id of the current request, if this task serves one.
pub fn current_id() -> Option<String> {
    REQUEST_ID.try_with(|ids| ids.id.clone()).ok()
}

/// Runs `future` with `ids` as the current request.
pub async fn scope<F: std::future::Future>(ids: RequestId, future: F) -> F::Output {
    REQUEST_ID.scope(ids, future).await
}

/// A new id: 16 bytes as 32 hex characters. The first 6 bytes are the Unix
/// time in milliseconds, so ids sort by time; the other 10 are random.
pub fn new_id() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut bytes = [0u8; 16];
    bytes[..6].copy_from_slice(&millis.to_be_bytes()[2..]);
    bytes[6..].copy_from_slice(&crate::platform::random::bytes::<10>());
    hex::encode(bytes)
}

/// Keeps a client id only if it is short and plain, so it cannot forge log
/// lines.
fn clean_client_id(value: &HeaderValue) -> Option<String> {
    let text = value.to_str().ok()?;
    if text.is_empty()
        || text.len() > MAX_CLIENT_ID
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return None;
    }
    Some(text.to_string())
}

/// Gives each request an id, runs it with the id as the task-local and sets
/// `X-Request-Id` on the response. The media byte routes, `/video/` and
/// `/x/`, are skipped: there are many requests per playback, and their paths
/// carry credentials that must not enter the request span.
pub async fn assign(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path.starts_with("/video/") || path.starts_with("/x/") {
        return next.run(request).await;
    }
    let ids = RequestId {
        id: new_id(),
        client: request.headers().get(&HEADER).and_then(clean_client_id),
        addr: crate::platform::http::client_addr::client_addr(&request),
    };
    let header = HeaderValue::from_str(&ids.id).ok();
    // The request span carries the ids into every event of the request,
    // also in work it hands to other tasks; `user_id` is filled once the
    // session is known. Only the stored log reads it.
    let span = tracing::info_span!(
        target: crate::platform::logs::REQUEST_TARGET,
        "request",
        request_id = %ids.id,
        client_request_id = ids.client.as_deref(),
        method = %request.method(),
        path = %request.uri().path(),
        user_id = tracing::field::Empty,
    );
    let mut response = scope(ids, next.run(request).instrument(span)).await;
    if let Some(value) = header {
        response.headers_mut().insert(HEADER, value);
    }
    response
}
