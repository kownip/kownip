//! Conditional GET responses: the strong ETag of a complete representation and
//! the weak validator of a revision. Port of `internal/platform/api/conditional.go`.

use ::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::extract::Request;
use axum::response::Response;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::Failure;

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
    let body =
        crate::json::encode(value).map_err(|e| Failure::internal(EncodeError(e.to_string())))?;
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
    let data =
        crate::json::marshal(version).map_err(|e| Failure::internal(EncodeError(e.to_string())))?;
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
/// form. A weak candidate matches too, as Go's `TrimPrefix(candidate, "W/")`
/// makes it.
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

/// An encode failure, so the log names the cause.
#[derive(Debug, thiserror::Error)]
#[error("api: encode response: {0}")]
struct EncodeError(String);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn get_request(if_none_match: Option<&str>) -> Request {
        let mut builder = Request::builder().method("GET").uri("/");
        if let Some(tag) = if_none_match {
            builder = builder.header(header::IF_NONE_MATCH, tag);
        }
        builder.body(axum::body::Body::empty()).unwrap()
    }

    fn response(if_none_match: Option<&str>, value: &str) -> Response {
        let request = get_request(if_none_match);
        let mut map = BTreeMap::new();
        map.insert("value", value);
        write_conditional_json(&request, &map).unwrap()
    }

    #[tokio::test]
    async fn conditional_json() {
        let first = response(None, "one");
        let tag = first
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(first.status(), StatusCode::OK);
        assert!(!tag.is_empty());
        assert_eq!(
            first.headers().get(header::CACHE_CONTROL).unwrap(),
            "private, no-cache"
        );
        let vary: Vec<&str> = first
            .headers()
            .get_all(header::VARY)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert!(vary.contains(&"Authorization"), "vary: {vary:?}");
        assert!(vary.contains(&"Cookie"), "vary: {vary:?}");

        let same = response(Some(&format!("\"other\", W/{tag}")), "one");
        assert_eq!(same.status(), StatusCode::NOT_MODIFIED);
        let body = axum::body::to_bytes(same.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(body.is_empty());

        let changed = response(Some(&tag), "two");
        assert_eq!(changed.status(), StatusCode::OK);
        assert_ne!(
            changed
                .headers()
                .get(header::ETAG)
                .unwrap()
                .to_str()
                .unwrap(),
            tag
        );
        let body = axum::body::to_bytes(changed.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(String::from_utf8(body.to_vec()).unwrap().contains("two"));
    }

    #[tokio::test]
    async fn revalidate_version_returns_a_weak_etag() {
        let request = get_request(None);
        let Revalidate::Proceed(headers) = revalidate_version(&request, &["v1", "v2"]).unwrap()
        else {
            panic!("expected Proceed");
        };
        let etag = headers.get(header::ETAG).unwrap().to_str().unwrap();
        assert!(etag.starts_with("W/\""), "etag {etag}");

        let request = get_request(Some(etag));
        let Revalidate::NotModified(response) =
            revalidate_version(&request, &["v1", "v2"]).unwrap()
        else {
            panic!("expected NotModified");
        };
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);

        // A different revision is not covered by the old tag.
        let request = get_request(Some(etag));
        assert!(matches!(
            revalidate_version(&request, &["v1", "v3"]).unwrap(),
            Revalidate::Proceed(_)
        ));
    }

    #[tokio::test]
    async fn body_read_for_a_complete_representation_is_the_encoded_body() {
        let request = get_request(None);
        let response = write_conditional_json(&request, &serde_json::json!({"a": 1})).unwrap();
        let expected = format!("\"{}\"", hex::encode(Sha256::digest(b"{\"a\":1}\n")));
        assert_eq!(
            response
                .headers()
                .get(header::ETAG)
                .unwrap()
                .to_str()
                .unwrap(),
            expected
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), b"{\"a\":1}\n");
    }
}
