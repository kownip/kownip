//! The one byte server: a catalog file's bytes over HTTP, for the download
//! link (`/video/<token>/download/...`), the per-file URLs (`/x/...`) and
//! WebDAV GET and HEAD (`/dav/...`). The caller has already decided the
//! request may read the file; this module only serves it.
//!
//! The body is the file's bytes as they are on disk, or for an on-demand
//! file (a `.kownip-stream` marker) the stream's bytes, read through the
//! storage layer in chunks on blocking threads. A single `Range` is
//! honoured. When the client goes away the body is dropped, which cancels a
//! read that is waiting on a download engine (the same read cancellation
//! vod's requests use).
//!
//! The name the file is served under is its export name
//! ([`super::tree::export_rel`]), which also gives the `Content-Type`. The
//! validators come from the catalog: `ETag` is the file's catalog version
//! and `Last-Modified` its catalog time, so a conditional request
//! (`If-None-Match`, `If-Range`) is answered without opening the source, and
//! they match what the export tree lists.
//!
//! An on-demand file whose source is not available (the engine is not
//! running, the provider or torrent is gone, the provider cannot be reached)
//! answers 503 `text/plain` with [`Unavailable::message`]; the
//! [`REASON_HEADER`] header carries [`Unavailable::reason`].

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::catalog::VideoFile;
use crate::storage::stream::{self, Marker, Opener, Unavailable};
use crate::timestamp::Timestamp;
use crate::vodengine::File;

/// The header a 503 for an unavailable source names the reason in
/// ([`Unavailable::reason`]).
pub const REASON_HEADER: HeaderName = HeaderName::from_static("x-kownip-unavailable");

/// How many bytes one read of the body asks the storage layer for.
pub const CHUNK: usize = 256 << 10;

/// How a client should treat the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Save to a file (the download link).
    Attachment,
    /// Use in place (a player, a media server, a mount).
    Inline,
}

/// What a file on disk is: the name it is served under and its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// The export name (the last segment of its export path).
    pub name: String,
    /// The size in bytes: the stream's size for a marker.
    pub size: u64,
    /// The marker, for an on-demand file that could be read.
    pub marker: Option<Marker>,
}

/// Describes the file `rel` under `root` from disk: its export name, its
/// size and its marker. Reads only the file's metadata, and the small marker
/// file for an on-demand file, never the stream. An unsafe path, a missing
/// file and anything that is not a regular file are `NotFound`. Blocks: run
/// it on a blocking thread.
pub fn describe(root: &str, rel: &str) -> std::io::Result<Described> {
    let not_found = || std::io::Error::from(std::io::ErrorKind::NotFound);
    let path = crate::storage::local::file_path(root, rel).ok_or_else(not_found)?;
    let meta = std::fs::metadata(&path)?;
    if !meta.is_file() {
        return Err(not_found());
    }
    let marker = stream::is_marker(rel)
        .then(|| stream::read_marker(&path))
        .flatten();
    let export = super::tree::export_rel(rel, marker.as_ref().map(Marker::name));
    Ok(Described {
        name: super::tree::file_name(&export).to_string(),
        size: marker.as_ref().map_or(meta.len(), Marker::size),
        marker,
    })
}

/// The parts of a request the byte server reads.
struct Ask {
    method: Method,
    range: Option<String>,
    if_none_match: Option<String>,
    if_range: Option<String>,
}

impl Ask {
    fn of(headers: &HeaderMap, method: Method) -> Ask {
        let text = |name: header::HeaderName| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        };
        Ask {
            method,
            range: text(header::RANGE),
            if_none_match: text(header::IF_NONE_MATCH),
            if_range: text(header::IF_RANGE),
        }
    }
}

/// The catalog's validators of a file.
struct Validators {
    /// The strong entity tag, quoted; `None` when the version cannot be one.
    etag: Option<String>,
    /// The modified time as an HTTP date; `None` when the time is not set.
    last_modified: Option<String>,
    /// The modified time in whole seconds.
    modified_secs: i64,
}

impl Validators {
    fn of(file: &VideoFile) -> Validators {
        Validators {
            etag: etag(&file.version),
            last_modified: http_date(file.mtime),
            modified_secs: file.mtime.0.div_euclid(1000),
        }
    }

    /// Whether an `If-None-Match` value matches (weak comparison).
    fn none_match(&self, value: &str) -> bool {
        let Some(etag) = &self.etag else {
            return false;
        };
        value
            .split(',')
            .map(str::trim)
            .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag.as_str())
    }

    /// Whether an `If-Range` value matches: the same strong entity tag, or
    /// exactly the `Last-Modified` date.
    fn range_matches(&self, value: &str) -> bool {
        let value = value.trim();
        if value.starts_with('"') || value.starts_with("W/") {
            return self.etag.as_deref() == Some(value);
        }
        self.last_modified.is_some()
            && chrono::DateTime::parse_from_rfc2822(value)
                .is_ok_and(|date| date.timestamp() == self.modified_secs)
    }

    fn apply(&self, headers: &mut HeaderMap) {
        if let Some(value) = self
            .etag
            .as_deref()
            .and_then(|v| HeaderValue::from_str(v).ok())
        {
            headers.insert(header::ETAG, value);
        }
        if let Some(value) = self
            .last_modified
            .as_deref()
            .and_then(|v| HeaderValue::from_str(v).ok())
        {
            headers.insert(header::LAST_MODIFIED, value);
        }
    }
}

/// The strong entity tag of a file whose catalog version is `version`,
/// quoted, as the byte server sends it in `ETag` (and WebDAV lists it in
/// `getetag`); `None` when the version cannot be one.
pub fn etag(version: &str) -> Option<String> {
    (!version.is_empty()
        && version
            .bytes()
            .all(|b| b == 0x21 || (0x23..=0x7e).contains(&b)))
    .then(|| format!("\"{version}\""))
}

/// `at` as an HTTP date (`Sun, 06 Nov 1994 08:49:37 GMT`, RFC 1123), or
/// `None` for the not-set time.
pub fn http_date(at: Timestamp) -> Option<String> {
    if at.is_zero() {
        return None;
    }
    let date = chrono::DateTime::<chrono::Utc>::from_timestamp(at.0.div_euclid(1000), 0)?;
    Some(date.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

/// Serves `file`, which lives under `root`, for `request`. The caller has
/// checked the request may read it. `opener` opens on-demand files and
/// checks their source; `None` uses the process's opener.
pub async fn serve(
    file: &VideoFile,
    root: &str,
    disposition: Disposition,
    opener: Option<Arc<dyn Opener>>,
    request: Request,
) -> Response {
    let ask = Ask::of(request.headers(), request.method().clone());
    drop(request);
    let method = ask.method.clone();
    if method != Method::GET && method != Method::HEAD {
        let mut response = text_page(StatusCode::METHOD_NOT_ALLOWED, &method);
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }

    let validators = Validators::of(file);
    if ask
        .if_none_match
        .as_deref()
        .is_some_and(|value| validators.none_match(value))
    {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        let headers = response.headers_mut();
        validators.apply(headers);
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private"));
        return response;
    }

    let root_owned = root.to_string();
    let rel = file.rel_path.clone();
    let described = tokio::task::spawn_blocking(move || describe(&root_owned, &rel)).await;
    let described = match described {
        Ok(Ok(described)) => described,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return text_page(StatusCode::NOT_FOUND, &method)
        }
        Ok(Err(e)) => {
            tracing::error!(error = %e, file_id = %file.id, "bytes: stat the file");
            return text_page(StatusCode::INTERNAL_SERVER_ERROR, &method);
        }
        Err(e) => {
            tracing::error!(error = %e, file_id = %file.id, "bytes: stat task");
            return text_page(StatusCode::INTERNAL_SERVER_ERROR, &method);
        }
    };

    // An on-demand file whose source is gone answers at once, before an
    // open that would wait on the network.
    if let Some(marker) = &described.marker {
        let checked = match &opener {
            Some(opener) => opener.check(marker).await,
            None => stream::check(marker).await,
        };
        if let Err(unavailable) = checked {
            return unavailable_page(unavailable, &method);
        }
    }

    let id = file.id.clone();
    let root_owned = root.to_string();
    let rel = file.rel_path.clone();
    let opened = tokio::task::spawn_blocking(move || {
        crate::storage::local::open_file(&id, &root_owned, &rel, opener)
    })
    .await;
    let opened = match opened {
        Ok(Ok(opened)) => Arc::new(Opened(opened)),
        Ok(Err(e)) => {
            if let Some(unavailable) = e.downcast_ref::<Unavailable>() {
                return unavailable_page(*unavailable, &method);
            }
            if e.is(&crate::vodengine::ERR_NOT_FOUND) {
                return text_page(StatusCode::NOT_FOUND, &method);
            }
            tracing::error!(error = %e.message(), file_id = %file.id, "bytes: open the file");
            return text_page(StatusCode::INTERNAL_SERVER_ERROR, &method);
        }
        Err(e) => {
            tracing::error!(error = %e, file_id = %file.id, "bytes: open task");
            return text_page(StatusCode::INTERNAL_SERVER_ERROR, &method);
        }
    };

    // A Range under an If-Range that does not match is ignored: the client's
    // copy is stale, so it gets the whole file.
    let range = match (&ask.range, &ask.if_range) {
        (Some(_), Some(if_range)) if !validators.range_matches(if_range) => None,
        (range, _) => range.as_deref(),
    };
    let size = opened.0.size().max(0) as u64;
    let mut response = respond(opened, size, &described.name, disposition, range, &method);
    if response.status().is_success() {
        validators.apply(response.headers_mut());
    }
    response
}

/// Builds the answer for an opened file of `size` bytes and the request's
/// `Range` header, if any.
fn respond(
    file: Arc<Opened>,
    size: u64,
    name: &str,
    disposition: Disposition,
    range: Option<&str>,
    method: &Method,
) -> Response {
    let range = range
        .map(|value| parse_range(value, size))
        .unwrap_or(RangeAsk::Whole);
    let (status, start, end) = match range {
        RangeAsk::Whole => (StatusCode::OK, 0, size),
        RangeAsk::Part(start, end) => (StatusCode::PARTIAL_CONTENT, start, end),
        RangeAsk::Unsatisfiable => {
            let mut response = text_page(StatusCode::RANGE_NOT_SATISFIABLE, method);
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            response
                .headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            return response;
        }
    };

    let body = if method == Method::HEAD || start == end {
        Body::empty()
    } else {
        body(file, start, end)
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(name)),
    );
    if let Ok(value) = HeaderValue::from_str(&content_disposition(disposition, name)) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(end - start));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if status == StatusCode::PARTIAL_CONTENT {
        if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{}/{size}", end - 1)) {
            headers.insert(header::CONTENT_RANGE, value);
        }
    }
    response
}

/// An opened file, closed when the last reader lets go of it.
struct Opened(Box<dyn File>);

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}

/// What the body reads, one chunk at a time.
struct Reader {
    file: Arc<Opened>,
    at: u64,
    end: u64,
    /// Cancels a read under way; fired when the body is dropped.
    cancel: CancellationToken,
    _stop_on_drop: DropGuard,
}

/// The body over `start..end` of `file`. Each chunk is read on a blocking
/// thread with the body's cancellation as the read cancellation, so a client
/// that disconnects stops an on-demand read that is waiting on the network.
fn body(file: Arc<Opened>, start: u64, end: u64) -> Body {
    let cancel = CancellationToken::new();
    let reader = Reader {
        file,
        at: start,
        end,
        _stop_on_drop: cancel.clone().drop_guard(),
        cancel,
    };
    let stream = futures_util::stream::unfold(Some(reader), |reader| async move {
        let mut reader = reader?;
        if reader.at >= reader.end {
            return None;
        }
        let want = (reader.end - reader.at).min(CHUNK as u64) as usize;
        let file = Arc::clone(&reader.file);
        let cancel = reader.cancel.clone();
        let at = reader.at;
        let read = tokio::task::spawn_blocking(move || {
            stream::with_read_cancel(cancel, || {
                let mut buf = vec![0u8; want];
                let (n, error) = file.0.read_at(&mut buf, at as i64);
                buf.truncate(n);
                (buf, error)
            })
        })
        .await;
        match read {
            // A whole chunk, or the last bytes of the range.
            Ok((buf, None)) if buf.len() == want => {
                reader.at += want as u64;
                Some((Ok(Bytes::from(buf)), Some(reader)))
            }
            // A short read inside the range: the file ended early or the
            // download failed. The body ends with an error, so the client
            // sees a truncated transfer rather than a whole one.
            Ok((_, error)) => {
                let message = error
                    .map(|e| e.message().to_string())
                    .unwrap_or_else(|| "short read".to_string());
                Some((Err(std::io::Error::other(message)), None))
            }
            Err(e) => Some((Err(std::io::Error::other(e.to_string())), None)),
        }
    });
    Body::from_stream(stream)
}

/// What a `Range` header asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeAsk {
    /// No usable range: the whole file. A malformed header and a request for
    /// several ranges get this too (RFC 9110 lets a server ignore `Range`).
    Whole,
    /// Bytes `start..end` (end exclusive).
    Part(u64, u64),
    /// A well-formed range wholly past the end.
    Unsatisfiable,
}

/// Parses one `bytes=` range against a file of `size` bytes.
pub(crate) fn parse_range(value: &str, size: u64) -> RangeAsk {
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return RangeAsk::Whole;
    };
    let spec = spec.trim();
    if spec.contains(',') {
        return RangeAsk::Whole;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return RangeAsk::Whole;
    };
    let (first, last) = (first.trim(), last.trim());
    let number = |text: &str| -> Option<u64> {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    };
    if first.is_empty() {
        // A suffix: the last n bytes.
        let Some(n) = number(last) else {
            return RangeAsk::Whole;
        };
        if n == 0 || size == 0 {
            return RangeAsk::Unsatisfiable;
        }
        return RangeAsk::Part(size - n.min(size), size);
    }
    let Some(start) = number(first) else {
        return RangeAsk::Whole;
    };
    let end = if last.is_empty() {
        size
    } else {
        match number(last) {
            Some(last) if last >= start => last.saturating_add(1).min(size),
            _ => return RangeAsk::Whole,
        }
    };
    if start >= size {
        return RangeAsk::Unsatisfiable;
    }
    RangeAsk::Part(start, end)
}

/// The media type for a file name, by extension.
pub fn content_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mkv" | "mk3d" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "wmv" => "video/x-ms-wmv",
        "mpg" | "mpeg" => "video/mpeg",
        _ => "application/octet-stream",
    }
}

/// `attachment` or `inline`, with an ASCII `filename` for old clients and
/// the exact name as RFC 8187 `filename*`.
pub(crate) fn content_disposition(disposition: Disposition, name: &str) -> String {
    let kind = match disposition {
        Disposition::Attachment => "attachment",
        Disposition::Inline => "inline",
    };
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let exact = percent_encoding::utf8_percent_encode(name, ATTR_CHAR).to_string();
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{exact}")
}

/// Everything RFC 8187's `attr-char` does not allow.
const ATTR_CHAR: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

/// Everything a URL path segment must escape (RFC 3986 `unreserved` passes).
const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// `text` as one escaped URL path segment.
pub fn segment(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, SEGMENT).to_string()
}

/// A plain-text status page: the status text and a newline.
pub fn text_page(status: StatusCode, method: &Method) -> Response {
    let text = format!("{}\n", status.canonical_reason().unwrap_or(status.as_str()));
    plain(status, text, method)
}

/// The 503 for an on-demand file whose source is not available: the
/// message as text, the reason in [`REASON_HEADER`].
fn unavailable_page(unavailable: Unavailable, method: &Method) -> Response {
    let mut response = plain(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("{}\n", unavailable.message()),
        method,
    );
    response.headers_mut().insert(
        REASON_HEADER,
        HeaderValue::from_static(unavailable.reason()),
    );
    response
}

/// A `text/plain` page with `text` (no body for HEAD).
fn plain(status: StatusCode, text: String, method: &Method) -> Response {
    let length = text.len();
    let mut response = Response::new(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(text)
    });
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if method != Method::HEAD {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    response
}

#[cfg(test)]
mod tests;
