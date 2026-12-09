//! The plain-text pages for a path or a method that no route serves. The routes
//! are in [`crate::platform::api::Mux`].

use ::http::{header, HeaderValue, StatusCode};
use axum::body::Body;
use axum::response::Response;

/// The router's own 404 page, for a path no route serves. A route that is
/// switched off answers with it, as if it were not there.
pub fn not_found() -> Response {
    plain(StatusCode::NOT_FOUND, "404 page not found\n")
}

/// The router's 405 page. The router adds `Allow`.
pub fn method_not_allowed() -> Response {
    plain(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed\n")
}

fn plain(status: StatusCode, body: &'static str) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}
