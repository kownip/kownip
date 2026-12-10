//! The authenticated GET the whole client is built on, and the image
//! configuration. Port of `internal/catalog/metadata/tmdb/client.go`.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::metadata::{Error, PosterResolver, Result};
use moss_platform::timestamp::{Duration, SECOND};

use super::{
    Client, FALLBACK_IMG_SIZE, MAX_429_RETRIES, MAX_5XX_RETRIES, MAX_BODY, MAX_RETRY_AFTER,
    SEARCH_POSTER_SIZE, USER_AGENT,
};

/// The cached `/configuration` answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageConfig {
    /// The CDN base URL.
    pub base_url: String,
    /// The advertised poster sizes.
    pub poster_sizes: Vec<String>,
    /// The advertised backdrop sizes.
    pub backdrop_sizes: Vec<String>,
    /// The advertised still sizes.
    pub still_sizes: Vec<String>,
    /// The advertised profile (person photo) sizes.
    pub profile_sizes: Vec<String>,
}

/// Go's `url.QueryEscape`.
pub(crate) fn query_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Go's `url.Values.Encode`: keys sorted, each pair escaped.
pub(crate) fn encode_query(values: &BTreeMap<String, String>) -> String {
    values
        .iter()
        .map(|(key, value)| format!("{}={}", query_escape(key), query_escape(value)))
        .collect::<Vec<_>>()
        .join("&")
}

impl Client {
    /// Performs an authenticated GET and returns the body of a 200 response.
    /// Errors never contain the API key.
    pub(crate) async fn get(&self, path: &str, query: BTreeMap<String, String>) -> Result<Vec<u8>> {
        let secret = self.api_key();
        if !secret.is_set() {
            return Err(Error::NotConfigured);
        }
        // Go built every request with the caller's context; the refresh scopes
        // its token around the provider call.
        let cancel = crate::metadata::current_cancel();
        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Err(Error::Canceled);
        }
        let never = tokio_util::sync::CancellationToken::new();
        let cancel_ref = cancel.as_ref().unwrap_or(&never);
        let key = secret.reveal().to_string();
        let bearer = key.starts_with("eyJ"); // v4 read access token (JWT)
        let mut query = query;
        if !bearer {
            query.insert("api_key".to_string(), key.clone());
        }
        let url = format!("{}{}?{}", self.base, path, encode_query(&query));

        let mut n429 = 0;
        let mut n5xx = 0;
        loop {
            if let Some(limiter) = &self.limiter {
                limiter
                    .wait_cancelled(crate::metadata::is_task_traffic(), cancel_ref)
                    .await?;
            }
            let mut request = self
                .hc
                .get(&url)
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .header(reqwest::header::ACCEPT, "application/json");
            if bearer {
                request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"));
            }
            let sent = tokio::select! {
                _ = cancel_ref.cancelled() => return Err(Error::Canceled),
                sent = request.send() => sent,
            };
            let response = match sent {
                Ok(response) => response,
                Err(e) => {
                    return Err(Error::Unavailable(format!(
                        "tmdb: GET {path}: {}",
                        transport_message(&e)
                    )))
                }
            };
            let status = response.status();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(|value| value.to_string());
            let body = match read_body(response).await {
                Ok(body) => body,
                Err(e) => return Err(Error::Message(format!("tmdb: read {path}: {e}"))),
            };

            match status {
                reqwest::StatusCode::OK => return Ok(body),
                reqwest::StatusCode::NOT_FOUND => {
                    return Err(Error::not_found(format!(
                        "tmdb: GET {path}: metadata: not found"
                    )))
                }
                reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
                    return Err(Error::Message(format!(
                        "tmdb: GET {path}: HTTP {}: API key or token rejected",
                        status.as_u16()
                    )))
                }
                reqwest::StatusCode::TOO_MANY_REQUESTS if n429 < MAX_429_RETRIES => {
                    n429 += 1;
                    sleep(retry_after_duration(retry_after.as_deref()), cancel_ref).await?;
                }
                s if s.is_server_error() && n5xx < MAX_5XX_RETRIES => {
                    n5xx += 1;
                    sleep(self.backoff * i64::from(n5xx), cancel_ref).await?;
                }
                s if s == reqwest::StatusCode::TOO_MANY_REQUESTS || s.is_server_error() => {
                    return Err(Error::Unavailable(format!(
                        "tmdb: GET {path}: HTTP {}: metadata: provider unavailable",
                        s.as_u16()
                    )));
                }
                other => {
                    return Err(Error::Message(format!(
                        "tmdb: GET {path}: HTTP {}",
                        other.as_u16()
                    )))
                }
            }
        }
    }

    /// The cached `/configuration`, fetched on first use.
    pub(crate) async fn images(&self) -> Result<Arc<ImageConfig>> {
        // The lock is held across the fetch so concurrent callers share one
        // request, as Go's cfgMu does.
        let mut guard = self.cfg.lock().await;
        if let Some(cached) = guard.as_ref() {
            return Ok(Arc::new(cached.clone()));
        }
        let body = self.get("/configuration", BTreeMap::new()).await?;
        let parsed: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| Error::Message(format!("tmdb: decode configuration: {e}")))?;
        let images = parsed.get("images").cloned().unwrap_or_default();
        let secure = images
            .get("secure_base_url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if secure.is_empty() {
            return Err(Error::Message(
                "tmdb: configuration has no secure_base_url".to_string(),
            ));
        }
        let list = |key: &str| -> Vec<String> {
            images
                .get(key)
                .and_then(|value| value.as_array())
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let config = ImageConfig {
            base_url: secure,
            poster_sizes: list("poster_sizes"),
            backdrop_sizes: list("backdrop_sizes"),
            still_sizes: list("still_sizes"),
            profile_sizes: list("profile_sizes"),
        };
        *guard = Some(config.clone());
        Ok(Arc::new(config))
    }
}

/// The message of a reqwest failure without the URL (which carries api_key).
fn transport_message(error: &reqwest::Error) -> String {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    let mut last = error.to_string();
    while let Some(current) = source {
        if let Some(inner) = current.source() {
            last = inner.to_string();
            source = Some(inner);
        } else {
            break;
        }
    }
    last
}

async fn read_body(response: reqwest::Response) -> std::result::Result<Vec<u8>, String> {
    let mut response = response;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(format!("response exceeds {MAX_BODY} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Parses a `Retry-After` value (seconds), capped at [`MAX_RETRY_AFTER`]. A
/// missing or bad value waits one second.
pub(crate) fn retry_after_duration(header: Option<&str>) -> Duration {
    let mut delay = SECOND;
    if let Some(value) = header {
        if let Ok(seconds) = value.trim().parse::<i64>() {
            delay = Duration(seconds * SECOND.0);
        }
    }
    Duration(delay.0.clamp(0, MAX_RETRY_AFTER.0))
}

async fn sleep(delay: Duration, cancel: &tokio_util::sync::CancellationToken) -> Result<()> {
    if delay.0 > 0 {
        tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Canceled),
            _ = tokio::time::sleep(delay.std()) => {}
        }
    }
    Ok(())
}

/// Returns `want` if TMDB advertises it, else `original`.
pub(crate) fn pick_size(sizes: &[String], want: &str) -> String {
    if sizes.iter().any(|size| size == want) {
        want.to_string()
    } else {
        FALLBACK_IMG_SIZE.to_string()
    }
}

#[async_trait::async_trait]
impl PosterResolver for Client {
    async fn poster_url(&self, path: &str) -> Result<String> {
        if path.is_empty() {
            return Ok(String::new());
        }
        let config = self.images().await?;
        Ok(format!(
            "{}/{}/{}",
            config.base_url.trim_end_matches('/'),
            pick_size(&config.poster_sizes, SEARCH_POSTER_SIZE),
            path.trim_start_matches('/')
        ))
    }
}
