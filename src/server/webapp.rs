//! The built web app at `/app/`, and the redirects that send the root and the
//! old admin paths into it.
//!
//! The app is a hash-router app: every route is `index.html` plus a fragment,
//! so there is no fallback to `index.html` for unknown paths. The routes are
//! not gated: the page itself is public, and it asks the API for the session.
//! Files are served by [`ServeDir`], which streams them, answers ranges and
//! conditional requests, and serves a `.br` or `.gz` file beside the original
//! to a client that accepts that encoding.

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use tower::ServiceExt as _;
use tower_http::services::ServeDir;

use crate::platform::api;
use crate::server::{add, Level};

/// Registers the web app's routes when `dir` is set. An empty `dir` registers
/// nothing, so a server without `KOWNIP_SERVER_WEB_DIR` is unchanged.
pub fn mount(mux: &mut api::Mux, dir: &str) {
    if dir.is_empty() {
        return;
    }
    let files = ServeDir::new(PathBuf::from(dir))
        .precompressed_br()
        .precompressed_gzip();
    add(mux, "GET /app/", Level::Public, move |request| {
        let files = files.clone();
        async move { serve(files, request).await }
    });
    add(mux, "GET /app", Level::Public, |_request| async move {
        redirect(StatusCode::PERMANENT_REDIRECT, "/app/")
    });
    add(mux, "GET /{$}", Level::Public, |_request| async move {
        redirect(StatusCode::FOUND, "/app/")
    });
    add(mux, "GET /admin", Level::Public, |_request| async move {
        redirect(StatusCode::PERMANENT_REDIRECT, "/app/#/admin/")
    });
    add(mux, "GET /admin/", Level::Public, |_request| async move {
        redirect(StatusCode::PERMANENT_REDIRECT, "/app/#/admin/")
    });
}

/// Serves one file under the web directory. Assets under `/app/assets/` have
/// hashed names and are cached for a year; everything else is revalidated. A
/// directory path without a trailing slash and `index.html` redirect, and a
/// missing file is a bare 404 with no cache policy.
async fn serve(files: ServeDir, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path().to_string();
    if path.ends_with("/index.html") {
        return redirect(StatusCode::MOVED_PERMANENTLY, "./");
    }
    let cache = if path.starts_with("/app/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let stripped = path.strip_prefix("/app").unwrap_or(&path);
    let target = match parts.uri.query() {
        Some(query) => format!("{stripped}?{query}"),
        None => stripped.to_string(),
    };
    let Ok(uri) = target.parse() else {
        return not_found();
    };
    parts.uri = uri;
    let response = match files.oneshot(Request::from_parts(parts, body)).await {
        Ok(response) => response,
        Err(never) => match never {},
    };
    let (mut parts, body) = response.into_parts();
    match parts.status {
        StatusCode::TEMPORARY_REDIRECT => {
            let name = path.rsplit('/').next().unwrap_or_default();
            return redirect(StatusCode::MOVED_PERMANENTLY, &format!("{name}/"));
        }
        StatusCode::NOT_FOUND => return not_found(),
        _ => {}
    }
    parts
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    parts
        .headers
        .append(header::VARY, HeaderValue::from_static("accept-encoding"));
    Response::from_parts(parts, Body::new(body))
}

fn not_found() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// A redirect with `Location` and a link body for a client that shows it.
fn redirect(status: StatusCode, location: &str) -> Response {
    let text = match status {
        StatusCode::FOUND => "Found",
        StatusCode::MOVED_PERMANENTLY => "Moved Permanently",
        StatusCode::PERMANENT_REDIRECT => "Permanent Redirect",
        _ => "Temporary Redirect",
    };
    let body = format!("<a href=\"{location}\">{text}</a>.\n\n");
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

#[cfg(test)]
mod tests;
