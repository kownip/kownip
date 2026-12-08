//! The path parameters of a request, and the plain-text pages for a path or a
//! method that no route serves. The routes are in [`crate::platform::api::Mux`].

use ::http::{header, HeaderValue, StatusCode};
use axum::body::Body;
use axum::response::Response;

/// Path parameters captured by the matched pattern.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathParams(pub Vec<(String, String)>);

impl PathParams {
    /// The value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Reads a path parameter from a request's extensions.
pub fn path_value<'a>(extensions: &'a ::http::Extensions, name: &str) -> Option<&'a str> {
    extensions.get::<PathParams>().and_then(|p| p.get(name))
}

impl<S> axum::extract::FromRequestParts<S> for PathParams
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut ::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<PathParams>()
            .cloned()
            .unwrap_or_default())
    }
}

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
