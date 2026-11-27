//! Saving a title's original file to the viewer's device.
//!
//! `POST /api/v1/files/{id}/download` checks that the user may see the file's
//! library and answers a signed link, issued by the same signer and with the
//! same lifetime as a playback link. The link is
//! `/video/<token>/download/<fileID>/<name>`, so the `/video/` mount's
//! signed-link check authorizes it as it does a playback path; the mount then
//! hands it to [`Downloads::serve`] instead of vod. The name segment is only
//! there so a browser saving the URL picks a sensible name; the
//! `Content-Disposition` the server sends is built from the catalog.
//!
//! The body is the file's bytes as they are on disk, or for an on-demand file
//! (a `.kownip-stream` marker) the stream's bytes, read through the storage
//! layer in chunks on blocking threads. A single `Range` is honoured. When the
//! client goes away the body is dropped, which cancels a read that is waiting
//! on a download engine (the same read cancellation vod's requests use).

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, Method, StatusCode};
use serde::Serialize;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::catalog::{self, Store};
use crate::platform::api::{self, Failure};
use crate::platform::identity;
use crate::playback::signedlink::Signer;
use crate::storage::stream::Opener;
use crate::timestamp::{Duration, Timestamp};
use crate::vodengine::File;

#[cfg(test)]
mod tests;

/// The protocol segment of a download link: `/video/<token>/download/...`.
pub const PROTOCOL: &str = "download";

/// How many bytes one read of the body asks the storage layer for.
const CHUNK: usize = 256 << 10;

/// The answer of `POST /api/v1/files/{id}/download`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileDownload {
    /// The signed link. Clients use it as it is.
    pub url: String,
    /// The name the file is saved under.
    pub file_name: String,
    /// The size in bytes.
    pub size: u64,
}

/// Issues download links and serves them.
pub struct Downloads {
    store: Arc<Store>,
    signer: Arc<Signer>,
    access: Option<Arc<dyn identity::Access>>,
    ttl: Arc<dyn Fn() -> Duration + Send + Sync>,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    /// Opens on-demand files; `None` uses the process's opener.
    opener: Option<Arc<dyn Opener>>,
}

impl Downloads {
    /// Builds the service. `ttl` is read at every issue, so a changed playback
    /// link lifetime applies to downloads at once.
    pub fn new(
        store: Arc<Store>,
        signer: Arc<Signer>,
        ttl: Arc<dyn Fn() -> Duration + Send + Sync>,
    ) -> Downloads {
        Downloads {
            store,
            signer,
            access: None,
            ttl,
            now: Arc::new(Timestamp::now),
            opener: None,
        }
    }

    /// Limits links to files in libraries the user may see; others are 404.
    pub fn with_access(mut self, access: Arc<dyn identity::Access>) -> Downloads {
        self.access = Some(access);
        self
    }

    /// Overrides the time source.
    pub fn with_clock(mut self, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Downloads {
        self.now = now;
        self
    }

    /// Opens on-demand files with `opener` instead of the process's one.
    pub fn with_opener(mut self, opener: Arc<dyn Opener>) -> Downloads {
        self.opener = Some(opener);
        self
    }

    /// Registers `POST /api/v1/files/{id}/download`. The link it issues is
    /// served by the `/video/` mount.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        let downloads = Arc::clone(self);
        crate::server::add(
            mux,
            "POST /api/v1/files/{id}/download",
            crate::server::Level::User,
            move |request| {
                let downloads = Arc::clone(&downloads);
                async move { api::finish(downloads.start(request).await) }
            },
        );
    }

    /// Answers the link for one file.
    async fn start(&self, request: Request) -> Result<Response, Failure> {
        let file_id = request
            .extensions()
            .get::<crate::http::PathParams>()
            .and_then(|params| params.get("id"))
            .unwrap_or_default()
            .to_string();
        let user = identity::user_from(request.extensions()).cloned();
        let not_found = || -> Failure { api::not_found("file", &file_id, "file not found").into() };

        let Some((file, root)) = self.locate(&file_id).await? else {
            return Err(not_found());
        };
        let visible = identity::can_see(user.as_ref(), self.access.as_deref(), &file.library_id)
            .await
            .map_err(|e| Failure::internal(DownloadError(e.to_string())))?;
        if !visible {
            return Err(not_found());
        }

        let rel = file.rel_path.clone();
        let described =
            tokio::task::spawn_blocking(move || crate::storage::local::describe_file(&root, &rel))
                .await
                .map_err(|e| Failure::internal(DownloadError(e.to_string())))?;
        let (file_name, size) = match described {
            Ok(described) => described,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found()),
            Err(e) => {
                return Err(Failure::internal(DownloadError(format!(
                    "file {file_id}: {e}"
                ))))
            }
        };

        let token = self.signer.issue(&file.id, (self.ttl)(), (self.now)());
        let answer = FileDownload {
            url: format!(
                "/video/{token}/{PROTOCOL}/{}/{}",
                segment(&file.id),
                segment(&file_name)
            ),
            file_name,
            size,
        };
        Ok(api::write_json(StatusCode::OK, &answer))
    }

    /// The catalog row and library root of a present file, or `None` when the
    /// file is unknown or removed.
    async fn locate(&self, file_id: &str) -> Result<Option<(catalog::VideoFile, String)>, Failure> {
        let internal = |e: catalog::Error| Failure::internal(DownloadError(e.to_string()));
        let file = match self.store.get_video_file(file_id).await {
            Ok(file) if !file.removed() => file,
            Ok(_) | Err(catalog::Error::NotFound) => return Ok(None),
            Err(e) => return Err(internal(e)),
        };
        let library = match self.store.get_library(&file.library_id).await {
            Ok(library) => library,
            Err(catalog::Error::NotFound) => return Ok(None),
            Err(e) => return Err(internal(e)),
        };
        Ok(Some((file, library.root_path)))
    }

    /// Serves the file `file_id` for a request whose signed link the `/video/`
    /// mount has already verified for that file.
    pub async fn serve(&self, file_id: &str, request: Request) -> Response {
        let method = request.method().clone();
        let range = request
            .headers()
            .get(header::RANGE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        drop(request);
        if method != Method::GET && method != Method::HEAD {
            let mut response = text_page(StatusCode::METHOD_NOT_ALLOWED, &method);
            response
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return response;
        }
        let (file, root) = match self.locate(file_id).await {
            Ok(Some(found)) => found,
            Ok(None) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => {
                tracing::error!(error = %e, file_id, "download: look the file up");
                return text_page(StatusCode::INTERNAL_SERVER_ERROR, &method);
            }
        };

        let opener = self.opener.clone();
        let id = file.id.clone();
        let rel = file.rel_path.clone();
        let opened = tokio::task::spawn_blocking(move || open(&id, &root, &rel, opener)).await;
        let (name, opened) = match opened {
            Ok(Ok(opened)) => opened,
            Ok(Err(Missing)) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => {
                tracing::error!(error = %e, file_id, "download: open task");
                return text_page(StatusCode::INTERNAL_SERVER_ERROR, &method);
            }
        };
        let opened = Arc::new(Opened(opened));
        let size = opened.0.size().max(0) as u64;
        respond(opened, size, &name, range.as_deref(), &method)
    }
}

/// The file cannot be served: it is gone, or could not be opened (logged).
struct Missing;

/// Opens the file and finds the name it is saved under. Runs on a blocking
/// thread.
fn open(
    id: &str,
    root: &str,
    rel: &str,
    opener: Option<Arc<dyn Opener>>,
) -> Result<(String, Box<dyn File>), Missing> {
    let (name, _) = crate::storage::local::describe_file(root, rel).map_err(|e| {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::error!(error = %e, file_id = id, "download: stat the file");
        }
        Missing
    })?;
    let file = crate::storage::local::open_file(id, root, rel, opener).map_err(|e| {
        if !e.is(&crate::vodengine::ERR_NOT_FOUND) {
            tracing::error!(error = %e.message(), file_id = id, "download: open the file");
        }
        Missing
    })?;
    Ok((name, file))
}

/// Builds the answer for an opened file of `size` bytes and the request's
/// `Range` header, if any.
fn respond(
    file: Arc<Opened>,
    size: u64,
    name: &str,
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
    if let Ok(value) = HeaderValue::from_str(&content_disposition(name)) {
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
            crate::storage::stream::with_read_cancel(cancel, || {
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
enum RangeAsk {
    /// No usable range: the whole file. A malformed header and a request for
    /// several ranges get this too (RFC 9110 lets a server ignore `Range`).
    Whole,
    /// Bytes `start..end` (end exclusive).
    Part(u64, u64),
    /// A well-formed range wholly past the end.
    Unsatisfiable,
}

/// Parses one `bytes=` range against a file of `size` bytes.
fn parse_range(value: &str, size: u64) -> RangeAsk {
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
fn content_type(name: &str) -> &'static str {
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

/// `attachment` with an ASCII `filename` for old clients and the exact name
/// as RFC 8187 `filename*`.
fn content_disposition(name: &str) -> String {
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
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{exact}")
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
fn segment(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, SEGMENT).to_string()
}

/// A plain-text status page, as the `/video/` mount answers its refusals.
fn text_page(status: StatusCode, method: &Method) -> Response {
    let text = format!("{}\n", status.canonical_reason().unwrap_or(status.as_str()));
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

/// A failure the client sees as a 500.
#[derive(Debug)]
struct DownloadError(String);

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "download: {}", self.0)
    }
}

impl std::error::Error for DownloadError {}
