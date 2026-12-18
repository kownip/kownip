//! The WebDAV server: a folder tree over HTTP for players, file managers and
//! `rclone` (Infuse, VLC, Kodi, Finder). It is read-only, but for the uploads a
//! root takes ([`Root::takes_upload`]).
//!
//! `/dav/` holds roots ([`Root`]); each is one tree. `/dav/library/`
//! ([`library::Library`]) is the export tree ([`crate::tree`]): the
//! libraries the key's user may see, then the folders of each file's path,
//! then the files. While kownip downloads, the Usenet downloaders' jobs are
//! two more roots for administrators' keys (`moss-usenet-api`): `/dav/content/`
//! holds the files of completed jobs, and a `PUT` of an NZB under `/dav/nzbs/`
//! adds a job.
//!
//! - Off unless `KOWNIP_EXPORT_WEBDAV_ENABLED` is `true` ([`Switch`], live).
//!   Off, every request is the router's own 404, as if the route did not
//!   exist.
//! - HTTP Basic: the user name is anything (it is logged), the password is
//!   an access key's secret. No auth, a wrong secret, a revoked key or a key
//!   of a disabled user is 401 with `WWW-Authenticate: Basic
//!   realm="kownip"`. What a key sees is its user's library visibility,
//!   checked on every request.
//! - `OPTIONS` (`DAV: 1`), `PROPFIND` of depth 0 or 1, `GET` and `HEAD`.
//!   A PROPFIND with no `Depth` or depth infinity is 403 with the
//!   `propfind-finite-depth` precondition. A PROPFIND body is checked
//!   (malformed is 400) and otherwise ignored: the answer is always the
//!   fixed property set. Every other method is 405, also `PUT` on a path no
//!   root takes uploads at.
//! - `GET` and `HEAD` of a file go through the byte server
//!   ([`crate::bytes`]) unchanged, `inline`. Of a folder they are 405:
//!   there is no HTML listing.
//! - A path is decoded one segment at a time. A segment that decodes to
//!   `.`, `..`, or holds `/` or NUL, or is not UTF-8, is 400; nothing is
//!   resolved. (A literal `..` never gets here: the router redirects any
//!   path that needs cleaning, as it does for every route.)
//! - Listing reads the database only, never a source: browsing never starts
//!   a Usenet or torrent read.
//!
//! The secret never reaches a log: nothing here logs a header, the request
//! log skips `/dav/` (it logs `/api/` only), and the log scrubber hides an
//! `Authorization` value wherever one is written.

pub mod library;
pub mod xml;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::response::{IntoResponse as _, Redirect, Response};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http::{header, HeaderMap, HeaderValue, Method, StatusCode};

use crate::bytes::text_page;
use crate::keys::{Holder, Keys};
use moss_platform::timestamp::Timestamp;

/// The path prefix of the server.
pub const PREFIX: &str = "/dav/";

/// The `WWW-Authenticate` value of a 401.
pub const CHALLENGE: &str = "Basic realm=\"kownip\"";

/// The methods the server serves.
pub const ALLOW: &str = "OPTIONS, PROPFIND, GET, HEAD";

/// The methods of a path a root takes uploads at.
pub const ALLOW_UPLOAD: &str = "OPTIONS, PROPFIND, GET, HEAD, PUT";

/// The methods a folder serves (no GET: there is no HTML listing).
pub const ALLOW_FOLDER: &str = "OPTIONS, PROPFIND";

/// The largest PROPFIND body read, in bytes.
pub const MAX_BODY: usize = 64 << 10;

/// The `KOWNIP_EXPORT_WEBDAV_ENABLED` setting, as the server reads it on
/// every request.
#[derive(Debug, Default)]
pub struct Switch(AtomicBool);

impl Switch {
    /// A switch that starts `on` or off.
    pub fn new(on: bool) -> Switch {
        Switch(AtomicBool::new(on))
    }

    /// Turns the server on or off.
    pub fn set(&self, on: bool) {
        self.0.store(on, Ordering::Relaxed);
    }

    /// Whether the server is on.
    pub fn on(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a PROPFIND lists of one resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Props {
    /// The resource's path under `/dav/`, one decoded segment each; empty
    /// for `/dav/` itself.
    pub path: Vec<String>,
    /// Whether it is a folder.
    pub collection: bool,
    /// The size in bytes (files only).
    pub size: Option<u64>,
    /// The media type (files only).
    pub content_type: Option<&'static str>,
    /// The modified time, when known.
    pub modified: Option<Timestamp>,
    /// The entity tag, quoted, as the byte server sends it (files only).
    pub etag: Option<String>,
}

impl Props {
    /// A folder at `path`.
    pub fn folder(path: Vec<String>, modified: Option<Timestamp>) -> Props {
        Props {
            path,
            collection: true,
            size: None,
            content_type: None,
            modified,
            etag: None,
        }
    }

    /// The name shown for it: its last segment, or `kownip` for `/dav/`.
    pub fn display_name(&self) -> &str {
        self.path.last().map_or("kownip", String::as_str)
    }

    /// The same resource under `root`'s name.
    fn under(mut self, root: &str) -> Props {
        self.path.insert(0, root.to_string());
        self
    }
}

/// A resource a path names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    /// A folder and what is in it.
    Folder {
        /// The folder.
        props: Props,
        /// Its children, sorted by name.
        children: Vec<Props>,
    },
    /// A file.
    File {
        /// The file.
        props: Props,
        /// What the root reads it by (a video file id for the library).
        id: String,
    },
}

/// A failure inside a root.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// One tree under `/dav/<name>/`.
#[async_trait]
pub trait Root: Send + Sync {
    /// The root's folder name under `/dav/`.
    fn name(&self) -> &'static str;

    /// The resource at `path` (decoded segments under the root; empty for
    /// the root itself) as `holder` may see it, with paths relative to the
    /// root. `None` when there is none or the holder may not see it. Must
    /// read no file contents.
    async fn find(&self, holder: &Holder, path: &[String]) -> Result<Option<Resource>, Error>;

    /// Serves GET or HEAD of the file `id` that [`Root::find`] returned to
    /// `holder`.
    async fn read(&self, holder: &Holder, id: &str, request: Request) -> Response;

    /// Whether `holder` sees the root. One it does not see is not listed, and
    /// nothing is at its paths.
    fn visible(&self, _holder: &Holder) -> bool {
        true
    }

    /// Whether a PUT at `path` (decoded segments under the root) is an upload
    /// the root takes. None by default: the share is read-only.
    fn takes_upload(&self, _path: &[String]) -> bool {
        false
    }

    /// Takes the PUT `request` at `path`, one [`Root::takes_upload`] is true of,
    /// from `holder`.
    async fn upload(&self, _holder: &Holder, _path: &[String], request: Request) -> Response {
        not_allowed(ALLOW, request.method())
    }
}

/// The WebDAV server.
pub struct Dav {
    switch: Arc<Switch>,
    keys: Keys,
    roots: Vec<Arc<dyn Root>>,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Dav {
    /// A server over `roots`, authenticating with `keys`, on while `switch`
    /// is on.
    pub fn new(
        switch: Arc<Switch>,
        keys: Keys,
        roots: Vec<Arc<dyn Root>>,
        now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Dav {
        Dav {
            switch,
            keys,
            roots,
            now,
        }
    }

    /// Registers `/dav/` (outside the session gate: it has its own auth) and
    /// the redirect from `/dav`, which people type into WebDAV clients.
    pub fn routes(self: &Arc<Self>, mux: &mut moss_platform::api::Mux) {
        let dav = Arc::clone(self);
        mux.handle(PREFIX, move |request: Request| {
            let dav = Arc::clone(&dav);
            async move { dav.handle(request).await }
        });
        let switch = Arc::clone(&self.switch);
        mux.handle(PREFIX.trim_end_matches('/'), move || {
            let on = switch.on();
            async move {
                if on {
                    Redirect::temporary(PREFIX).into_response()
                } else {
                    moss_platform::http::pages::not_found()
                }
            }
        });
    }

    /// Serves one `/dav/` request.
    pub async fn handle(&self, request: Request) -> Response {
        if !self.switch.on() {
            return moss_platform::http::pages::not_found();
        }
        let method = request.method().clone();
        let holder = match self.authenticate(request.headers()).await {
            Ok(Some(holder)) => holder,
            Ok(None) => return unauthorized(&method),
            Err(e) => return internal("look the key up", e.as_ref(), &method),
        };
        if let Err(e) = self.keys.touch(&holder, (self.now)()).await {
            // Last-used is a hint for the admin; the request goes on.
            tracing::warn!(error = %e, key = %holder.credential.id, "dav: record key use");
        }

        let readable = method == Method::OPTIONS
            || method.as_str() == "PROPFIND"
            || method == Method::GET
            || method == Method::HEAD;
        let path = parse(request.uri().path());
        let taker = path.as_ref().and_then(|path| self.taker(&holder, path));
        if method == Method::PUT {
            if let Some((root, rest)) = taker {
                return root.upload(&holder, rest, request).await;
            }
        }
        if !readable {
            return not_allowed(ALLOW, &method);
        }
        let Some(path) = &path else {
            return text_page(StatusCode::BAD_REQUEST, &method);
        };
        if method == Method::OPTIONS && taker.is_some() {
            return options(ALLOW_UPLOAD);
        }
        if method.as_str() == "PROPFIND" {
            return self.propfind(&holder, path, request).await;
        }
        let resource = match self.find(&holder, path).await {
            Ok(Some(resource)) => resource,
            Ok(None) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => return internal("find the path", e.as_ref(), &method),
        };
        if method == Method::OPTIONS {
            return options(match resource {
                Resource::Folder { .. } => ALLOW_FOLDER,
                Resource::File { .. } => ALLOW,
            });
        }
        match resource {
            Resource::Folder { .. } => not_allowed(ALLOW_FOLDER, &method),
            Resource::File { id, .. } => {
                // `find` returned a file, so the path has a root.
                match self.root(&holder, &path[0]) {
                    Some(root) => root.read(&holder, &id, request).await,
                    None => text_page(StatusCode::NOT_FOUND, &method),
                }
            }
        }
    }

    /// The holder of the key whose secret is the Basic password, if any.
    async fn authenticate(&self, headers: &HeaderMap) -> Result<Option<Holder>, Error> {
        let Some((user, secret)) = basic(headers) else {
            return Ok(None);
        };
        let holder = self.keys.holder_by_secret(&secret).await?;
        match &holder {
            Some(holder) => {
                tracing::debug!(user = %user, key = %holder.credential.id, "dav: signed in");
            }
            None => tracing::info!(user = %user, "dav: refused a key"),
        }
        Ok(holder)
    }

    /// The root named `name`, when `holder` sees it.
    fn root(&self, holder: &Holder, name: &str) -> Option<&Arc<dyn Root>> {
        self.roots
            .iter()
            .find(|root| root.name() == name && root.visible(holder))
    }

    /// The root that takes uploads from `holder` at `path`, and the path under it.
    fn taker<'p>(
        &self,
        holder: &Holder,
        path: &'p [String],
    ) -> Option<(&Arc<dyn Root>, &'p [String])> {
        let (first, rest) = path.split_first()?;
        let root = self.root(holder, first)?;
        root.takes_upload(rest).then_some((root, rest))
    }

    /// The resource at `path`, with full paths.
    async fn find(&self, holder: &Holder, path: &[String]) -> Result<Option<Resource>, Error> {
        let Some((first, rest)) = path.split_first() else {
            let children = self
                .roots
                .iter()
                .filter(|root| root.visible(holder))
                .map(|root| Props::folder(vec![root.name().to_string()], None))
                .collect();
            return Ok(Some(Resource::Folder {
                props: Props::folder(Vec::new(), None),
                children,
            }));
        };
        let Some(root) = self.root(holder, first) else {
            return Ok(None);
        };
        let name = root.name();
        Ok(root
            .find(holder, rest)
            .await?
            .map(|resource| match resource {
                Resource::Folder { props, children } => Resource::Folder {
                    props: props.under(name),
                    children: children.into_iter().map(|c| c.under(name)).collect(),
                },
                Resource::File { props, id } => Resource::File {
                    props: props.under(name),
                    id,
                },
            }))
    }

    /// PROPFIND of depth 0 or 1.
    async fn propfind(&self, holder: &Holder, path: &[String], request: Request) -> Response {
        let method = request.method().clone();
        let depth = match request.headers().get("depth").map(HeaderValue::to_str) {
            Some(Ok("0")) => Depth::Zero,
            Some(Ok("1")) => Depth::One,
            Some(Ok(value)) if value.eq_ignore_ascii_case("infinity") => Depth::Infinity,
            // No Depth means infinity (RFC 4918 9.1).
            None => Depth::Infinity,
            Some(_) => return text_page(StatusCode::BAD_REQUEST, &method),
        };
        if depth == Depth::Infinity {
            return xml_page(StatusCode::FORBIDDEN, xml::FINITE_DEPTH.to_string());
        }
        let body = match axum::body::to_bytes(request.into_body(), MAX_BODY).await {
            Ok(body) => body,
            Err(e) => {
                let too_large = std::error::Error::source(&e)
                    .is_some_and(|source| source.is::<http_body_util::LengthLimitError>());
                let status = if too_large {
                    StatusCode::PAYLOAD_TOO_LARGE
                } else {
                    StatusCode::BAD_REQUEST
                };
                return text_page(status, &method);
            }
        };
        if let Err(e) = xml::check_propfind(&body) {
            tracing::debug!(error = ?e, "dav: refused a PROPFIND body");
            return text_page(StatusCode::BAD_REQUEST, &method);
        }
        let resource = match self.find(holder, path).await {
            Ok(Some(resource)) => resource,
            Ok(None) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => return internal("list the path", e.as_ref(), &method),
        };
        let entries = match resource {
            Resource::Folder { props, children } => {
                let mut entries = vec![props];
                if depth == Depth::One {
                    entries.extend(children);
                }
                entries
            }
            Resource::File { props, .. } => vec![props],
        };
        xml_page(StatusCode::MULTI_STATUS, xml::multistatus(&entries))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    Zero,
    One,
    Infinity,
}

/// The user name and password of an `Authorization: Basic` header.
fn basic(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Basic") {
        return None;
    }
    let decoded = STANDARD.decode(rest.trim()).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (user, password) = text.split_once(':')?;
    Some((user.to_string(), password.to_string()))
}

/// The decoded segments of a `/dav/` path, without the prefix; a trailing
/// `/` adds no segment. `None` when a segment is not valid percent-encoded
/// UTF-8 (a `%` not followed by two hex digits included), is empty, `.` or
/// `..`, or holds `/` or NUL.
fn parse(path: &str) -> Option<Vec<String>> {
    let rest = path.strip_prefix(PREFIX)?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() {
        return Some(Vec::new());
    }
    rest.split('/')
        .map(|raw| {
            if !escapes_are_whole(raw) {
                return None;
            }
            let segment = percent_encoding::percent_decode_str(raw)
                .decode_utf8()
                .ok()?
                .into_owned();
            let bad = segment.is_empty()
                || segment == "."
                || segment == ".."
                || segment.contains(['/', '\0']);
            (!bad).then_some(segment)
        })
        .collect()
}

/// Whether every `%` in `raw` starts a `%XX` escape.
fn escapes_are_whole(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.iter().enumerate().all(|(i, &b)| {
        b != b'%'
            || (bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit))
    })
}

/// The OPTIONS answer of a resource that serves `allow`.
fn options(allow: &'static str) -> Response {
    let mut response = Response::new(Body::empty());
    let headers = response.headers_mut();
    headers.insert("dav", HeaderValue::from_static("1"));
    headers.insert(header::ALLOW, HeaderValue::from_static(allow));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    response
}

/// 405 with `allow`.
fn not_allowed(allow: &'static str, method: &Method) -> Response {
    let mut response = text_page(StatusCode::METHOD_NOT_ALLOWED, method);
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    response
}

/// 401 with the Basic challenge.
fn unauthorized(method: &Method) -> Response {
    let mut response = text_page(StatusCode::UNAUTHORIZED, method);
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static(CHALLENGE),
    );
    response
}

/// An XML page.
fn xml_page(status: StatusCode, body: String) -> Response {
    let length = body.len();
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(xml::CONTENT_TYPE),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Logs a failure (never the path or a header) and answers 500.
fn internal(
    what: &str,
    error: &(dyn std::error::Error + Send + Sync + 'static),
    method: &Method,
) -> Response {
    tracing::error!(error = %error, "dav: {what}");
    text_page(StatusCode::INTERNAL_SERVER_ERROR, method)
}

#[cfg(test)]
mod tests;
