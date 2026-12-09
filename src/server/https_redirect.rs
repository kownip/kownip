//! `KOWNIP_SERVER_TLS_REDIRECT`: the plain port answers `308` to the same path
//! on the HTTPS port.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::connect_info::ConnectInfo;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use http::uri::Authority;
use http::{header, HeaderValue, StatusCode};

use crate::accounts::signin::SignIn;
use crate::app::App;
use crate::platform::http::client_addr::TrustedProxies;
use crate::platform::http::peer::is_loopback;
use crate::platform::http::LocalAddr;
use crate::platform::tls::Certificate;

/// Where the plain port sends its clients.
pub(super) struct Redirect {
    port: u16,
    certificate: Arc<Certificate>,
    signin: Arc<SignIn>,
    proxies: Arc<TrustedProxies>,
}

impl Redirect {
    /// To the HTTPS port `port`, which answers with `certificate`.
    pub(super) fn new(app: &App, port: u16, certificate: Arc<Certificate>) -> Redirect {
        Redirect {
            port,
            certificate,
            signin: Arc::clone(&app.signin),
            proxies: Arc::clone(&app.trusted_proxies),
        }
    }

    /// Whether a request stays on the plain port: a health check, the file
    /// links (`/x/`, which `.strm` files hold) and the WebDAV share (`/dav`),
    /// a client on this computer, and a trusted proxy. Players and WebDAV
    /// clients do not follow a redirect, so a link written for them must
    /// answer where it points. The proxy speaks HTTPS to its clients, and a
    /// redirect would send them back to it without end.
    fn exempt(&self, request: &Request) -> bool {
        let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
        let peer = peer.map(|info| info.0.ip());
        let path = request.uri().path();
        path == "/healthz"
            || path.starts_with(crate::export::URL_PREFIX)
            || path == crate::export::dav::PREFIX.trim_end_matches('/')
            || path.starts_with(crate::export::dav::PREFIX)
            || peer.is_some_and(|ip| is_loopback(ip) || self.proxies.trusts(ip))
    }

    /// The HTTPS address for a client that asked for `host` on the local
    /// address `local`. The host is the client's own text, so only a name that
    /// is surely this server is used: the public URL's, one of the
    /// certificate, or the address itself. Any other goes to the public URL.
    fn target(&self, host: Option<&str>, local: Option<IpAddr>) -> Option<String> {
        let public = self.signin.public_url();
        let public = public.filter(|url| url.origin().starts_with("https://"));
        let host = host
            .and_then(|host| host.parse::<Authority>().ok())
            .map(|host| host.host().to_ascii_lowercase());
        if let Some(host) = host {
            let bare = host.trim_start_matches('[').trim_end_matches(']');
            let ip = bare.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
            let known = self.certificate.covers(bare) || (ip.is_some() && ip == local);
            if known && public.as_ref().is_none_or(|url| url.host() != host) {
                return Some(match self.port {
                    443 => format!("https://{host}"),
                    port => format!("https://{host}:{port}"),
                });
            }
        }
        public.map(|url| url.as_str())
    }
}

/// Sends a request on to HTTPS, or serves it when it is exempt.
pub(super) async fn to_https(
    State(redirect): State<Arc<Redirect>>,
    request: Request,
    next: Next,
) -> Response {
    if redirect.exempt(&request) {
        return next.run(request).await;
    }
    let host = request.headers().get(header::HOST);
    let local = request.extensions().get::<LocalAddr>();
    let target = redirect.target(
        host.and_then(|host| host.to_str().ok()),
        local.map(|addr| addr.0.ip().to_canonical()),
    );
    let path = request.uri().path_and_query().map_or("/", |p| p.as_str());
    let location = target.and_then(|base| {
        let path = if path.starts_with('/') { path } else { "/" };
        HeaderValue::from_str(&format!("{base}{path}")).ok()
    });
    let mut response = match location {
        Some(location) => {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::PERMANENT_REDIRECT;
            response.headers_mut().insert(header::LOCATION, location);
            response
        }
        None => {
            let mut response = Response::new(Body::from(format!(
                "This server uses HTTPS on port {}. Open its HTTPS address.\n",
                redirect.port
            )));
            *response.status_mut() = StatusCode::MISDIRECTED_REQUEST;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            response
        }
    };
    // A browser keeps a 308 for good, also after the setting is off again.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
