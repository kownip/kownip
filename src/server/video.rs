//! The `/video/` mount: vod's media handler behind the signed-link check.
//! Port of the `/video/` wiring in `internal/server/server.go` and the session
//! tracker in `internal/server/sessions.go`.
//!
//! Go mounted `http.StripPrefix("/video", signer.Middleware(trackSessions(reg,
//! counter.Wrap(engine.Handler()))))`. The Rust port does the same in one
//! handler: verify the token, credit the session, count the media bytes, then
//! hand the request to vod through [`moss_vodengine::Engine::serve`], which
//! runs off the async runtime (handoff O4).
//!
//! A signed path whose protocol segment is `download` is an original-file
//! download ([`moss_files::download`]), and one whose segment is `file` is a
//! direct play: the same token check, then the file's bytes instead of vod
//! (an attachment for a download, inline for a player).

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderName, HeaderValue, StatusCode};

use moss_files::download::Downloads;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::{self, Counter};
use moss_playback::sessions::Registry;
use moss_playback::signedlink::{Reject, Signer};
use moss_vodengine::{Headers, VodRequest, VodResponse};

/// Serve `/video/` requests: verify, track, then let vod answer.
pub struct VideoMount {
    signer: Arc<Signer>,
    engine: Arc<dyn moss_vodengine::Engine>,
    counter: Arc<Counter>,
    sessions: Option<Arc<Registry>>,
    /// Serves `/video/<token>/download/...` and `/video/<token>/file/...`;
    /// `None` leaves those paths to vod.
    downloads: Option<Arc<Downloads>>,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl VideoMount {
    /// Builds the mount. `sessions` may be `None`, which credits nothing.
    pub fn new(
        signer: Arc<Signer>,
        engine: Arc<dyn moss_vodengine::Engine>,
        counter: Arc<Counter>,
        sessions: Option<Arc<Registry>>,
    ) -> VideoMount {
        VideoMount {
            signer,
            engine,
            counter,
            sessions,
            downloads: None,
            now: Arc::new(Timestamp::now),
        }
    }

    /// Serves original-file downloads: a signed path whose protocol segment
    /// is `download` goes to `downloads` instead of vod.
    pub fn with_downloads(mut self, downloads: Arc<Downloads>) -> VideoMount {
        self.downloads = Some(downloads);
        self
    }

    /// Overrides the time source, so a test can pin a link's validity.
    pub fn with_clock(mut self, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> VideoMount {
        self.now = now;
        self
    }

    /// Registers the mount on `mux`. Go registers it without the session gate:
    /// the signed link is `/video/`'s authority.
    pub fn routes(self: &Arc<Self>, mux: &mut moss_platform::api::Mux) {
        let mount = Arc::clone(self);
        mux.handle("/video/", move |request: Request| {
            let mount = Arc::clone(&mount);
            async move { mount.handle(request).await }
        });
    }

    /// Serves one `/video/` request.
    async fn handle(&self, request: Request) -> Response {
        let now = (self.now)();
        let escaped = request.uri().path().to_string();
        // Go strips "/video" before the signer sees the path.
        let rest = escaped
            .strip_prefix("/video")
            .unwrap_or(&escaped)
            .to_string();
        let authorized = match self.signer.authorize(&rest, now) {
            Ok(authorized) => authorized,
            Err(reject) => return reject_page(reject, request.method()),
        };

        // The session tracker needs the verified claim and sets the
        // per-session byte sink. A request without a session claim, or for a
        // session the registry does not know, is served unchanged.
        let mut sink = None;
        if let Some(sessions) = &self.sessions {
            if !authorized.session_id.is_empty() {
                sessions.touch(&authorized.session_id, now);
                let sessions = Arc::clone(sessions);
                let id = authorized.session_id.clone();
                let clock = Arc::clone(&self.now);
                sink = Some(mediabytes::Sink(Arc::new(move |n| {
                    sessions.add_bytes(&id, n, (clock)());
                })));
            }
        }

        // An original-file download or a direct play: the token names the
        // file, and the signer checked that the path's file id is that file.
        if let Some(downloads) = &self.downloads {
            if let Some(rest) = authorized
                .path
                .strip_prefix(&format!("/{}/", moss_files::download::PROTOCOL))
            {
                let file_id = rest.split('/').next().unwrap_or_default();
                let response = downloads.serve(file_id, request).await;
                return self.counter.wrap(sink, response);
            }
            if let Some(rest) = authorized
                .path
                .strip_prefix(&format!("/{}/", moss_playback::selection::PROTOCOL_FILE))
            {
                let file_id = rest.split('/').next().unwrap_or_default();
                let response = downloads.play(file_id, request).await;
                return self.counter.wrap(sink, response);
            }
        }

        let response = self
            .engine
            .serve(vod_request(
                &request,
                authorized.path.clone(),
                authorized.escaped_path,
            ))
            .await;
        let response = vod_response(response, request.method());
        self.counter.wrap(sink, response)
    }
}

/// Builds the vod request: method, still-escaped path, raw query and the
/// lower-case header map.
fn vod_request(request: &Request, path: String, escaped_path: String) -> VodRequest {
    let _ = path;
    let mut headers = Headers::new();
    for (name, value) in request.headers() {
        headers.add(name.as_str(), value.as_bytes().to_vec());
    }
    VodRequest {
        method: request.method().as_str().to_string(),
        path: escaped_path,
        query: request
            .uri()
            .query()
            .unwrap_or_default()
            .as_bytes()
            .to_vec(),
        headers,
        ..VodRequest::default()
    }
}

/// Copies vod's answer onto an axum response without changing a byte or a
/// header value, and applies net/http's implicit framing for the pages vod
/// leaves without a `Content-Length`.
fn vod_response(response: VodResponse, method: &http::Method) -> Response {
    let status = StatusCode::from_u16(response.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body_allowed = body_allowed_for_status(response.status);
    let has_content_length = response.headers.contains_key("content-length");
    let length = response.body.len();

    let mut out = Response::new(if body_allowed && method != http::Method::HEAD {
        Body::from(response.body)
    } else {
        Body::empty()
    });
    *out.status_mut() = status;
    let headers = out.headers_mut();
    for (name, value) in &response.headers {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        let Ok(value) = HeaderValue::from_bytes(value.as_bytes()) else {
            continue;
        };
        headers.append(name, value);
    }
    // net/http's chunkWriter computes a Content-Length for a page that fits its
    // 2048-byte pre-chunk buffer and chunks a larger one. A HEAD over the
    // buffer carries neither.
    if !has_content_length && body_allowed && length <= 2048 && method != http::Method::HEAD {
        if let Ok(value) = HeaderValue::from_str(&length.to_string()) {
            headers.insert(header::CONTENT_LENGTH, value);
        }
    }
    out
}

/// Whether a status carries a response body at all.
fn body_allowed_for_status(status: u16) -> bool {
    !(status == 204 || status == 304 || (100..200).contains(&status))
}

/// Go's `http.Error` page for a refused link: the status text with a newline,
/// `text/plain`, and `nosniff`.
fn reject_page(reject: Reject, method: &http::Method) -> Response {
    let (status, text) = match reject {
        Reject::NotFound => (StatusCode::NOT_FOUND, "404 page not found"),
        Reject::Unauthorized => (StatusCode::UNAUTHORIZED, "Unauthorized"),
        Reject::Forbidden => (StatusCode::FORBIDDEN, "Forbidden"),
    };
    let body = format!("{text}\n");
    let mut response = Response::new(if method == http::Method::HEAD {
        Body::empty()
    } else {
        Body::from(body.clone())
    });
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if method != http::Method::HEAD {
        if let Ok(value) = HeaderValue::from_str(&body.len().to_string()) {
            headers.insert(header::CONTENT_LENGTH, value);
        }
    }
    response
}

#[cfg(test)]
mod engine_tests;
