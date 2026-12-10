//! The route registry every feature registers on. axum matches the requests;
//! the registry adds what axum does not have: one line per route with its
//! access level (a test pins the list), the metrics label, and the answers for
//! a path or a method that no route serves.
//!
//! A pattern is `[METHOD ]/path`:
//!
//! - `{name}` is one path segment, read with axum's `Path`;
//! - a path that ends in `/` is a subtree: it serves that path and everything
//!   below it that no other pattern serves, and its handler reads the rest from
//!   the request's URI. A parameter directly below it (`/tree/` with
//!   `/tree/{id}`) is a conflict and panics;
//! - `GET` also serves `HEAD`, and no method serves every method;
//! - `GET|CONNECT` is a WebSocket, which HTTP/2 opens with `CONNECT`. Lists and
//!   labels show it as `GET`.
//!
//! Paths are matched as they arrive. `//`, `.` and `..` are not cleaned, so a
//! subtree must refuse what it does not serve.

use std::convert::Infallible;
use std::sync::Arc;

use ::http::{Method, Uri};
use axum::extract::rejection::RawPathParamsRejection;
use axum::extract::{RawPathParams, Request, State};
use axum::handler::Handler;
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::Response;
use axum::routing::{any, on, MethodFilter, MethodRouter, Route, Router};
use tower::{Layer, Service};

use super::{finish, no_endpoint, Failure};
use crate::metrics::RoutePattern;

/// The subtree that answers JSON only.
pub const API_PREFIX: &str = "/api/";

/// The method part of a WebSocket's pattern.
const SOCKET: &str = "GET|CONNECT ";

/// The route registry.
#[derive(Clone, Default)]
pub struct Mux {
    router: Router,
    routes: Vec<(String, &'static str)>,
}

impl Mux {
    /// An empty registry.
    pub fn new() -> Mux {
        Mux::default()
    }

    /// Registers `handler` for `pattern`, such as `"GET /healthz"`, with no
    /// access level: the handler checks its own credential. The route list
    /// shows it as `own`.
    pub fn handle<H, T>(&mut self, pattern: &str, handler: H) -> &mut Mux
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        let target = Target::parse(pattern);
        let endpoint = target.endpoint((), handler);
        self.register(pattern, &target, "own", endpoint)
    }

    /// Registers `handler` for `pattern` behind `gate`, the layer that enforces
    /// the access level named `level`. The gate runs before anything reads the
    /// path parameters. The handler reads `state` with `State`.
    pub fn handle_gated<L, S, H, T>(
        &mut self,
        pattern: &str,
        level: &'static str,
        gate: L,
        state: S,
        handler: H,
    ) -> &mut Mux
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request, Response = Response, Error = Infallible>
            + Clone
            + Send
            + Sync
            + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
        S: Clone + Send + Sync + 'static,
        H: Handler<T, S>,
        T: 'static,
    {
        let target = Target::parse(pattern);
        let endpoint = target.layer(target.endpoint(state, handler), gate);
        self.register(pattern, &target, level, endpoint)
    }

    fn register(
        &mut self,
        pattern: &str,
        target: &Target<'_>,
        level: &'static str,
        endpoint: MethodRouter,
    ) -> &mut Mux {
        // The label is built once here and shared: a request must not copy its
        // own pattern. It is the outermost layer, so a refusal has it too.
        let pattern = pattern.replacen(SOCKET, "GET ", 1);
        let label = RoutePattern(Arc::from(pattern.as_str()));
        let endpoint = target.layer(endpoint, from_fn_with_state(label, set_label));
        let mut router = std::mem::take(&mut self.router);
        if target.subtree() {
            // A catch-all does not match an empty rest.
            router = router.route(&format!("{}{{*rest}}", target.path), endpoint.clone());
        }
        self.router = router.route(target.path, endpoint);
        self.routes.push((pattern, level));
        self
    }

    /// The registered patterns, sorted.
    pub fn routes(&self) -> Vec<String> {
        self.routes_with_levels()
            .into_iter()
            .map(|(pattern, _)| pattern)
            .collect()
    }

    /// The registered patterns, sorted, each with its access level. A pattern
    /// registered with [`handle`](Self::handle) reads `own`.
    pub fn routes_with_levels(&self) -> Vec<(String, &'static str)> {
        let mut out = self.routes.clone();
        out.sort();
        out
    }

    /// The axum router to serve.
    pub fn router(self) -> Router {
        // A wrong method under /api/ is the answer of the /api/ subtree, so it
        // has that label.
        let api = RoutePattern(Arc::from(API_PREFIX));
        self.router
            .method_not_allowed_fallback(move |uri: Uri| {
                let api = api.clone();
                async move {
                    if !uri.path().starts_with(API_PREFIX) {
                        // axum adds `Allow`.
                        return crate::http::pages::method_not_allowed();
                    }
                    let mut response = unknown_path(&uri);
                    response.extensions_mut().insert(api);
                    response
                }
            })
            .fallback(|uri: Uri| async move { unknown_path(&uri) })
    }
}

/// A parsed pattern.
struct Target<'a> {
    /// `None` serves every method.
    method: Option<MethodFilter>,
    path: &'a str,
}

impl<'a> Target<'a> {
    /// Panics on a method axum cannot filter by: patterns are constants in the
    /// program.
    fn parse(pattern: &'a str) -> Target<'a> {
        if let Some(path) = pattern.strip_prefix(SOCKET) {
            return Target {
                method: Some(MethodFilter::GET.or(MethodFilter::CONNECT)),
                path,
            };
        }
        let Some((method, path)) = pattern.split_once(' ') else {
            return Target {
                method: None,
                path: pattern,
            };
        };
        let filter = method
            .parse::<Method>()
            .ok()
            .and_then(|method| MethodFilter::try_from(method).ok())
            .unwrap_or_else(|| panic!("api: unknown method in the pattern {pattern:?}"));
        Target {
            method: Some(filter),
            path,
        }
    }

    fn subtree(&self) -> bool {
        self.path.ends_with('/') && self.path != "/"
    }

    fn endpoint<S, H, T>(&self, state: S, handler: H) -> MethodRouter
    where
        S: Clone + Send + Sync + 'static,
        H: Handler<T, S>,
        T: 'static,
    {
        let endpoint = match self.method {
            Some(filter) => on(filter, handler),
            None => any(handler),
        }
        .with_state(state);
        if self.subtree() {
            // The rest of the path is not a parameter; the handler parses it.
            return endpoint;
        }
        self.layer(endpoint, from_fn(refuse_bad_params))
    }

    /// Puts `layer` around the handler only, never around the answer for a
    /// wrong method.
    fn layer<L>(&self, endpoint: MethodRouter, layer: L) -> MethodRouter
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request, Response = Response, Error = Infallible>
            + Clone
            + Send
            + Sync
            + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        match self.method {
            Some(_) => endpoint.route_layer(layer),
            // `any` keeps its handler where a wrong method would go, which
            // `route_layer` leaves out. It has no wrong method.
            None => endpoint.layer(layer),
        }
    }
}

/// Labels the response with the pattern that served it, for the metrics.
async fn set_label(State(label): State<RoutePattern>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.extensions_mut().insert(label);
    response
}

/// Answers as for an unknown path when a parameter is not valid UTF-8, because
/// it names nothing. `Path` alone answers 400.
async fn refuse_bad_params(
    params: Result<RawPathParams, RawPathParamsRejection>,
    request: Request,
    next: Next,
) -> Response {
    match params {
        Ok(_) => next.run(request).await,
        Err(_) => unknown_path(request.uri()),
    }
}

/// The 404 for a path no route serves: JSON under `/api/`, plain text
/// elsewhere.
fn unknown_path(uri: &Uri) -> Response {
    if uri.path().starts_with(API_PREFIX) {
        finish(Err(Failure::Api(no_endpoint())))
    } else {
        crate::http::pages::not_found()
    }
}

#[cfg(test)]
#[path = "mux_tests.rs"]
mod tests;
