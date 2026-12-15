//! The routes of the layer and the router that serves them.
//!
//! Jellyfin matches paths loosely, and the apps rely on it: an `/emby` or
//! `/jellyfin` prefix is removed, path words match in any case and trailing
//! slashes do not count. A word can also be fixed text followed by a
//! parameter (`stream.{container}`): the text matches in any case. Before routing, [`Routes::into_router`] rewrites the
//! request path to the route it matches as written here (`/users/me/` becomes
//! `/Users/Me`), so handlers and axum see one form. A path that matches no
//! route stays as it is and gets 404.
//!
//! An area adds its routes with [`Routes::route`]:
//!
//! ```ignore
//! pub(crate) fn routes(routes: Routes) -> Routes {
//!     routes
//!         .route(&[Method::GET], "/Items/{id}", item)
//!         .route(&[Method::GET, Method::HEAD], "/Items/{id}/Images/{kind}", image)
//! }
//! ```

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::Request;
use axum::handler::Handler;
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter};
use axum::Router;
use http::{header, HeaderValue, Method, StatusCode, Uri};
use moss_platform::http::client_addr;
use tower::util::MapRequestLayer;
use tower::Layer as _;

use crate::context::Context;

/// The prefixes some apps put before every path.
const PREFIXES: [&str; 2] = ["/emby", "/jellyfin"];

/// The routes of every area, and the methods each answers.
#[derive(Default)]
pub struct Routes {
    paths: BTreeMap<&'static str, MethodRouter<Context>>,
    list: Vec<(Method, &'static str)>,
}

impl Routes {
    /// No routes.
    pub fn new() -> Routes {
        Routes::default()
    }

    /// Answers `methods` on `path` with `handler`. `path` is written as
    /// Jellyfin writes it (`/Users/{id}`); a `{name}` word is a parameter.
    ///
    /// # Panics
    ///
    /// When a method of `path` already has a handler, or a method is not one
    /// axum routes on.
    pub fn route<H, T>(mut self, methods: &[Method], path: &'static str, handler: H) -> Routes
    where
        H: Handler<T, Context>,
        T: 'static,
    {
        let mut filter: Option<MethodFilter> = None;
        for method in methods {
            let one = MethodFilter::try_from(method.clone())
                .unwrap_or_else(|_| panic!("jellyfin: no method filter for {method}"));
            filter = Some(filter.map_or(one, |f| f.or(one)));
            assert!(
                !self.list.iter().any(|(m, p)| m == method && *p == path),
                "jellyfin: {method} {path} is routed twice"
            );
            self.list.push((method.clone(), path));
        }
        let filter = filter.expect("jellyfin: a route needs a method");
        let methods = match self.paths.remove(path) {
            Some(router) => router.on(filter, handler),
            None => axum::routing::on(filter, handler),
        };
        self.paths.insert(path, methods);
        self
    }

    /// Every route as `METHOD /Path`, sorted: the golden list.
    pub fn list(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .list
            .iter()
            .map(|(method, path)| format!("{method} {path}"))
            .collect();
        out.sort();
        out
    }

    /// The router of the listener, over `context`: the routes behind the
    /// path rewrite, the client address and open CORS.
    pub fn into_router(self, context: Context) -> Router {
        let table = Arc::new(Table::new(self.paths.keys().copied()));
        let mut inner = Router::new();
        for (path, methods) in self.paths {
            inner = inner.route(path, methods);
        }
        let inner = inner
            .fallback(not_found)
            .layer(from_fn(log_missing))
            .layer(from_fn_with_state(
                context.trusted_proxies.clone(),
                client_addr::assign,
            ))
            .with_state(context);
        let rewritten =
            MapRequestLayer::new(move |request: Request| table.rewrite(request)).layer(inner);
        Router::new()
            .fallback_service(rewritten)
            .layer(from_fn(cors))
    }
}

/// 404 with no body, as Jellyfin answers an unknown route.
async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// Logs a route the layer does not have, so a missing one an app needs can
/// be found.
async fn log_missing(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let response = next.run(request).await;
    if response.status() == StatusCode::NOT_FOUND
        || response.status() == StatusCode::METHOD_NOT_ALLOWED
    {
        tracing::debug!(%method, %path, status = response.status().as_u16(), "jellyfin: no route");
    }
    response
}

/// Open CORS, as Jellyfin has: any origin may call, and a preflight gets the
/// method and headers it asks for.
async fn cors(request: Request, next: Next) -> Response {
    let preflight = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    if preflight {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        let asked = |name: header::HeaderName| request.headers().get(name).cloned();
        if let Some(method) = asked(header::ACCESS_CONTROL_REQUEST_METHOD) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, method);
        }
        if let Some(names) = asked(header::ACCESS_CONTROL_REQUEST_HEADERS) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, names);
        }
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("86400"),
        );
        return response;
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response
}

/// One word of a route path.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Word {
    /// A word to match in any case.
    Literal(&'static str),
    /// A parameter: any word.
    Parameter,
    /// Fixed text to match in any case, then a parameter of at least one
    /// character.
    Prefixed(&'static str),
}

/// The route paths, to find the one a request path names.
struct Table {
    routes: Vec<Vec<Word>>,
}

impl Table {
    fn new(paths: impl Iterator<Item = &'static str>) -> Table {
        Table {
            routes: paths.map(words).collect(),
        }
    }

    /// `request` with its path as the route it matches writes it, or as it
    /// is when it matches none.
    fn rewrite(&self, mut request: Request) -> Request {
        let path = request.uri().path();
        if let Some(canonical) = self.canonical(path) {
            if canonical != path {
                let target = match request.uri().query() {
                    Some(query) => format!("{canonical}?{query}"),
                    None => canonical,
                };
                if let Ok(target) = target.parse::<http::uri::PathAndQuery>() {
                    let mut parts = request.uri().clone().into_parts();
                    parts.path_and_query = Some(target);
                    if let Ok(uri) = Uri::from_parts(parts) {
                        *request.uri_mut() = uri;
                    }
                }
            }
        }
        request
    }

    /// The route form of `path`: the prefix and trailing slashes removed and
    /// each literal word as the route writes it. When two routes match, the
    /// one with literal words earlier wins (`/Users/Me` over `/Users/{id}`).
    fn canonical(&self, path: &str) -> Option<String> {
        let path = strip_prefix(path);
        let trimmed = path.trim_end_matches('/');
        let given: Vec<&str> = if trimmed.is_empty() {
            Vec::new()
        } else {
            trimmed.trim_start_matches('/').split('/').collect()
        };
        let mut best: Option<(&Vec<Word>, Vec<bool>)> = None;
        for route in &self.routes {
            if route.len() != given.len() {
                continue;
            }
            let fits = route.iter().zip(&given).all(|(word, text)| match word {
                Word::Literal(literal) => literal.eq_ignore_ascii_case(text),
                Word::Parameter => !text.is_empty(),
                Word::Prefixed(prefix) => text.len() > prefix.len() && starts_with(text, prefix),
            });
            if !fits {
                continue;
            }
            let score: Vec<bool> = route
                .iter()
                .map(|w| !matches!(w, Word::Parameter))
                .collect();
            if best.as_ref().is_none_or(|(_, s)| score > *s) {
                best = Some((route, score));
            }
        }
        let (route, _) = best?;
        let mut out = String::new();
        for (word, text) in route.iter().zip(&given) {
            out.push('/');
            match word {
                Word::Literal(literal) => out.push_str(literal),
                Word::Parameter => out.push_str(text),
                Word::Prefixed(prefix) => {
                    out.push_str(prefix);
                    out.push_str(&text[prefix.len()..]);
                }
            }
        }
        if out.is_empty() {
            out.push('/');
        }
        Some(out)
    }
}

/// `path` without an `/emby` or `/jellyfin` prefix (in any case).
fn strip_prefix(path: &str) -> &str {
    for prefix in PREFIXES {
        let Some(head) = path.get(..prefix.len()) else {
            continue;
        };
        let rest = &path[prefix.len()..];
        if head.eq_ignore_ascii_case(prefix) && (rest.is_empty() || rest.starts_with('/')) {
            return rest;
        }
    }
    path
}

/// Whether `text` starts with `prefix`, in any case.
fn starts_with(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// The words of a route path.
fn words(path: &'static str) -> Vec<Word> {
    path.split('/')
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.starts_with('{') && w.ends_with('}') {
                Word::Parameter
            } else if let Some(at) = w.find('{').filter(|_| w.ends_with('}')) {
                Word::Prefixed(&w[..at])
            } else {
                Word::Literal(w)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table {
        Table::new(
            [
                "/",
                "/Users/{id}",
                "/Users/Me",
                "/Users/Public",
                "/Branding/Css.css",
                "/System/Info/Public",
                "/Videos/{id}/stream",
                "/Videos/{id}/stream.{container}",
            ]
            .into_iter(),
        )
    }

    #[test]
    fn paths_match_in_any_case_with_prefixes_and_slashes() {
        let t = table();
        for (given, want) in [
            ("/", "/"),
            ("", "/"),
            ("/emby", "/"),
            ("/jellyfin/", "/"),
            ("/users/me", "/Users/Me"),
            ("/USERS/ME/", "/Users/Me"),
            ("/Emby/Users/Public", "/Users/Public"),
            ("/JELLYFIN/users/AbC123", "/Users/AbC123"),
            ("/branding/css.CSS", "/Branding/Css.css"),
            ("/system/info/public//", "/System/Info/Public"),
            ("/videos/a1/STREAM", "/Videos/a1/stream"),
            ("/videos/a1/Stream.MKV", "/Videos/a1/stream.MKV"),
        ] {
            assert_eq!(t.canonical(given).as_deref(), Some(want), "{given}");
        }
        for given in [
            "/nope",
            "/Users",
            "/embyx/Users/Me",
            "/Users/Me/Extra",
            "/Videos/a1/stream.",
            "/Videos/a1/streams",
        ] {
            assert_eq!(t.canonical(given), None, "{given}");
        }
    }
}
