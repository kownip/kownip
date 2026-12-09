//! The HTTP listeners: the plain port (HTTP/1.1) and, when it is on, the HTTPS
//! port (HTTP/2 or HTTP/1.1, as the client chooses in the TLS handshake). Both
//! serve the same router with the same limits.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::connect_info::ConnectInfo;
use axum::middleware::from_fn_with_state;
use axum::routing::Router;
use http::{header, HeaderValue, Request, StatusCode, Uri, Version};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::server::conn::{http1, http2};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_rustls::rustls::ServerConnection;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;

use crate::app::App;
use crate::platform::config::Source;
use crate::platform::http::{LocalAddr, OverTls};
use crate::platform::tls::{self, Certificate};

use super::https_redirect::{dav_needs_https, to_https, Redirect};
use super::idle::{Activity, Cut, Tracked};

/// The longest a client may take for the TLS handshake and, over HTTP/2, its
/// first bytes. The HTTP/1.1 limits are in [`super::idle`].
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The most connections one port serves at once. At the limit the port stops
/// accepting: new clients wait in the kernel's queue until a connection ends
/// (an idle one ends within [`super::idle::IDLE`]), and are not refused. Each
/// connection holds a file descriptor, so a lower process limit (`ulimit -n`)
/// is reached first.
pub(super) const MAX_CONNECTIONS: usize = 1024;

/// What an HTTP/2 client sends first.
const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// Requests a client may have open on one HTTP/2 connection.
const MAX_STREAMS: u32 = 100;
/// The largest request head over HTTP/2.
const MAX_HEADER_LIST: u32 = 32 * 1024;
/// What a client may send ahead on one HTTP/2 request, and on the connection.
/// A handler that does not read its body holds back only its own request.
const STREAM_WINDOW: u32 = 256 * 1024;
const CONNECTION_WINDOW: u32 = 1024 * 1024;
/// A silent HTTP/2 client gets a ping after this long and has as long to
/// answer. The answer of a slow viewer waits behind the video that is already
/// on its way, so the time is long.
const PING: Duration = Duration::from_secs(60);

/// The ports moss listens on.
pub struct Listeners {
    plain: TcpListener,
    https: Option<(TcpListener, Arc<Certificate>)>,
}

impl Listeners {
    /// Opens the ports of `app`'s settings. The error tells an admin what is
    /// wrong and, for HTTPS, how to start without it.
    pub async fn bind(app: &App) -> Result<Listeners, String> {
        let addr = &app.config.http_addr;
        let plain = TcpListener::bind(addr)
            .await
            .map_err(|e| format!("listen {addr}: {e}"))?;
        let https = match app.start_tls().await {
            Ok(https) => https,
            Err(e) => {
                let off = turn_off(app).await;
                return Err(format!(
                    "HTTPS is on but cannot start. {e}. To start without HTTPS, {off}."
                ));
            }
        };
        Ok(Listeners { plain, https })
    }

    /// The address of the plain port.
    pub fn plain_addr(&self) -> io::Result<SocketAddr> {
        self.plain.local_addr()
    }

    /// The address of the HTTPS port; `None` when HTTPS is off.
    pub fn https_addr(&self) -> Option<SocketAddr> {
        self.https
            .as_ref()
            .and_then(|(listener, _)| listener.local_addr().ok())
    }

    /// The router of the plain port: `router`, or the way to HTTPS in front of
    /// it.
    pub(super) fn plain_router(&self, app: &App, router: Router) -> Router {
        let (Some((_, certificate)), Some(addr)) = (&self.https, self.https_addr()) else {
            return router;
        };
        let redirect = Arc::new(Redirect::new(app, addr.port(), Arc::clone(certificate)));
        let router = match app.config.tls_redirect {
            true => router.layer(from_fn_with_state(Arc::clone(&redirect), to_https)),
            false => router,
        };
        // Outermost: WebDAV never reaches the redirect or a handler.
        router.layer(from_fn_with_state(redirect, dav_needs_https))
    }

    /// Serves `router` until `stop`. Open connections then have `grace` to
    /// finish; the rest (long media streams) is cut.
    pub async fn serve(
        self,
        app: &Arc<App>,
        router: Router,
        stop: CancellationToken,
        grace: Duration,
    ) -> Result<(), String> {
        // No `header_read_timeout`: hyper would also apply it to an idle
        // connection. `idle` holds the head and idle limits.
        let http1 = http1::Builder::new();

        let plain_router = self.plain_router(app, router.clone());
        let plain = {
            let (http1, stop) = (http1.clone(), stop.clone());
            accept_loop(
                self.plain,
                stop.clone(),
                grace,
                MAX_CONNECTIONS,
                move |stream, peer| {
                    let client = Client {
                        router: plain_router.clone(),
                        peer,
                        local: stream.local_addr().ok(),
                        tls: false,
                        activity: None,
                    };
                    serve_http1(http1.clone(), stream, client, stop.clone())
                },
            )
        };
        // A room's sockets end first: one over HTTP/2 keeps its connection
        // open, and the others' requests with it.
        let rooms = async {
            stop.cancelled().await;
            app.lounges.shutdown().await;
        };
        let Some((listener, certificate)) = self.https else {
            tokio::join!(plain, rooms);
            return Ok(());
        };

        let acceptor = TlsAcceptor::from(Arc::new(
            certificate.server_config().map_err(|e| e.to_string())?,
        ));
        let mut http2 = http2::Builder::new(TokioExecutor::new());
        http2
            .timer(TokioTimer::new())
            .enable_connect_protocol()
            .max_concurrent_streams(MAX_STREAMS)
            .max_header_list_size(MAX_HEADER_LIST)
            .initial_stream_window_size(STREAM_WINDOW)
            .initial_connection_window_size(CONNECTION_WINDOW)
            .keep_alive_interval(PING)
            .keep_alive_timeout(PING);
        let https = {
            let stop = stop.clone();
            accept_loop(
                listener,
                stop.clone(),
                grace,
                MAX_CONNECTIONS,
                move |stream, peer| {
                    let client = Client {
                        router: router.clone(),
                        peer,
                        local: stream.local_addr().ok(),
                        tls: true,
                        activity: None,
                    };
                    let (acceptor, http1, http2) = (acceptor.clone(), http1.clone(), http2.clone());
                    let stop = stop.clone();
                    async move {
                        let opened = tokio::select! {
                            opened = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(acceptor, stream)) => opened,
                            _ = stop.cancelled() => return,
                        };
                        match opened {
                            Ok(Ok((io, true))) => {
                                serve_http2(http2, TokioIo::new(io), client, stop).await
                            }
                            Ok(Ok((io, false))) => serve_http1(http1, io, client, stop).await,
                            Ok(Err(e)) => tracing::debug!(%peer, "https: handshake: {e}"),
                            Err(_) => tracing::debug!(%peer, "https: handshake: too slow"),
                        }
                    }
                },
            )
        };
        tokio::join!(plain, https, rooms);
        Ok(())
    }
}

/// How an admin turns HTTPS off without the web page: where the setting is.
async fn turn_off(app: &App) -> String {
    let settings = app.settings.get().await.unwrap_or_default();
    let source = settings.iter().find(|r| r.key() == tls::ON);
    if source.is_some_and(|r| r.source == Source::File) {
        format!(
            "set tls = \"false\" under [server] in {}",
            app.config.settings_file
        )
    } else {
        format!("set {}=false in the environment", tls::ON)
    }
}

/// Accepts connections until `stop`, each on a task of its own, then waits up
/// to `grace` for them and ends the rest. At most `limit` run at once.
pub(super) async fn accept_loop<F>(
    listener: TcpListener,
    stop: CancellationToken,
    grace: Duration,
    limit: usize,
    connection: impl Fn(TcpStream, SocketAddr) -> F,
) where
    F: Future<Output = ()> + Send + 'static,
{
    let mut connections = JoinSet::new();
    let room = Arc::new(Semaphore::new(limit));
    let mut backoff = Backoff::default();
    loop {
        // Wait for room before accepting, so the clients over the limit queue
        // in the kernel and not here.
        let permit = tokio::select! {
            _ = stop.cancelled() => break,
            // Ended connections do not pile up.
            Some(_) = connections.join_next() => continue,
            permit = Arc::clone(&room).acquire_owned() => permit.expect("the semaphore is never closed"),
        };
        let accepted = tokio::select! {
            _ = stop.cancelled() => break,
            Some(_) = connections.join_next() => continue,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, peer)) => {
                backoff.reset();
                // Small frames must not wait for the answer to the ones before
                // them, on both ports.
                if let Err(e) = stream.set_nodelay(true) {
                    tracing::debug!(%peer, "accept: nodelay: {e}");
                }
                let served = connection(stream, peer);
                connections.spawn(async move {
                    served.await;
                    drop(permit);
                });
            }
            // One client gave up while it waited in the queue: the next one
            // may be fine, and nothing is wrong with this server.
            Err(e) if is_client_error(&e) => {
                tracing::debug!("accept: {e}");
            }
            // Others may not end by themselves (no free file descriptors),
            // and the listener then fails again at once, so wait before the
            // next try.
            Err(e) => {
                let wait = backoff.next();
                tracing::warn!("accept: {e}; trying again in {wait:?}");
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        }
    }
    // Before the wait, so a new client is refused at once.
    drop(listener);
    let finished = async { while connections.join_next().await.is_some() {} };
    if tokio::time::timeout(grace, finished).await.is_err() {
        connections.shutdown().await;
    }
}

/// Whether a failed accept is one client's doing, not the server's.
pub(super) fn is_client_error(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
    )
}

/// The wait after failed accepts: 5 ms, doubling for each failure in a row up
/// to a second. A good accept starts it over.
#[derive(Default)]
pub(super) struct Backoff(u32);

impl Backoff {
    const FIRST: Duration = Duration::from_millis(5);
    const LONGEST: Duration = Duration::from_secs(1);

    pub(super) fn next(&mut self) -> Duration {
        let wait = Self::FIRST.saturating_mul(1 << self.0.min(8));
        self.0 = self.0.saturating_add(1);
        wait.min(Self::LONGEST)
    }

    pub(super) fn reset(&mut self) {
        self.0 = 0;
    }
}

/// The TLS handshake, and whether the client chose HTTP/2. For HTTP/2 it also
/// waits for the client's first bytes: hyper has no limit for them.
async fn handshake(
    acceptor: TlsAcceptor,
    stream: TcpStream,
) -> io::Result<(TlsStream<TcpStream>, bool)> {
    let mut stream = acceptor.accept(stream).await?;
    let (io, session) = stream.get_mut();
    let http2 = session.alpn_protocol() == Some(b"h2");
    if http2 {
        read_preface(io, session).await?;
    }
    Ok((stream, http2))
}

async fn read_preface(io: &TcpStream, session: &mut ServerConnection) -> io::Result<()> {
    loop {
        let state = session.process_new_packets().map_err(io::Error::other)?;
        if state.plaintext_bytes_to_read() >= PREFACE.len() {
            return Ok(());
        }
        io.readable().await?;
        match session.read_tls(&mut TryRead(io)) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
}

/// A socket as rustls reads it: without waiting.
struct TryRead<'a>(&'a TcpStream);

impl io::Read for TryRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.try_read(buf)
    }
}

/// One connection's side of the requests it sends.
#[derive(Clone)]
struct Client {
    router: Router,
    peer: SocketAddr,
    local: Option<SocketAddr>,
    tls: bool,
    /// The HTTP/1.1 limits of this connection; `None` over HTTP/2.
    activity: Option<Arc<Activity>>,
}

impl Client {
    async fn call(
        self,
        mut request: Request<Incoming>,
    ) -> Result<axum::response::Response, std::convert::Infallible> {
        if request.version() == Version::HTTP_2 {
            to_http1_form(&mut request);
        }
        // The client address resolver reads the socket peer.
        request.extensions_mut().insert(ConnectInfo(self.peer));
        if let Some(local) = self.local {
            request.extensions_mut().insert(LocalAddr(local));
        }
        if self.tls {
            request.extensions_mut().insert(OverTls);
        }
        let Some(activity) = self.activity else {
            return self.router.oneshot(request.map(Body::new)).await;
        };
        let flight = activity.begin();
        let response = self.router.oneshot(request.map(Body::new)).await;
        response.map(|response| {
            if response.status() == StatusCode::SWITCHING_PROTOCOLS {
                activity.upgraded();
            }
            // The request lasts until its body is sent or dropped.
            response.map(|body| {
                Body::new(body.map_frame(move |frame| {
                    let _ = &flight;
                    frame
                }))
            })
        })
    }
}

/// Gives an HTTP/2 request the form of an HTTP/1.1 one, so no handler has to
/// know both: the name of the server is in `Host` and not in the URI.
fn to_http1_form<B>(request: &mut Request<B>) {
    let uri = request.uri();
    let host = uri
        .authority()
        .and_then(|name| HeaderValue::from_str(name.as_str()).ok());
    let path = uri.path_and_query().cloned();
    if let Some(host) = host {
        request.headers_mut().insert(header::HOST, host);
    }
    *request.uri_mut() = path.map(Uri::from).unwrap_or_default();
}

/// `io` is the connection's socket; `idle` limits it (see there).
async fn serve_http1<I>(builder: http1::Builder, io: I, mut client: Client, stop: CancellationToken)
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let activity = Activity::new();
    client.activity = Some(Arc::clone(&activity));
    let io = TokioIo::new(Tracked::new(io, Arc::clone(&activity)));
    let service = service_fn(move |request| client.clone().call(request));
    // `with_upgrades` lets the Lounge Room socket take over the stream.
    let mut connection = std::pin::pin!(builder.serve_connection(io, service).with_upgrades());
    loop {
        let at = activity.deadline().map(|(at, _)| at);
        let wait = async {
            match at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = connection.as_mut() => return,
            _ = stop.cancelled() => break,
            _ = activity.changed() => {}
            _ = wait => match activity.deadline() {
                Some((at, Cut::Head)) if at <= tokio::time::Instant::now() => return,
                Some((at, Cut::Idle)) if at <= tokio::time::Instant::now() => break,
                _ => {}
            },
        }
    }
    connection.as_mut().graceful_shutdown();
    let _ = connection.await;
}

async fn serve_http2<I>(
    builder: http2::Builder<TokioExecutor>,
    io: I,
    client: Client,
    stop: CancellationToken,
) where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let service = service_fn(move |request| client.clone().call(request));
    let mut connection = std::pin::pin!(builder.serve_connection(io, service));
    tokio::select! {
        _ = connection.as_mut() => return,
        _ = stop.cancelled() => connection.as_mut().graceful_shutdown(),
    }
    let _ = connection.await;
}
