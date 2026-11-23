//! Fetching from an indexer over HTTP: build the URL, send it, read the
//! answer.

use std::time::Duration;

use thiserror::Error;

use super::{parse_caps, parse_results, search_url, Caps, Feed, IndexerRelease, ParseError, Query};
use super::{UrlError, MAX_PAGE};

/// How long one indexer call may take.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// The largest answer read, in bytes.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// A failed indexer call. The text never holds the URL (it carries the API
/// key).
#[derive(Debug, Clone, Error, PartialEq)]
pub enum FetchError {
    /// The request could not be built.
    #[error(transparent)]
    Url(#[from] UrlError),
    /// The indexer could not be reached.
    #[error("indexer: cannot connect: {0}")]
    Connect(String),
    /// The indexer refused the API key or the account.
    #[error("indexer: the API key was refused")]
    Auth,
    /// An HTTP error status.
    #[error("indexer: HTTP {0}")]
    Http(u16),
    /// The answer is too large.
    #[error("indexer: the answer is larger than 16 MiB")]
    TooLarge,
    /// The answer could not be read.
    #[error(transparent)]
    Parse(ParseError),
}

impl From<ParseError> for FetchError {
    fn from(e: ParseError) -> FetchError {
        if e.is_auth() {
            FetchError::Auth
        } else {
            FetchError::Parse(e)
        }
    }
}

/// The HTTP client for indexer calls.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .unwrap_or_default()
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<String, FetchError> {
    let response = http
        .get(url)
        .header(
            reqwest::header::ACCEPT,
            "application/rss+xml, application/xml, text/xml",
        )
        .send()
        .await
        .map_err(|e| FetchError::Connect(e.without_url().to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(FetchError::Auth);
    }
    if !status.is_success() {
        return Err(FetchError::Http(status.as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_BODY as u64)
    {
        return Err(FetchError::TooLarge);
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| FetchError::Connect(e.without_url().to_string()))?;
    if bytes.len() > MAX_BODY {
        return Err(FetchError::TooLarge);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Asks `feed` what it supports.
pub async fn fetch_caps(http: &reqwest::Client, feed: &Feed) -> Result<Caps, FetchError> {
    let url = search_url(feed, &Caps::default(), &Query::Caps, 0)?;
    Ok(parse_caps(&fetch(http, &url).await?)?)
}

/// Runs `query` against `feed` and reads up to `pages` pages of results.
/// Reading stops early at a page shorter than the page size.
pub async fn fetch_results(
    http: &reqwest::Client,
    feed: &Feed,
    caps: &Caps,
    query: &Query,
    pages: u32,
) -> Result<Vec<IndexerRelease>, FetchError> {
    let page_size = caps.limit_max.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE);
    let mut out = Vec::new();
    for page in 0..pages.max(1) {
        let url = search_url(feed, caps, query, page * page_size)?;
        let items = parse_results(&fetch(http, &url).await?)?;
        let short = (items.len() as u32) < page_size;
        out.extend(items);
        if short {
            break;
        }
    }
    Ok(out)
}
