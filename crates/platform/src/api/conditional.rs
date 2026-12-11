//! Conditional GET responses: the strong ETag of a complete representation and
//! the weak validator of a revision.

use ::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::extract::Request;
use axum::response::Response;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{EncodeError, Failure};

/// The outcome of [`revalidate_version`].
pub enum Revalidate {
    /// The caller's revision matches `If-None-Match`: answer 304 with this
    /// response.
    NotModified(Response),
    /// The caller must send the representation; put these headers on it.
    Proceed(HeaderMap),
}

/// Validates the complete representation after the handler has checked access.
/// It saves response bytes, but still builds the representation. Always
/// revalidate private responses so account or permission changes are checked.
pub fn write_conditional_json<T>(request: &Request, value: &T) -> Result<Response, Failure>
where
    T: Serialize + ?Sized,
{
    let body = serde_json::to_vec(value).map_err(EncodeError)?;
    let etag = format!("\"{}\"", hex::encode(Sha256::digest(&body)));

    let mut headers = HeaderMap::new();
    headers.insert(header::ETAG, header_value(&etag));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    headers.append(header::VARY, HeaderValue::from_static("Cookie"));
    headers.append(header::VARY, HeaderValue::from_static("Authorization"));

    if if_none_match(request, &etag) {
        let mut response = Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        *response.headers_mut() = headers;
        return Ok(response);
    }
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() = StatusCode::OK;
    *response.headers_mut() = headers;
    Ok(response)
}

/// Checks a weak validator derived from the caller's complete revision inputs.
/// The caller must check access and account for every response dependency
/// before calling it.
pub fn revalidate_version<T>(request: &Request, version: &T) -> Result<Revalidate, Failure>
where
    T: Serialize + ?Sized,
{
    let data = serde_json::to_vec(version).map_err(EncodeError)?;
    let tag = format!("\"{}\"", hex::encode(Sha256::digest(&data)));
    let weak = format!("W/{tag}");

    let mut headers = HeaderMap::new();
    headers.insert(header::ETAG, header_value(&weak));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    headers.append(header::VARY, HeaderValue::from_static("Cookie"));
    headers.append(header::VARY, HeaderValue::from_static("Authorization"));

    if if_none_match(request, &tag) {
        let mut response = Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        *response.headers_mut() = headers;
        return Ok(Revalidate::NotModified(response));
    }
    Ok(Revalidate::Proceed(headers))
}

/// Whether the request's `If-None-Match` covers `tag`, which is the strong
/// form. A weak candidate matches too.
fn if_none_match(request: &Request, tag: &str) -> bool {
    for header in request.headers().get_all(header::IF_NONE_MATCH) {
        let Ok(value) = header.to_str() else {
            continue;
        };
        for candidate in value.split(',') {
            let candidate = candidate.trim();
            let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
            if candidate == "*" || candidate == tag {
                return true;
            }
        }
    }
    false
}

fn header_value(value: &str) -> HeaderValue {
    HeaderValue::from_str(value).unwrap_or_else(|_| HeaderValue::from_static(""))
}
