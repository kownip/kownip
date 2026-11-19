//! The built web app at `/app/`, and the redirects that send the root and the
//! old admin paths into it. Port of `internal/server/webapp.go`.
//!
//! The app is a hash-router app: every route is `index.html` plus a fragment,
//! so there is no fallback to `index.html` for unknown paths. The routes are
//! not gated: the page itself is public, and it asks the API for the session.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, Method, StatusCode};

use crate::platform::api;
use crate::server::{add, Level};

/// Registers the web app's routes when `dir` is set. An empty `dir` registers
/// nothing, so a server without `KOWNIP_SERVER_WEB_DIR` is unchanged.
pub fn mount(mux: &mut api::Mux, dir: &str) {
    if dir.is_empty() {
        return;
    }
    let root = std::sync::Arc::new(PathBuf::from(dir));
    let files = std::sync::Arc::clone(&root);
    add(mux, "GET /app/", Level::Public, move |request| {
        let files = std::sync::Arc::clone(&files);
        async move { serve(&files, request).await }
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

/// Serves one file under `root`, with Go's `http.FileServer` behaviour: the
/// cache policy, the index for a directory, the redirects of a directory path
/// and of `index.html`, and Go's 404.
async fn serve(root: &Path, request: Request) -> Response {
    let escaped = request.uri().path().to_string();
    let cache = if escaped.starts_with("/app/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut response = serve_inner(root, &escaped, request).await;
    // Go's `serveError` drops the headers `webAppHeaders` set before
    // `FileServer` answered an error, so a 404 carries no cache policy.
    if response.extensions().get::<ServeError>().is_none() {
        if let Ok(value) = HeaderValue::from_str(cache) {
            response.headers_mut().insert(header::CACHE_CONTROL, value);
        }
    }
    response
}

/// Marks a response built by Go's `serveError` path, whose headers the cache
/// wrapper does not add.
#[derive(Clone)]
struct ServeError;

async fn serve_inner(root: &Path, escaped: &str, request: Request) -> Response {
    let stripped = escaped.strip_prefix("/app").unwrap_or(escaped);
    let decoded = percent_encoding::percent_decode_str(stripped)
        .decode_utf8_lossy()
        .into_owned();
    let local = clean_path(&decoded);
    let candidate = root.join(local.trim_start_matches('/'));

    let meta = match std::fs::metadata(&candidate) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return not_found(),
        Err(_) => return not_found(),
    };
    if meta.is_dir() {
        if !escaped.ends_with('/') {
            // Go's FileServer names the directory again with a trailing slash.
            let name = Path::new(escaped)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            return redirect(StatusCode::MOVED_PERMANENTLY, &format!("{name}/"));
        }
        return serve_file(&request, &candidate.join("index.html"));
    }
    if escaped.ends_with("/index.html") {
        return redirect(StatusCode::MOVED_PERMANENTLY, "./");
    }
    serve_file(&request, &candidate)
}

/// Serves `path` the way Go's `ServeContent` does: `Last-Modified`,
/// `If-Modified-Since`, byte ranges, `HEAD` and Go's text for a 404.
fn serve_file(request: &Request, path: &Path) -> Response {
    let Ok(bytes) = std::fs::read(path) else {
        return not_found();
    };
    let modified = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| crate::timestamp::Timestamp(d.as_millis() as i64))
        .unwrap_or(crate::timestamp::Timestamp::ZERO);
    let size = bytes.len() as u64;
    let content_type = content_type_for(path, &bytes);

    let mut headers = http::HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    if !modified.is_zero() {
        if let Ok(value) = HeaderValue::from_str(&crate::accounts::auth::http_time(modified)) {
            headers.insert(header::LAST_MODIFIED, value);
        }
        if let Some(since) = if_modified_since(request.headers()) {
            if modified.0 / 1000 <= since {
                // Go's `writeNotModified` drops the entity headers.
                let mut response = Response::new(Body::empty());
                *response.status_mut() = StatusCode::NOT_MODIFIED;
                if let Some(value) = headers.get(header::LAST_MODIFIED).cloned() {
                    response.headers_mut().insert(header::LAST_MODIFIED, value);
                }
                return response;
            }
        }
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));

    let head = request.method() == Method::HEAD;
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_range(value, size));
    match range {
        Some(Ok((start, end))) => {
            let length = end - start + 1;
            let mut response = Response::new(if head {
                Body::empty()
            } else {
                Body::from(bytes[start as usize..=end as usize].to_vec())
            });
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
            *response.headers_mut() = headers;
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes {start}-{end}/{size}"))
                    .unwrap_or(HeaderValue::from_static("bytes */*")),
            );
            response.headers_mut().insert(
                header::CONTENT_LENGTH,
                HeaderValue::from_str(&length.to_string()).unwrap_or(HeaderValue::from_static("0")),
            );
            response
        }
        Some(Err(())) => {
            let mut response = Response::new(Body::from("invalid range: failed to overlap\n"));
            *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{size}"))
                    .unwrap_or(HeaderValue::from_static("bytes */*")),
            );
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            response
        }
        None => {
            let mut response = Response::new(if head {
                Body::empty()
            } else {
                Body::from(bytes)
            });
            *response.headers_mut() = headers;
            response.headers_mut().insert(
                header::CONTENT_LENGTH,
                HeaderValue::from_str(&size.to_string()).unwrap_or(HeaderValue::from_static("0")),
            );
            response
        }
    }
}

/// Go's `mime.TypeByExtension` for the extensions a Vite build emits, then
/// Go's content sniffing. The values are this machine's Go answers (see
/// `go-final:parity/gotools/mimetypes`).
fn content_type_for(path: &Path, bytes: &[u8]) -> String {
    let ext = path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let known = match ext.as_str() {
        ".html" | ".htm" => Some("text/html; charset=utf-8"),
        ".js" | ".mjs" => Some("text/javascript; charset=utf-8"),
        ".css" => Some("text/css; charset=utf-8"),
        ".json" => Some("application/json"),
        ".svg" => Some("image/svg+xml"),
        ".png" => Some("image/png"),
        ".ico" => Some("image/x-icon"),
        ".woff" => Some("font/woff"),
        ".woff2" => Some("font/woff2"),
        ".ttf" => Some("font/ttf"),
        ".txt" => Some("text/plain; charset=utf-8"),
        ".avif" => Some("image/avif"),
        ".webp" => Some("image/webp"),
        _ => None,
    };
    if let Some(known) = known {
        return known.to_string();
    }
    sniff_content_type(bytes)
}

/// Go's `http.DetectContentType` as far as a static file needs it: an HTML
/// signature, else text when the bytes are printable UTF-8, else binary.
fn sniff_content_type(bytes: &[u8]) -> String {
    let sample = &bytes[..bytes.len().min(512)];
    let trimmed = sample.trim_ascii_start();
    let lower: Vec<u8> = trimmed
        .iter()
        .take(14)
        .map(u8::to_ascii_lowercase)
        .collect();
    for signature in [
        &b"<!doctype html"[..],
        &b"<html"[..],
        &b"<head"[..],
        &b"<body"[..],
    ] {
        if lower.starts_with(signature) {
            return "text/html; charset=utf-8".to_string();
        }
    }
    if !sample.is_empty() && std::str::from_utf8(sample).is_ok() {
        let printable = sample
            .iter()
            .all(|b| !b.is_ascii_control() || matches!(b, b'\t' | b'\n' | b'\r' | 0x0c));
        if printable {
            return "text/plain; charset=utf-8".to_string();
        }
    }
    "application/octet-stream".to_string()
}

/// Go's `path.Clean` on a URL path.
fn clean_path(path: &str) -> String {
    crate::http::clean_path(path)
}

fn not_found() -> Response {
    let mut response = Response::new(Body::from("404 page not found\n"));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response.extensions_mut().insert(ServeError);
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

/// `http.Redirect` for a GET: the status, `Location` and Go's link body.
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

/// Parses `bytes=start-end`, `bytes=start-` and `bytes=-suffix`. `Err` is an
/// unsatisfiable range.
fn parse_range(value: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = value.strip_prefix("bytes=")?;
    if spec.contains(',') {
        // Multiple ranges are not reproduced: answer the whole file.
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 || size == 0 {
            return Some(Err(()));
        }
        return Some(Ok((size.saturating_sub(suffix), size - 1)));
    }
    let start: u64 = start.parse().ok()?;
    if start >= size {
        return Some(Err(()));
    }
    if end.is_empty() {
        return Some(Ok((start, size - 1)));
    }
    let end: u64 = end.parse().ok()?;
    if end < start {
        return Some(Err(()));
    }
    Some(Ok((start, end.min(size - 1))))
}

fn if_modified_since(headers: &http::HeaderMap) -> Option<i64> {
    let value = headers.get(header::IF_MODIFIED_SINCE)?.to_str().ok()?;
    parse_http_time(value)
}

/// Parses Go's `http.TimeFormat` into Unix seconds.
fn parse_http_time(value: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() < 5 {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month = MONTHS.iter().position(|m| *m == parts[2])? as i64 + 1;
    let year: i64 = parts[3].parse().ok()?;
    let time: Vec<&str> = parts[4].split(':').collect();
    if time.len() != 3 {
        return None;
    }
    let (hour, minute, second): (i64, i64, i64) = (
        time[0].parse().ok()?,
        time[1].parse().ok()?,
        time[2].parse().ok()?,
    );
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests;
