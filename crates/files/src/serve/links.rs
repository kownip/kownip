//! The `/x/` mount: per-file URLs for other apps. [`Exports`] also mounts
//! the WebDAV server ([`crate::serve::dav`]).
//!
//! `/x/<key id>/<mac>/<file id>/<export name>` serves the file's bytes
//! `inline` through the byte server. The key id and mac are the credential,
//! so the mount sits outside the session gate (like `/video/`):
//!
//! - an unknown key, a revoked key, a key of a disabled user or a bad mac is
//!   401;
//! - a removed or unknown file, or one in a library the key's user may not
//!   see (checked on every request), is 404;
//! - the name segment is ignored.
//!
//! The mac never reaches a log: nothing here logs the path, and the log
//! scrubber hides the segment wherever a path is logged.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::{Method, StatusCode};

use crate::bytes::{self, text_page, Disposition};
use crate::keys::{self, Keys};
use crate::serve::dav;
use crate::URL_PREFIX;
use moss_catalog::Store;
use moss_platform::api;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;
use moss_vodengine::storage::stream::Opener;

/// Serves `/x/` and the access-key admin routes.
pub struct Exports {
    store: Arc<Store>,
    keys: Keys,
    access: Option<Arc<dyn identity::Access>>,
    counter: Arc<Counter>,
    /// Opens on-demand files; `None`: no engine, they are unavailable.
    opener: Option<Arc<dyn Opener>>,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    /// Whether `/dav/` is on.
    webdav: Arc<dav::Switch>,
    /// The roots of `/dav/` beside the library.
    roots: Vec<Arc<dyn dav::Root>>,
}

impl Exports {
    /// Builds the service over the catalog `store` (whose database holds the
    /// keys). Served bytes are counted by `counter`.
    pub fn new(store: Arc<Store>, counter: Arc<Counter>) -> Exports {
        Exports {
            keys: Keys::new(store.db().clone()),
            store,
            access: None,
            counter,
            opener: None,
            now: Arc::new(Timestamp::now),
            webdav: Arc::new(dav::Switch::default()),
            roots: Vec::new(),
        }
    }

    /// Serves `/dav/` while `switch` is on (off by default).
    pub fn with_webdav(mut self, switch: Arc<dav::Switch>) -> Exports {
        self.webdav = switch;
        self
    }

    /// Serves `roots` under `/dav/` beside the library.
    pub fn with_roots(mut self, roots: Vec<Arc<dyn dav::Root>>) -> Exports {
        self.roots = roots;
        self
    }

    /// Limits a key to the libraries its user may see; others are 404.
    pub fn with_access(mut self, access: Arc<dyn identity::Access>) -> Exports {
        self.access = Some(access);
        self
    }

    /// Opens on-demand files with `opener`.
    pub fn with_opener(mut self, opener: Arc<dyn Opener>) -> Exports {
        self.opener = Some(opener);
        self
    }

    /// Overrides the time source.
    pub fn with_clock(mut self, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Exports {
        self.now = now;
        self
    }

    /// The key store.
    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    /// Registers `/x/` and `/dav/` (outside the session gate) and the
    /// access-key admin routes.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        let exports = Arc::clone(self);
        mux.handle(URL_PREFIX, move |request: Request| {
            let exports = Arc::clone(&exports);
            async move { exports.handle(request).await }
        });
        let library = dav::library::Library::new(
            Arc::clone(&self.store),
            self.access.clone(),
            Arc::clone(&self.counter),
            self.opener.clone(),
        );
        let mut roots: Vec<Arc<dyn dav::Root>> = vec![Arc::new(library)];
        roots.extend(self.roots.iter().cloned());
        Arc::new(dav::Dav::new(
            Arc::clone(&self.webdav),
            self.keys.clone(),
            roots,
            Arc::clone(&self.now),
        ))
        .routes(mux);
        crate::http::Handler::new(self.keys.clone(), Arc::clone(&self.now)).routes(mux);
    }

    /// Serves one `/x/` request.
    pub(crate) async fn handle(&self, request: Request) -> Response {
        let method = request.method().clone();
        let path = request.uri().path().to_string();
        let Some((key_id, mac, file_id)) = parse(&path) else {
            return text_page(StatusCode::NOT_FOUND, &method);
        };

        let holder = match self.keys.holder(key_id).await {
            Ok(Some(holder)) => holder,
            Ok(None) => return text_page(StatusCode::UNAUTHORIZED, &method),
            Err(e) => return internal("look the key up", &e, &method),
        };
        if !keys::verify(&holder.credential.key, file_id, mac) {
            return text_page(StatusCode::UNAUTHORIZED, &method);
        }
        if let Err(e) = self.keys.touch(&holder, (self.now)()).await {
            // Last-used is a hint for the admin; the read goes on.
            tracing::warn!(error = %e, key = %holder.credential.id, "export: record key use");
        }

        let file = match self.store.get_video_file(file_id).await {
            Ok(file) if !file.removed() => file,
            Ok(_) | Err(moss_catalog::Error::NotFound) => {
                return text_page(StatusCode::NOT_FOUND, &method)
            }
            Err(e) => return internal("look the file up", &e, &method),
        };
        match identity::can_see(Some(&holder.user), self.access.as_deref(), &file.library_id).await
        {
            Ok(true) => {}
            Ok(false) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => return internal("check library access", e.as_ref(), &method),
        }
        let library = match self.store.get_library(&file.library_id).await {
            Ok(library) => library,
            Err(moss_catalog::Error::NotFound) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => return internal("look the library up", &e, &method),
        };

        let response = bytes::serve(
            self.store.db(),
            &file,
            &library.root_path,
            Disposition::Inline,
            self.opener.clone(),
            request,
        )
        .await;
        self.counter.wrap(None, response)
    }
}

/// The key id, mac and file id of a `/x/` path. The name segment after the
/// file id is optional and ignored; a path with fewer segments is `None`.
fn parse(path: &str) -> Option<(&str, &str, &str)> {
    let rest = path.strip_prefix(URL_PREFIX)?;
    let mut parts = rest.split('/');
    let key = parts.next().filter(|s| !s.is_empty())?;
    let mac = parts.next().filter(|s| !s.is_empty())?;
    let file = parts.next().filter(|s| !s.is_empty())?;
    Some((key, mac, file))
}

/// Logs a failure (never the path) and answers 500.
fn internal(what: &str, error: &(dyn std::error::Error + 'static), method: &Method) -> Response {
    tracing::error!(error = %error, "export: {what}");
    text_page(StatusCode::INTERNAL_SERVER_ERROR, method)
}
