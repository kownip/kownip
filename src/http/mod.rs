//! An axum router that reproduces the parts of Go's `ServeMux` (Go 1.22 method
//! patterns) that clients can see:
//!
//! - a pattern is `[METHOD ]/path`, with `{name}` and `{name...}` wildcards and
//!   `{$}` for an exact match of a trailing-slash path;
//! - `GET` also serves `HEAD`;
//! - a method mismatch on a known path is `405` with an `Allow` header (sorted,
//!   and `GET` implies `HEAD`);
//! - a path that needs cleaning, or a subtree root requested without its
//!   trailing slash, is a `307` to the right path;
//! - the most specific matching pattern wins;
//! - no match is Go's `404 page not found`.
//!
//! Every behaviour here is pinned against Go in the tests below; see
//! `docs/rust-port-notes.md` for what is deliberately not reproduced.

use std::collections::BTreeSet;
use std::sync::Arc;

use ::http::{header, HeaderValue, Method, StatusCode};
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use axum::routing::Router;
use tower::ServiceExt as _;

use crate::platform::metrics::RoutePattern;

/// Path parameters captured by the matched pattern.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathParams(pub Vec<(String, String)>);

impl PathParams {
    /// The value of `name`, as `Request.PathValue` in Go.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Reads a path parameter from a request's extensions.
pub fn path_value<'a>(extensions: &'a ::http::Extensions, name: &str) -> Option<&'a str> {
    extensions.get::<PathParams>().and_then(|p| p.get(name))
}

impl<S> axum::extract::FromRequestParts<S> for PathParams
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut ::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<PathParams>()
            .cloned()
            .unwrap_or_default())
    }
}

/// A Go-style route mux.
#[derive(Clone)]
pub struct Mux {
    inner: Arc<Inner>,
    registered: Vec<String>,
}

struct Inner {
    routes: Vec<Route>,
}

struct Route {
    method: Option<Method>,
    pattern: Pattern,
    /// The metrics label, built once at registration: a request must not
    /// allocate a copy of its own pattern (profile P6).
    label: Arc<str>,
    service: Router,
}

impl Mux {
    /// An empty mux.
    pub fn new() -> Mux {
        Mux {
            inner: Arc::new(Inner { routes: Vec::new() }),
            registered: Vec::new(),
        }
    }

    /// Registers `handler` for `pattern`, which is `[METHOD ]/path`.
    pub fn handle<H, T>(&mut self, pattern: &str, handler: H) -> &mut Mux
    where
        H: axum::handler::Handler<T, ()> + Clone + Send + Sync + 'static,
        T: 'static,
    {
        self.handle_router(pattern, Router::new().fallback(handler))
    }

    /// Registers an already built axum router for `pattern`.
    pub fn handle_router(&mut self, pattern: &str, service: Router) -> &mut Mux {
        let (method, parsed) = Pattern::parse(pattern);
        self.register(pattern, method, parsed, service);
        self
    }

    fn register(&mut self, raw: &str, method: Option<Method>, pattern: Pattern, service: Router) {
        let label: Arc<str> = Arc::from(pattern.raw.as_str());
        let routes = Arc::get_mut(&mut self.inner)
            .unwrap_or_else(|| panic!("http: register {raw:?} after the mux was built"));
        for existing in &routes.routes {
            if existing.pattern.path == pattern.path
                && (existing.method == method || existing.method.is_none() || method.is_none())
            {
                panic!(
                    "http: pattern {raw:?} conflicts with {:?}",
                    existing.pattern.raw
                );
            }
        }
        routes.routes.push(Route {
            method,
            pattern,
            label,
            service,
        });
        self.registered.push(raw.to_string());
    }

    /// The registered patterns, sorted, as Go's `Mux.Routes` returns them.
    pub fn routes(&self) -> Vec<String> {
        let mut out = self.registered.clone();
        out.sort();
        out
    }

    /// Builds the axum router that dispatches with Go's semantics.
    pub fn router(self) -> Router {
        let mux = Arc::new(self);
        Router::new().fallback(move |request: Request| {
            let mux = mux.clone();
            async move { mux.dispatch(request).await }
        })
    }

    async fn dispatch(&self, mut request: Request) -> Response {
        let escaped = request.uri().path().to_string();
        let path = clean_path(&escaped);
        let segments = path_segments(&path);
        let method = request.method().clone();

        let matched = self.best_match(&method, &segments);
        let exact = matched.as_ref().map(|(_, m)| m.exact).unwrap_or(false);

        // A subtree root requested without its trailing slash. An exact route
        // for the path as written wins, as Go's ServeMux prefers it.
        if !exact && !path.ends_with('/') && !path.is_empty() {
            let with_slash = format!("{path}/");
            let slash_segments = path_segments(&with_slash);
            if let Some((route, m)) = self.best_match(&method, &slash_segments) {
                if m.exact {
                    let mut response = redirect(&with_slash, request.uri().query());
                    response
                        .extensions_mut()
                        .insert(RoutePattern(Arc::clone(&route.label)));
                    return response;
                }
            }
        }

        // A path that needed cleaning is redirected even when it matched.
        if path != escaped {
            let mut response = redirect(&path, request.uri().query());
            if let Some((route, _)) = &matched {
                response
                    .extensions_mut()
                    .insert(RoutePattern(Arc::clone(&route.label)));
            }
            return response;
        }

        if let Some((route, m)) = matched {
            let pattern = Arc::clone(&route.label);
            request.extensions_mut().insert(PathParams(m.params));
            request
                .extensions_mut()
                .insert(RoutePattern(Arc::clone(&pattern)));
            let mut response = match route.service.clone().oneshot(request).await {
                Ok(response) => response,
                Err(never) => match never {},
            };
            response.extensions_mut().insert(RoutePattern(pattern));
            return response;
        }

        // Method not allowed: ask every pattern matching the path, or the path
        // with a trailing slash, which methods it serves.
        let mut allowed = self.allowed_methods(&segments);
        if !path.ends_with('/') {
            allowed.extend(self.allowed_methods(&path_segments(&format!("{path}/"))));
        }
        if !allowed.is_empty() {
            return method_not_allowed(&allowed);
        }

        not_found()
    }

    fn best_match(&self, method: &Method, segments: &[String]) -> Option<(&Route, PathMatch)> {
        let mut best: Option<(&Route, PathMatch)> = None;
        for route in &self.inner.routes {
            if !route.supports(method) {
                continue;
            }
            let Some(m) = route.pattern.matches(segments) else {
                continue;
            };
            let better = match &best {
                None => true,
                Some((current, _)) => more_specific(&route.pattern, &current.pattern),
            };
            if better {
                best = Some((route, m));
            }
        }
        best
    }

    fn allowed_methods(&self, segments: &[String]) -> BTreeSet<String> {
        let mut allowed = BTreeSet::new();
        for route in &self.inner.routes {
            if route.pattern.matches(segments).is_none() {
                continue;
            }
            // A methodless pattern serves every method, so only method-bound
            // routes can reach here.
            if let Some(method) = &route.method {
                allowed.insert(method.to_string());
                if *method == Method::GET {
                    allowed.insert(Method::HEAD.to_string());
                }
            }
        }
        allowed
    }
}

impl Default for Mux {
    fn default() -> Self {
        Mux::new()
    }
}

impl Route {
    fn supports(&self, method: &Method) -> bool {
        match &self.method {
            None => true,
            Some(registered) => {
                registered == method || (*registered == Method::GET && *method == Method::HEAD)
            }
        }
    }
}

/// The parsed pattern.
struct Pattern {
    /// The registered pattern, for the metrics label and `routes()`.
    raw: String,
    /// The path part.
    path: String,
    segments: Vec<Segment>,
}

enum Segment {
    Literal(String),
    Param(String),
    Rest(String),
    ExactEnd,
    SubtreeEnd,
}

struct PathMatch {
    params: Vec<(String, String)>,
    exact: bool,
}

/// Whether `a` is a more specific pattern than `b`, as Go's `ServeMux`
/// decides: a literal beats a wildcard, a longer pattern beats a prefix of it,
/// and a subtree (`/app/`) is less specific than the exact path (`/app`) it
/// contains.
fn more_specific(a: &Pattern, b: &Pattern) -> bool {
    let sa = a.specificity();
    let sb = b.specificity();
    for (x, y) in sa.iter().zip(sb.iter()) {
        if x != y {
            return x > y;
        }
    }
    match sa.len().cmp(&sb.len()) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Greater => sa[sb.len()] != 1,
        std::cmp::Ordering::Less => sb[sa.len()] == 1,
    }
}

impl Pattern {
    fn parse(raw: &str) -> (Option<Method>, Pattern) {
        let mut method = None;
        let mut path = raw;
        if let Some((first, rest)) = raw.split_once(' ') {
            method = Some(
                first
                    .parse::<Method>()
                    .unwrap_or_else(|_| panic!("http: unknown method {first:?} in {raw:?}")),
            );
            path = rest;
        }
        assert!(
            path.starts_with('/'),
            "http: pattern {raw:?} must begin with /"
        );
        assert!(
            !path.contains("//"),
            "http: pattern {raw:?} must not contain //"
        );
        let segments = parse_segments(raw, path);
        (
            method,
            Pattern {
                raw: raw.to_string(),
                path: path.to_string(),
                segments,
            },
        )
    }

    fn matches(&self, request: &[String]) -> Option<PathMatch> {
        let mut params = Vec::new();
        let mut exact = true;
        let mut i = 0;
        for segment in &self.segments {
            match segment {
                Segment::Literal(literal) => {
                    if request.get(i)? != literal {
                        return None;
                    }
                    i += 1;
                }
                Segment::Param(name) => {
                    // A single wildcard matches one non-empty segment, as Go's
                    // does: `/p/{x}` does not match `/p/`.
                    let value = request.get(i)?;
                    if value.is_empty() {
                        return None;
                    }
                    params.push((name.clone(), value.clone()));
                    i += 1;
                }
                Segment::Rest(name) => {
                    if i >= request.len() {
                        // `{rest...}` needs the slash before it: `/w/{rest...}`
                        // does not match `/w`.
                        return None;
                    }
                    let rest = request.get(i..)?.join("/");
                    exact = rest.is_empty();
                    params.push((name.clone(), rest));
                    i = request.len();
                }
                Segment::ExactEnd => {
                    if request.get(i..)? != [""] {
                        return None;
                    }
                    i = request.len();
                }
                Segment::SubtreeEnd => {
                    exact = request.get(i..)? == [""];
                    i = request.len();
                }
            }
        }
        if i != request.len() {
            return None;
        }
        Some(PathMatch { params, exact })
    }

    /// How specific the pattern is: literal beats wildcard beats the end, and a
    /// longer pattern beats a prefix of it.
    fn specificity(&self) -> Vec<u8> {
        self.segments
            .iter()
            .map(|s| match s {
                Segment::Literal(_) => 5,
                Segment::Param(_) => 4,
                Segment::Rest(_) => 3,
                Segment::ExactEnd => 2,
                Segment::SubtreeEnd => 1,
            })
            .collect()
    }
}

fn parse_segments(raw: &str, path: &str) -> Vec<Segment> {
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let mut segments = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let last = index + 1 == parts.len();
        if *part == "{$}" {
            assert!(last, "http: {{$}} must be the last element of {raw:?}");
            segments.push(Segment::ExactEnd);
            continue;
        }
        if part.is_empty() && last {
            segments.push(Segment::SubtreeEnd);
            continue;
        }
        if let Some(name) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
            assert!(!name.is_empty(), "http: empty wildcard in {raw:?}");
            if let Some(name) = name.strip_suffix("...") {
                assert!(last, "http: a {{name...}} wildcard must end {raw:?}");
                segments.push(Segment::Rest(name.to_string()));
            } else {
                segments.push(Segment::Param(name.to_string()));
            }
            continue;
        }
        segments.push(Segment::Literal((*part).to_string()));
    }
    segments
}

/// Splits a cleaned request path into percent-decoded segments.
fn path_segments(path: &str) -> Vec<String> {
    path.split('/')
        .skip(1)
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .into_owned()
        })
        .collect()
}

/// `path.Clean` on a URL path, keeping a trailing slash (as Go's `cleanPath`).
pub fn clean_path(path: &str) -> String {
    if path.is_empty() {
        return "/".to_string();
    }
    let mut path = path.to_string();
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    let trailing = path.ends_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let mut cleaned = format!("/{}", parts.join("/"));
    if trailing && cleaned != "/" {
        cleaned.push('/');
    }
    cleaned
}

/// The router's own 404 page, for a path no route serves. A route that is
/// switched off answers with it, as if it were not there.
pub fn not_found() -> Response {
    plain(StatusCode::NOT_FOUND, "404 page not found\n")
}

fn method_not_allowed(allowed: &BTreeSet<String>) -> Response {
    let mut response = plain(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed\n");
    let allow = allowed.iter().cloned().collect::<Vec<_>>().join(", ");
    if let Ok(value) = HeaderValue::from_str(&allow) {
        response.headers_mut().insert(header::ALLOW, value);
    }
    response
}

fn plain(status: StatusCode, body: &'static str) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn redirect(location: &str, query: Option<&str>) -> Response {
    let target = match query {
        Some(query) => format!("{location}?{query}"),
        None => location.to_string(),
    };
    let body = format!("<a href=\"{target}\">Temporary Redirect</a>.\n\n");
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&target) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

#[cfg(test)]
mod tests;
