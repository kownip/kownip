//! HTTPS over real sockets: both ports of one app, HTTP/1.1 and HTTP/2. The
//! time limits of a connection are tested over memory (see "connections over
//! memory").

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::routing::{get, Router};
use http::{header, HeaderMap, Method, Request, StatusCode, Uri, Version};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::{pem::PemObject as _, CertificateDer, ServerName};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;

use super::app_tests::{new_env_with, str_at, Env};
use super::app_tests_download::library_with_file;
use super::app_tests_lounge::movie;
use super::app_tests_lounge_socket::{hello, recv, send};
use super::listener::{Limits, Listeners};
use crate::platform::config::Config;
use crate::platform::tasks::{LogEvent, LogLine};
use crate::platform::tls::tests::TestCert;
use crate::timestamp::Timestamp;

const HOST: &str = "media.test";

/// A route of the test server that answers at once, from memory.
const OK: &str = "/test-ok";
/// Far longer than anything here takes.
const LONG: Duration = Duration::from_secs(60);

/// An app that serves both ports.
struct Running {
    env: Env,
    plain: SocketAddr,
    https: SocketAddr,
    files: TestCert,
    stop: CancellationToken,
    served: JoinHandle<Result<(), String>>,
}

/// The settings of an HTTPS server on free ports, with its files in the data
/// folder.
fn https_on(cfg: &mut Config) -> TestCert {
    std::fs::create_dir_all(&cfg.data_dir).expect("data dir");
    let files = TestCert::write(std::path::Path::new(&cfg.data_dir), &[HOST]);
    cfg.http_addr = "127.0.0.1:0".into();
    cfg.tls = true;
    cfg.tls_port = 0;
    cfg.tls_cert = files.cert.clone();
    cfg.tls_key = files.key.clone();
    files
}

async fn https_env(mutate: impl FnOnce(&mut Config)) -> (Env, TestCert) {
    let mut files = None;
    let env = new_env_with(|cfg| {
        files = Some(https_on(cfg));
        mutate(cfg);
    })
    .await;
    (env, files.expect("files"))
}

/// Serves the app and `extra` routes; open connections have `grace` at the end.
async fn start_with(extra: Router, grace: Duration) -> Running {
    let (env, files) = https_env(|_| {}).await;
    let listeners = Listeners::bind(&env.app).await.expect("bind");
    let plain = listeners.plain_addr().expect("addr");
    let https = listeners.https_addr().expect("https is on");
    let stop = CancellationToken::new();
    let (app, token) = (Arc::clone(&env.app), stop.clone());
    // An answer that waits on nothing: tests on a paused clock must not use a
    // route that goes to the database, because while tokio waits on the
    // database thread the paused clock jumps ahead by a load-dependent amount.
    let router = env
        .router()
        .merge(Router::new().route(OK, get(|| async { "ok" })))
        .merge(extra);
    let served = tokio::spawn(async move { listeners.serve(&app, router, token, grace).await });
    Running {
        env,
        plain,
        https,
        files,
        stop,
        served,
    }
}

async fn start() -> Running {
    start_with(Router::new(), LONG).await
}

impl Running {
    /// A client that trusts the test certificate. It reuses its connections.
    fn client(&self, version: Version) -> reqwest::Client {
        let root = reqwest::Certificate::from_pem(self.files.pem.as_bytes()).expect("root");
        let builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .tls_built_in_root_certs(false)
            .add_root_certificate(root)
            .resolve(HOST, self.https);
        match version {
            Version::HTTP_2 => builder,
            _ => builder.http1_only(),
        }
        .build()
        .expect("client")
    }

    fn url(&self, path: &str) -> String {
        format!("https://{HOST}:{}{path}", self.https.port())
    }

    /// A TLS connection that offers the protocol `alpn`.
    async fn connect(&self, alpn: &str) -> TlsStream<TcpStream> {
        let tcp = TcpStream::connect(self.https).await.expect("connect");
        tls_connect(&self.files, alpn, tcp).await
    }

    async fn finish(self) {
        self.stop.cancel();
        let served = tokio::time::timeout(LONG, self.served).await;
        served.expect("serve ends").expect("join").expect("served");
        self.env.app.close().await.expect("close");
    }
}

fn cookie_of(headers: &HeaderMap) -> String {
    let cookie = headers.get(header::SET_COOKIE).expect("a cookie");
    cookie.to_str().expect("text").to_string()
}

#[tokio::test]
async fn the_client_chooses_the_http_version() {
    let server = start().await;
    for version in [Version::HTTP_11, Version::HTTP_2] {
        let answer = server.client(version).get(server.url("/healthz")).send();
        let answer = answer.await.expect("answer");
        assert_eq!((answer.status().as_u16(), answer.version()), (200, version));
    }
    // The plain port stays what it was.
    let plain = format!("http://{}/healthz", server.plain);
    let answer = server.client(Version::HTTP_2).get(plain).send().await;
    let answer = answer.expect("answer");
    assert_eq!(answer.version(), Version::HTTP_11);
    assert_eq!(answer.status(), 200);
    server.finish().await;
}

/// The handler sees one form of request, whatever the version.
#[tokio::test]
async fn over_http2_the_host_is_the_authority() {
    async fn seen(uri: Uri, headers: HeaderMap) -> String {
        let hosts = headers.get_all(header::HOST).iter();
        let hosts: Vec<_> = hosts.map(|h| h.to_str().expect("text")).collect();
        format!("{uri} {}", hosts.join(","))
    }
    let extra = Router::new().route("/test/seen", get(seen));
    let server = start_with(extra, LONG).await;
    let client = server.client(Version::HTTP_2);
    let request = client.get(server.url("/test/seen?a=1"));
    let plain = request.try_clone().expect("clone").send().await;
    let faked = request.header(header::HOST, "evil.test").send().await;
    let want = format!("/test/seen?a=1 {HOST}:{}", server.https.port());
    for answer in [plain, faked] {
        assert_eq!(answer.expect("answer").text().await.expect("text"), want);
    }
    server.finish().await;
}

#[tokio::test]
async fn each_port_has_its_own_cookie() {
    let server = start().await;
    let client = server.client(Version::HTTP_2);
    let http = format!("http://{}", server.plain);
    let https = server.url("");
    let body = json!({"username": "admin", "password": "correct horse battery"});
    let login = async |base: &str| {
        let answer = client
            .post(format!("{base}/api/v1/auth/login"))
            // A client cannot claim HTTPS.
            .header("x-forwarded-proto", "https")
            .header("forwarded", "proto=https")
            .json(&body)
            .send()
            .await
            .expect("answer");
        assert_eq!(answer.status(), 200);
        cookie_of(answer.headers())
    };
    let plain_cookie = login(&http).await;
    assert!(plain_cookie.starts_with("moss_session="), "{plain_cookie}");
    assert!(!plain_cookie.contains("Secure"), "{plain_cookie}");
    let tls_cookie = login(&https).await;
    assert!(
        tls_cookie.starts_with("__Host-moss_session="),
        "{tls_cookie}"
    );
    assert!(
        tls_cookie.ends_with("; HttpOnly; Secure; SameSite=Lax")
            && tls_cookie.contains("; Path=/;"),
        "{tls_cookie}"
    );

    let pair = |cookie: &str| cookie.split(';').next().expect("pair").to_string();
    let me = async |base: &str, cookies: &[&str]| {
        let mut request = client.get(format!("{base}/api/v1/auth/me"));
        // HTTP/2 clients may send each cookie in a field of its own.
        for cookie in cookies {
            request = request.header(header::COOKIE, pair(cookie));
        }
        request.send().await.expect("answer").status().as_u16()
    };
    for (base, own, other) in [
        (&http, &plain_cookie, &tls_cookie),
        (&https, &tls_cookie, &plain_cookie),
    ] {
        assert_eq!(me(base, &[own]).await, 200, "{base}");
        assert_eq!(me(base, &["theme=dark", own]).await, 200, "{base}");
        assert_eq!(me(base, &[other]).await, 401, "{base}");
    }

    // Signing out on one port leaves the other signed in.
    let out = client
        .post(format!("{https}/api/v1/auth/logout"))
        .header(header::COOKIE, pair(&tls_cookie));
    let out = out.send().await.expect("answer");
    assert_eq!(
        cookie_of(out.headers()),
        "__Host-moss_session=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax"
    );
    assert_eq!(me(&https, &[&tls_cookie]).await, 401);
    assert_eq!(me(&http, &[&plain_cookie]).await, 200);
    server.finish().await;
}

#[tokio::test]
async fn a_range_of_a_file_comes_over_both_versions() {
    let server = start().await;
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let (_, file) = library_with_file(&server.env, "Heat (1995).mkv", &bytes).await;
    let path = format!("/api/v1/files/{file}/download");
    let (_, link, _) = server.env.call(Method::POST, &path, None).await;
    let url = server.url(str_at(&link, &["url"]));
    for version in [Version::HTTP_11, Version::HTTP_2] {
        let request = server.client(version).get(&url);
        let request = request.header(header::RANGE, "bytes=1000-201000");
        let answer = request.send().await.expect("answer");
        assert_eq!((answer.status().as_u16(), answer.version()), (206, version));
        assert_eq!(
            answer.headers()[header::CONTENT_RANGE],
            "bytes 1000-201000/300000"
        );
        assert!(answer.bytes().await.expect("body") == bytes[1000..=201_000]);
    }
    server.finish().await;
}

/// A body that the test feeds, and a receiver that closes when the server
/// drops it.
fn fed() -> (Router, mpsc::Sender<Bytes>) {
    let (feed, body) = mpsc::channel::<Bytes>(1);
    let body = Arc::new(std::sync::Mutex::new(Some(body)));
    let handler = move || {
        let body = body.lock().expect("lock").take().expect("one request");
        let chunks = futures_util::stream::unfold(body, |mut body| async move {
            let chunk = body.recv().await?;
            Some((Ok::<_, std::io::Error>(chunk), body))
        });
        async move { Body::from_stream(chunks) }
    };
    (Router::new().route("/test/fed", get(handler)), feed)
}

#[tokio::test]
async fn an_event_stream_arrives_while_it_is_written() {
    let server = start().await;
    for version in [Version::HTTP_11, Version::HTTP_2] {
        let request = server
            .client(version)
            .get(server.url("/api/v1/admin/queue/logs/stream"))
            .bearer_auth(&server.env.token);
        let answer = request.send().await.expect("answer");
        assert_eq!(answer.version(), version);
        assert_eq!(answer.headers()[header::CONTENT_TYPE], "text/event-stream");
        let mut answer = answer;
        let line = LogEvent {
            line: LogLine {
                seq: 0,
                at: Timestamp::now(),
                level: "info".into(),
                message: "walking".into(),
                attrs: None,
            },
            job_id: "job".into(),
            task_id: "task".into(),
            kind: "scan.walk".into(),
            key: "films".into(),
        };
        server.env.app.tasks.publish_for_test(line, false).await;
        let mut text = String::new();
        while !text.contains("walking") {
            let chunk = tokio::time::timeout(LONG, answer.chunk()).await;
            let chunk = chunk.expect("an event").expect("open").expect("chunk");
            text.push_str(std::str::from_utf8(&chunk).expect("text"));
        }
    }
    server.stop.cancel();
    server.env.app.close().await.expect("close");
}

/// A client that stops reading a video still gets its other answers.
#[tokio::test]
async fn a_slow_stream_does_not_hold_up_the_others() {
    async fn peer(ConnectInfo(peer): ConnectInfo<SocketAddr>) -> String {
        peer.port().to_string()
    }
    async fn video(
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
    ) -> ([(&'static str, String); 1], Body) {
        let chunks = futures_util::stream::repeat_with(|| {
            Ok::<_, std::io::Error>(Bytes::from(vec![0u8; 64 * 1024]))
        });
        let port = [("x-peer", peer.port().to_string())];
        (port, Body::from_stream(chunks))
    }
    let extra = Router::new()
        .route("/test/video", get(video))
        .route("/test/peer", get(peer));
    let server = start_with(extra, Duration::ZERO).await;
    let client = server.client(Version::HTTP_2);
    let video = client.get(server.url("/test/video")).send().await;
    let video = video.expect("video");
    let connection = video.headers()["x-peer"]
        .to_str()
        .expect("text")
        .to_string();
    for _ in 0..20 {
        let answer = client.get(server.url("/test/peer")).send();
        let answer = tokio::time::timeout(LONG, answer).await.expect("in time");
        let text = answer.expect("answer").text().await.expect("text");
        assert_eq!(text, connection, "the same connection");
    }
    drop(video);
    server.finish().await;
}

/// A room of the admin.
async fn room(env: &Env) -> String {
    let library = env
        .create_library("Films", crate::catalog::KIND_MOVIES)
        .await;
    let heat = movie(env, &library, "Heat").await;
    let body = Some(json!({"item_id": heat}));
    let (status, made, _) = env.call(Method::POST, "/api/v1/lounges", body).await;
    assert_eq!(status, 201, "{made}");
    str_at(&made, &["id"]).to_string()
}

/// Joins the room and gets an answer to a message.
async fn joins<S: super::app_tests_lounge_socket::Io>(ws: &mut WebSocketStream<S>) {
    hello(ws, "tv").await;
    assert_eq!(recv(ws).await["t"], "welcome");
    send(ws, json!({"t": "ping", "c0": 1})).await;
    loop {
        let frame = recv(ws).await;
        assert_ne!(frame, Value::Null);
        if frame["t"] == "pong" {
            return;
        }
    }
}

#[tokio::test]
async fn a_room_opens_over_https_with_http1() {
    let server = start().await;
    let url = format!("/api/v1/lounges/{}/ws", room(&server.env).await);
    let dial = async |origin: String| {
        let wss = server.url(&url).replacen("https", "wss", 1);
        let mut request = wss.into_client_request().expect("request");
        let bearer = format!("Bearer {}", server.env.token);
        let headers = request.headers_mut();
        headers.insert(header::AUTHORIZATION, bearer.parse().expect("header"));
        headers.insert(header::ORIGIN, origin.parse().expect("header"));
        let tls = server.connect("http/1.1").await;
        tokio_tungstenite::client_async(request, tls).await
    };
    assert!(dial("https://evil.test".into()).await.is_err());
    let (mut ws, _) = dial(server.url("")).await.expect("dial");
    joins(&mut ws).await;
    server.finish().await;
}

/// RFC 8441. The open socket does not hold up the end of the server.
#[tokio::test]
async fn a_room_opens_over_http2() {
    let server = start().await;
    let room = room(&server.env).await;
    let io = TokioIo::new(server.connect("h2").await);
    let (mut client, connection) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
        .await
        .expect("http2");
    tokio::spawn(connection);
    // The client knows the server's settings after the first answer.
    let first = Request::get(server.url("/healthz")).body(Body::empty());
    let first = client.send_request(first.expect("request")).await;
    assert_eq!(first.expect("answer").status(), 200);

    let request = |origin: &str| {
        Request::connect(server.url(&format!("/api/v1/lounges/{room}/ws")))
            .extension(hyper::ext::Protocol::from_static("websocket"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", server.env.token),
            )
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::ORIGIN, origin)
            .body(Body::empty())
            .expect("request")
    };
    let refused = client.send_request(request("https://evil.test")).await;
    assert_eq!(refused.expect("answer").status(), 403);
    let opened = client.send_request(request(&server.url(""))).await;
    let opened = opened.expect("answer");
    assert_eq!(opened.status(), 200);
    let io = hyper::upgrade::on(opened).await.expect("upgrade");
    let mut ws = WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Client, None).await;
    joins(&mut ws).await;

    let closing = std::time::Instant::now();
    let reader = tokio::spawn(async move { while recv(&mut ws).await != Value::Null {} });
    drop(client);
    server.finish().await;
    assert!(closing.elapsed() < LONG / 2, "{:?}", closing.elapsed());
    reader.await.expect("the socket closed");
}

/// The event stream reaches a client over `ws`: its first frame, then a
/// change.
async fn streams<S: super::app_tests_lounge_socket::Io>(env: &Env, ws: &mut WebSocketStream<S>) {
    assert_eq!(recv(ws).await, json!({"t": "reset", "reason": "connected"}));
    env.app
        .db
        .announce(vec![crate::platform::changes::Change::job("j1")]);
    assert_eq!(
        recv(ws).await,
        json!({"t": "change", "kind": "job", "ids": ["j1"]})
    );
}

#[tokio::test]
async fn the_event_stream_opens_over_https_with_http1() {
    let server = start().await;
    let wss = server.url("/api/v1/events").replacen("https", "wss", 1);
    let mut request = wss.into_client_request().expect("request");
    let bearer = format!("Bearer {}", server.env.token);
    let headers = request.headers_mut();
    headers.insert(header::AUTHORIZATION, bearer.parse().expect("header"));
    headers.insert(header::ORIGIN, server.url("").parse().expect("header"));
    let tls = server.connect("http/1.1").await;
    let (mut ws, _) = tokio_tungstenite::client_async(request, tls)
        .await
        .expect("dial");
    streams(&server.env, &mut ws).await;
    server.finish().await;
}

/// RFC 8441, as for the Lounge Room socket.
#[tokio::test]
async fn the_event_stream_opens_over_http2() {
    let server = start().await;
    let io = TokioIo::new(server.connect("h2").await);
    let (mut client, connection) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
        .await
        .expect("http2");
    tokio::spawn(connection);
    // The client knows the server's settings after the first answer.
    let first = Request::get(server.url("/healthz")).body(Body::empty());
    let first = client.send_request(first.expect("request")).await;
    assert_eq!(first.expect("answer").status(), 200);
    let request = Request::connect(server.url("/api/v1/events"))
        .extension(hyper::ext::Protocol::from_static("websocket"))
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", server.env.token),
        )
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::ORIGIN, server.url(""))
        .body(Body::empty())
        .expect("request");
    let opened = client.send_request(request).await.expect("answer");
    assert_eq!(opened.status(), 200);
    let io = hyper::upgrade::on(opened).await.expect("upgrade");
    let mut ws = WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Client, None).await;
    streams(&server.env, &mut ws).await;
    drop(ws);
    drop(client);
    server.finish().await;
}

/// A request that runs when the server stops is answered to its end.
#[tokio::test]
async fn an_open_http2_stream_ends_before_the_server() {
    let (extra, feed) = fed();
    let mut server = start_with(extra, LONG).await;
    let client = server.client(Version::HTTP_2);
    let answer = client.get(server.url("/test/fed")).send().await;
    let answer = answer.expect("answer");
    server.stop.cancel();
    // New clients are refused while the open one goes on.
    let mut waiting = Vec::new();
    let refused = tokio::time::timeout(LONG, async {
        while let Ok(tcp) = TcpStream::connect(server.https).await {
            waiting.push(tcp);
        }
    });
    refused.await.expect("new clients are refused");
    // The port is closed, not full: who got in just before is let go.
    for mut tcp in waiting {
        let read = tokio::time::timeout(LONG, tcp.read(&mut [0])).await;
        assert!(read.expect("let go").unwrap_or(0) == 0);
    }
    for _ in 0..3 {
        feed.send(Bytes::from_static(b"abc")).await.expect("feed");
    }
    assert!(!server.served.is_finished());
    drop(feed);
    assert_eq!(answer.bytes().await.expect("body"), "abcabcabc");
    let served = tokio::time::timeout(LONG, &mut server.served).await;
    served.expect("serve ends").expect("join").expect("served");
}

/// A stream that does not end is cut, and nothing of it stays behind.
#[tokio::test]
async fn the_grace_ends_an_endless_http2_stream() {
    let (extra, feed) = fed();
    let server = start_with(extra, Duration::from_millis(20)).await;
    let client = server.client(Version::HTTP_2);
    let answer = client.get(server.url("/test/fed")).send().await;
    let answer = answer.expect("answer");
    server.finish().await;
    assert!(feed.is_closed(), "the server still holds the body");
    assert!(answer.bytes().await.is_err());
}

#[tokio::test]
async fn a_client_that_sends_nothing_does_not_hold_up_the_others() {
    let server = start().await;
    let _silent = TcpStream::connect(server.https).await.expect("connect");
    let _no_preface = server.connect("h2").await;
    let answer = server.client(Version::HTTP_2).get(server.url("/healthz"));
    assert_eq!(answer.send().await.expect("answer").status(), 200);
    server.finish().await;
}

#[tokio::test]
async fn a_client_that_sends_nothing_is_closed_at_the_handshake_limit() {
    use super::listener::{http1_builder, http2_builder, serve_tls, Client, HANDSHAKE_TIMEOUT};
    // The certificate is read on the real clock.
    let folder = tempfile::tempdir().expect("folder");
    let files = TestCert::write(folder.path(), &[HOST]);
    let certificate = crate::platform::tls::Certificate::open(&files.cert, &files.key)
        .await
        .expect("certificate");
    let config = Arc::new(certificate).server_config().expect("config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    tokio::time::pause();
    let serve = |io| {
        let client = Client::new(
            memory_router(Router::new()),
            PEER.parse().expect("peer"),
            None,
            true,
        );
        let builders = (http1_builder(), http2_builder());
        tokio::spawn(serve_tls(
            acceptor.clone(),
            builders,
            io,
            client,
            CancellationToken::new(),
        ));
    };
    let (mut silent, server) = tokio::io::duplex(PIPE_ROOM);
    serve(server);
    let (client, server) = tokio::io::duplex(PIPE_ROOM);
    serve(server);
    // Neither the handshake nor the preface after it comes.
    let mut no_preface = tls_connect(&files, "h2", client).await;
    let begun = tokio::time::Instant::now();
    let closed = async |io: &mut (dyn tokio::io::AsyncRead + Unpin + Send)| {
        let read = tokio::time::timeout(LONG, io.read(&mut [0])).await;
        assert_eq!(read.expect("closed in time").unwrap_or(0), 0);
    };
    closed(&mut silent).await;
    assert_at_limit(begun.elapsed(), HANDSHAKE_TIMEOUT);
    closed(&mut no_preface).await;
    assert_at_limit(begun.elapsed(), HANDSHAKE_TIMEOUT);
}

/// A TLS connection over `io` that trusts `files` and offers the protocol
/// `alpn`.
async fn tls_connect<I>(files: &TestCert, alpn: &str, io: I) -> TlsStream<I>
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut roots = rustls::RootCertStore::empty();
    let der = CertificateDer::from_pem_slice(files.pem.as_bytes()).expect("pem");
    roots.add(der).expect("root");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![alpn.as_bytes().to_vec()];
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from(HOST).expect("name"), io)
        .await
        .expect("handshake")
}

/// One HTTP/2 frame: its type, flags, stream and payload.
async fn read_frame(io: &mut TlsStream<TcpStream>) -> (u8, u8, u32, Vec<u8>) {
    let mut head = [0; 9];
    io.read_exact(&mut head).await.expect("frame head");
    let length = u32::from_be_bytes([0, head[0], head[1], head[2]]);
    let mut payload = vec![0; length as usize];
    io.read_exact(&mut payload).await.expect("frame payload");
    let stream = u32::from_be_bytes([head[5], head[6], head[7], head[8]]);
    (head[3], head[4], stream, payload)
}

fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = (payload.len() as u32).to_be_bytes()[1..].to_vec();
    out.extend([kind, flags]);
    out.extend(stream.to_be_bytes());
    out.extend(payload);
    out
}

/// The limits the server states, and the end of a client that opens streams
/// only to reset them (CVE-2023-44487).
#[tokio::test]
async fn http2_has_limits() {
    const SETTINGS: u8 = 4;
    const GOAWAY: u8 = 7;
    const ENHANCE_YOUR_CALM: u32 = 11;
    let server = start().await;
    let mut io = server.connect("h2").await;
    let mut sent = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    sent.extend(frame(SETTINGS, 0, 0, &[]));
    io.write_all(&sent).await.expect("preface");
    let (kind, _, _, settings) = read_frame(&mut io).await;
    assert_eq!(kind, SETTINGS);
    let mut stated: Vec<(u16, u32)> = settings
        .chunks(6)
        .map(|s| {
            let value = u32::from_be_bytes([s[2], s[3], s[4], s[5]]);
            (u16::from_be_bytes([s[0], s[1]]), value)
        })
        .collect();
    stated.sort_unstable();
    // Streams, a stream's window, the request head, extended CONNECT.
    for want in [(3, 100), (4, 256 * 1024), (6, 32 * 1024), (8, 1)] {
        assert!(stated.contains(&want), "{want:?} in {stated:?}");
    }

    // `GET / https` from the static table, then the authority.
    let mut head = vec![0x82, 0x87, 0x84, 0x41, HOST.len() as u8];
    head.extend(HOST.as_bytes());
    let mut resets = Vec::new();
    for stream in (1..2_000).step_by(2) {
        resets.extend(frame(1, 0x5, stream, &head));
        resets.extend(frame(3, 0, stream, &8u32.to_be_bytes()));
    }
    // The server may close before it has read all.
    let _ = io.write_all(&resets).await;
    let goaway = tokio::time::timeout(LONG, async {
        loop {
            let (kind, _, _, payload) = read_frame(&mut io).await;
            if kind == GOAWAY {
                return u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
            }
        }
    });
    let code = goaway.await.expect("a GOAWAY");
    assert_eq!(code, ENHANCE_YOUR_CALM);
    server.finish().await;
}

/// A new connection gets the renewed certificate.
#[tokio::test]
async fn a_renewed_certificate_needs_no_restart() {
    let server = start().await;
    let before = server.client(Version::HTTP_2);
    let health = server.url("/healthz");
    assert!(before.get(&health).send().await.is_ok());
    let data_dir = server.env.app.config.data_dir.clone();
    let renewed = TestCert::write(std::path::Path::new(&data_dir), &[HOST]);
    server.env.app.tls.certificate().expect("on").reload();

    // The open connection goes on; a new one needs the new root.
    assert!(before.get(&health).send().await.is_ok());
    assert!(server
        .client(Version::HTTP_2)
        .get(&health)
        .send()
        .await
        .is_err());
    let server = Running {
        files: renewed,
        ..server
    };
    let answer = server.client(Version::HTTP_2).get(&health).send().await;
    assert_eq!(answer.expect("answer").status(), 200);
    server.finish().await;
}

// --- the redirect --------------------------------------------------------

/// What the plain port answers to a client at `peer` that asks `host` for
/// `path`: the status and the `Location`.
async fn plain(router: &Router, peer: &str, host: &str, path: &str) -> (u16, String) {
    let mut request = Request::get(path)
        .header(header::HOST, host)
        .body(Body::empty())
        .expect("request");
    let peer: SocketAddr = peer.parse().expect("peer");
    let local = crate::platform::http::LocalAddr("192.0.2.1:8080".parse().expect("addr"));
    request.extensions_mut().insert(ConnectInfo(peer));
    request.extensions_mut().insert(local);
    let answer = router.clone().oneshot(request).await.expect("answer");
    let status = answer.status();
    let location = answer.headers().get(header::LOCATION);
    let location = location.map(|l| l.to_str().expect("text").to_string());
    if status == StatusCode::PERMANENT_REDIRECT || status == StatusCode::MISDIRECTED_REQUEST {
        assert_eq!(answer.headers()[header::CACHE_CONTROL], "no-store");
    }
    (status.as_u16(), location.unwrap_or_default())
}

const PEER: &str = "198.51.100.7:40000";

#[tokio::test]
async fn the_plain_port_sends_its_clients_to_https() {
    let (env, _) = https_env(|cfg| {
        cfg.tls_redirect = true;
        cfg.trusted_proxies = "198.51.100.200".into();
    })
    .await;
    let listeners = Listeners::bind(&env.app).await.expect("bind");
    let port = listeners.https_addr().expect("https").port();
    let router = listeners.plain_router(&env.app, env.router());
    let to = |host: &str, path: &str| (308, format!("https://{host}:{port}{path}"));

    for path in ["/app/?a=b%20c", "/api/v1/server", "/xx/", "/davx/"] {
        let got = plain(&router, PEER, "Media.test:8080", path).await;
        assert_eq!(got, to(HOST, path));
    }
    // The server's own address, which the certificate need not name.
    let got = plain(&router, PEER, "192.0.2.1:8080", "/").await;
    assert_eq!(got, to("192.0.2.1", "/"));

    // A name the client made up gets no link.
    for host in [
        "evil.test",
        "media.test.evil.test",
        "192.0.2.9",
        "a@evil.test",
        "",
    ] {
        let got = plain(&router, PEER, host, "//evil.test/").await;
        assert_eq!(got, (421, String::new()), "{host}");
    }

    // File links (`.strm` files hold them) are never redirected: players do
    // not follow it. Whatever they answer, it is not a redirect.
    for path in ["/x/k/m/f.mkv"] {
        let (status, location) = plain(&router, PEER, HOST, path).await;
        assert!(status != 308 && status != 421, "{path}: {status}");
        assert_eq!(location, "", "{path}");
    }

    // Health checks, this computer and a proxy that speaks HTTPS itself.
    for (peer, path) in [
        (PEER, "/healthz"),
        ("127.0.0.1:40000", "/api/v1/server"),
        ("[::1]:40000", "/api/v1/server"),
        ("198.51.100.200:40000", "/api/v1/server"),
    ] {
        let got = plain(&router, peer, HOST, path).await;
        assert_eq!(got, (200, String::new()), "{peer} {path}");
    }
}

#[tokio::test]
async fn the_redirect_prefers_the_public_url() {
    let (env, _) = https_env(|cfg| {
        cfg.tls_redirect = true;
        cfg.public_url = "https://media.test".into();
    })
    .await;
    let listeners = Listeners::bind(&env.app).await.expect("bind");
    let router = listeners.plain_router(&env.app, env.router());
    for host in ["media.test:8080", "evil.test"] {
        let got = plain(&router, PEER, host, "/app/").await;
        assert_eq!(got, (308, "https://media.test/app/".into()), "{host}");
    }
}

#[tokio::test]
async fn without_the_setting_the_plain_port_serves() {
    let (env, _) = https_env(|_| {}).await;
    let listeners = Listeners::bind(&env.app).await.expect("bind");
    let router = listeners.plain_router(&env.app, env.router());
    let got = plain(&router, PEER, HOST, "/api/v1/server").await;
    assert_eq!(got, (200, String::new()));
}

// --- wrong settings ------------------------------------------------------

/// The start stops and says what to change. After that change it starts.
#[tokio::test]
async fn a_start_error_says_how_to_turn_https_off() {
    let write = |cfg: &Config, on: bool| {
        std::fs::create_dir_all(&cfg.data_dir).expect("data dir");
        let path = std::path::Path::new(&cfg.data_dir).join("settings.toml");
        let text = format!("[server]\ntls = \"{on}\"\ntls_cert = \"/no/such/cert.pem\"\n");
        std::fs::write(path, text).expect("write");
    };
    let env = new_env_with(|cfg| {
        cfg.http_addr = "127.0.0.1:0".into();
        write(cfg, true);
    })
    .await;
    let error = Listeners::bind(&env.app).await.err().expect("an error");
    let file = format!("{}/settings.toml", env.app.config.data_dir);
    assert_eq!(
        error,
        format!(
            "HTTPS is on but cannot start. KOWNIP_SERVER_TLS_CERT: /no/such/cert.pem: \
             No such file or directory (os error 2). To start without HTTPS, set \
             tls = \"false\" under [server] in {file}."
        )
    );

    let env = new_env_with(|cfg| {
        cfg.http_addr = "127.0.0.1:0".into();
        write(cfg, false);
    })
    .await;
    let listeners = Listeners::bind(&env.app).await.expect("bind");
    assert_eq!(listeners.https_addr(), None);

    // Turned on outside the file.
    let (env, _) = https_env(|cfg| cfg.tls_key = String::new()).await;
    let error = Listeners::bind(&env.app).await.err().expect("an error");
    assert!(
        error.contains("KOWNIP_SERVER_TLS_KEY: is empty")
            && error.ends_with("set KOWNIP_SERVER_TLS=false in the environment."),
        "{error}"
    );
}

/// What the next start would refuse is not stored.
#[tokio::test]
async fn a_wrong_setup_is_refused_when_it_is_saved() {
    let env = new_env_with(|cfg| cfg.http_addr = "127.0.0.1:8080".into()).await;
    let files = TestCert::write(&env.scratch_dir("new"), &[HOST]);
    let other = TestCert::write(&env.scratch_dir("other"), &[HOST]);
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let taken = taken.local_addr().unwrap().port();
    let free = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let patch = async |body: Value| {
        let (status, body, _) = env
            .call(Method::PATCH, "/api/v1/admin/config", Some(body))
            .await;
        (status, body)
    };
    let wrong = [
        (json!({}), "KOWNIP_SERVER_TLS_CERT"),
        (
            json!({"KOWNIP_SERVER_TLS_CERT": "/no/cert.pem"}),
            "KOWNIP_SERVER_TLS_CERT",
        ),
        (
            json!({"KOWNIP_SERVER_TLS_CERT": "cert.pem"}),
            "KOWNIP_SERVER_TLS_CERT",
        ),
        (
            json!({"KOWNIP_SERVER_TLS_KEY": other.key}),
            "KOWNIP_SERVER_TLS_KEY",
        ),
        (
            json!({"KOWNIP_SERVER_TLS_PORT": 8080}),
            "KOWNIP_SERVER_TLS_PORT",
        ),
        (
            json!({"KOWNIP_SERVER_TLS_PORT": taken}),
            "KOWNIP_SERVER_TLS_PORT",
        ),
    ];
    for (i, (change, blamed)) in wrong.into_iter().enumerate() {
        let mut body = json!({"KOWNIP_SERVER_TLS": "true"});
        if i > 0 {
            body["KOWNIP_SERVER_TLS_CERT"] = json!(files.cert);
            body["KOWNIP_SERVER_TLS_KEY"] = json!(files.key);
            body["KOWNIP_SERVER_TLS_PORT"] = json!(free);
        }
        for (key, value) in change.as_object().expect("object") {
            body[key] = value.clone();
        }
        let (status, answer) = patch(body).await;
        assert_eq!(status, 400, "{answer}");
        assert_eq!(str_at(&answer, &["error", "code"]), "invalid_value");
        let message = str_at(&answer, &["error", "message"]);
        assert!(message.starts_with(blamed), "{message}");
    }
    let stored = env.app.settings.get().await.expect("settings");
    let on = stored.iter().find(|r| r.key() == "KOWNIP_SERVER_TLS");
    assert_eq!(on.expect("setting").value.text(), "false");

    let (status, answer) = patch(json!({
        "KOWNIP_SERVER_TLS": "true",
        "KOWNIP_SERVER_TLS_CERT": files.cert,
        "KOWNIP_SERVER_TLS_KEY": files.key,
        "KOWNIP_SERVER_TLS_PORT": free,
    }))
    .await;
    assert_eq!(status, 200, "{answer}");
    // Off is always possible, also when the files are gone.
    std::fs::remove_file(&files.cert).expect("remove");
    let (status, answer) = patch(json!({"KOWNIP_SERVER_TLS": "false"})).await;
    assert_eq!(status, 200, "{answer}");
}

/// The port that the server uses now is not "in use".
#[tokio::test]
async fn the_running_port_can_be_saved_again() {
    let server = start().await;
    let (status, answer, _) = server
        .env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({
                "KOWNIP_SERVER_TLS": "true",
                "KOWNIP_SERVER_TLS_CERT": server.files.cert,
                "KOWNIP_SERVER_TLS_KEY": server.files.key,
                "KOWNIP_SERVER_TLS_PORT": server.https.port(),
            })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    server.finish().await;
}

// --- connections over memory ---------------------------------------------
//
// The time limit tests serve one connection over an in-memory pipe, with the
// builders, limits and request wrapping of a port, on a paused clock. All the
// connection waits on is then a task of the test's own runtime, so the clock
// moves only when every task waits on a timer, and each time measured is the
// exact one. Over a real socket the runtime also waits on the kernel, and the
// paused clock jumps ahead meanwhile by a load-dependent amount.

/// The client's end of a connection served over memory.
type Pipe = tokio::io::DuplexStream;

/// Room in each direction of a [`Pipe`]. A client that does not read fills
/// it, as it fills a socket's buffer.
const PIPE_ROOM: usize = 64 * 1024;

/// How late a timer may fire: tokio rounds a deadline up to its next
/// millisecond.
const TICK: Duration = Duration::from_millis(1);

/// A router that answers [`OK`] from memory, and `extra`.
fn memory_router(extra: Router) -> Router {
    Router::new().route(OK, get(|| async { "ok" })).merge(extra)
}

/// Serves one connection to `router` over memory: HTTP/2 when `http2`
/// (prior knowledge, no TLS), else HTTP/1.1. Returns the client's end.
fn serve_in_memory(router: Router, http2: bool) -> Pipe {
    use super::listener::{http1_builder, http2_builder, serve_http1, serve_http2, Client};
    let (client, server) = tokio::io::duplex(PIPE_ROOM);
    let side = Client::new(router, PEER.parse().expect("peer"), None, false);
    let stop = CancellationToken::new();
    if http2 {
        tokio::spawn(serve_http2(http2_builder(), server, side, stop));
    } else {
        tokio::spawn(serve_http1(http1_builder(), server, side, stop));
    }
    client
}

/// Sends `head` on a new HTTP/1.1 connection to `router` over memory.
async fn request_in_memory(router: Router, head: &str) -> Pipe {
    let mut io = serve_in_memory(router, false);
    io.write_all(head.as_bytes()).await.expect("send");
    io
}

// --- idle connections and accepts ----------------------------------------

/// An HTTP/1.1 connection over memory that has been answered once.
async fn answered_once() -> Pipe {
    let head = format!("GET {OK} HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    let mut io = request_in_memory(memory_router(Router::new()), &head).await;
    let mut answer = [0; 1024];
    assert!(io.read(&mut answer).await.expect("answer") > 0);
    io
}

/// Whether `io` is closed within `wait` of paused time. What it still
/// carries is read and dropped.
async fn closed_within(io: &mut Pipe, wait: Duration) -> bool {
    let mut rest = Vec::new();
    tokio::time::timeout(wait, io.read_to_end(&mut rest))
        .await
        .is_ok()
}

/// Asserts that `waited` is `limit`, give or take a timer [`TICK`].
#[track_caller]
fn assert_at_limit(waited: Duration, limit: Duration) {
    assert!(
        waited >= limit && waited <= limit + TICK,
        "{waited:?}, limit {limit:?}"
    );
}

/// Trickles a request head onto `io`, a byte every 3 s, and returns the time
/// until the connection was cut, if it was.
async fn trickle_head(io: &mut Pipe) -> Option<Duration> {
    let begun = tokio::time::Instant::now();
    for byte in b"GET /test-ok HTTP/1.1\r\nHost: x\r\n"
        .iter()
        .cycle()
        .take(40)
    {
        if io.write_all(&[*byte]).await.is_err() || closed_within(io, Duration::from_secs(3)).await
        {
            return Some(begun.elapsed());
        }
    }
    None
}

#[tokio::test(start_paused = true)]
async fn an_idle_keep_alive_connection_lives_past_the_head_limit_and_closes_at_the_idle_limit() {
    let mut io = answered_once().await;
    // Still open after the head limit (hyper alone closed it at 10 s) ...
    assert!(!closed_within(&mut io, crate::platform::http::idle::HEAD * 2).await);
    // ... and a second request on it works ...
    let ask = format!("GET {OK} HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(ask.as_bytes()).await.expect("send");
    let mut answer = [0; 1024];
    assert!(io.read(&mut answer).await.expect("answer") > 0);
    // ... until the idle limit, counted from the last traffic.
    let answered = tokio::time::Instant::now();
    assert!(closed_within(&mut io, crate::platform::http::idle::IDLE * 2).await);
    assert_at_limit(answered.elapsed(), crate::platform::http::idle::IDLE);
}

#[tokio::test(start_paused = true)]
async fn a_slow_request_head_is_cut_at_the_head_limit_however_it_trickles() {
    let mut io = answered_once().await;
    // Each byte is traffic, the head is never complete.
    let cut = trickle_head(&mut io).await;
    let waited = cut.expect("the connection stayed open");
    assert_at_limit(waited, crate::platform::http::idle::HEAD);
}

#[tokio::test(start_paused = true)]
async fn a_silent_response_is_not_an_idle_connection() {
    // A handler that answers late keeps its connection: a request in flight is
    // not idle.
    let slow = Router::new().route(
        "/slow",
        get(|| async {
            tokio::time::sleep(crate::platform::http::idle::IDLE * 2).await;
            "late"
        }),
    );
    let head = format!("GET /slow HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    let mut io = request_in_memory(memory_router(slow), &head).await;
    let mut answer = vec![0; 1024];
    let read =
        tokio::time::timeout(crate::platform::http::idle::IDLE * 4, io.read(&mut answer)).await;
    let n = read.expect("an answer").expect("read");
    assert!(String::from_utf8_lossy(&answer[..n]).starts_with("HTTP/1.1 200"));
}

#[test]
fn failed_accepts_wait_longer_each_time_up_to_a_second() {
    use super::listener::Backoff;
    let mut backoff = Backoff::default();
    let waits: Vec<_> = (0..12).map(|_| backoff.next()).collect();
    assert_eq!(waits[0], Duration::from_millis(5));
    assert_eq!(waits[1], Duration::from_millis(10));
    assert!(waits.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(*waits.last().unwrap(), Duration::from_secs(1));
    backoff.reset();
    assert_eq!(backoff.next(), Duration::from_millis(5));
}

#[tokio::test]
async fn accepted_connections_have_nodelay_on_the_plain_port_too() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = CancellationToken::new();
    let (seen, mut got) = mpsc::channel(1);
    let serving = tokio::spawn(super::listener::accept_loop(
        listener,
        stop.clone(),
        Duration::from_secs(1),
        limits(8, 8),
        move |stream, _| {
            let seen = seen.clone();
            async move {
                seen.send(stream.nodelay().expect("nodelay"))
                    .await
                    .expect("send");
            }
        },
    ));
    let _client = TcpStream::connect(addr).await.expect("connect");
    assert!(
        got.recv().await.expect("a connection"),
        "TCP_NODELAY is off"
    );
    stop.cancel();
    serving.await.expect("ends");
}

#[tokio::test]
async fn no_more_connections_run_than_the_limit_and_the_rest_wait() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = CancellationToken::new();
    let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (started, mut starts) = mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let (r, rel) = (Arc::clone(&running), Arc::clone(&release));
    let serving = tokio::spawn(super::listener::accept_loop(
        listener,
        stop.clone(),
        Duration::from_secs(1),
        limits(2, 2),
        move |_stream, _| {
            let (r, rel, started) = (Arc::clone(&r), Arc::clone(&rel), started.clone());
            async move {
                r.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                started.send(()).expect("send");
                rel.notified().await;
                r.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        },
    ));
    let mut clients = Vec::new();
    for _ in 0..3 {
        clients.push(TcpStream::connect(addr).await.expect("connect"));
    }
    starts.recv().await.expect("first");
    starts.recv().await.expect("second");
    // The third is not served while two run, however long it waits.
    tokio::task::yield_now().await;
    let third = tokio::time::timeout(Duration::from_millis(300), starts.recv()).await;
    assert!(third.is_err(), "a third connection ran");
    assert_eq!(running.load(std::sync::atomic::Ordering::SeqCst), 2);
    // One ends: the third gets its turn.
    release.notify_one();
    tokio::time::timeout(LONG, starts.recv())
        .await
        .expect("third in time");
    release.notify_waiters();
    stop.cancel();
    serving.await.expect("ends");
}

#[test]
fn only_a_clients_own_failure_skips_the_accept_wait() {
    use super::listener::is_client_error;
    use std::io::{Error, ErrorKind};
    assert!(is_client_error(&Error::from(ErrorKind::ConnectionAborted)));
    assert!(is_client_error(&Error::from(ErrorKind::ConnectionReset)));
    // No free file descriptors (EMFILE) and the like need the wait.
    assert!(!is_client_error(&Error::from_raw_os_error(24)));
    assert!(!is_client_error(&Error::other("full")));
}

/// What the plain port answers to a WebDAV request, with the headers.
async fn dav_on_plain(router: &Router, peer: &str, path: &str) -> (u16, Value, bool) {
    let mut request = Request::get(path)
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, "Basic dXNlcjpzZWNyZXQ=")
        .body(Body::empty())
        .expect("request");
    let peer: SocketAddr = peer.parse().expect("peer");
    request.extensions_mut().insert(ConnectInfo(peer));
    let answer = router.clone().oneshot(request).await.expect("answer");
    let status = answer.status().as_u16();
    let challenged = answer.headers().contains_key(header::WWW_AUTHENTICATE);
    let body = axum::body::to_bytes(answer.into_body(), 1 << 20)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&body).unwrap_or(Value::Null),
        challenged,
    )
}

#[tokio::test]
async fn webdav_on_the_plain_port_is_refused_while_https_is_on() {
    for redirect in [false, true] {
        let (env, _) = https_env(|cfg| {
            cfg.tls_redirect = redirect;
            cfg.export_webdav_enabled = true;
        })
        .await;
        let listeners = Listeners::bind(&env.app).await.expect("bind");
        let router = listeners.plain_router(&env.app, env.router());
        for path in ["/dav", "/dav/", "/dav/library/Films/"] {
            let (status, body, challenged) = dav_on_plain(&router, PEER, path).await;
            assert_eq!(status, 403, "{path} redirect={redirect}");
            assert_eq!(body["error"]["code"], "dav_needs_https");
            assert!(
                !challenged,
                "{path}: the client must not be asked for the secret"
            );
        }
        // This computer is not refused (the secret does not cross a network).
        let (status, _, _) = dav_on_plain(&router, "127.0.0.1:40000", "/dav/").await;
        assert_ne!(status, 403);
        // Other paths are not touched by this rule.
        let (status, _, _) = dav_on_plain(&router, PEER, "/davx/").await;
        assert_ne!(status, 403);
    }
}

#[tokio::test]
async fn webdav_on_the_plain_port_works_while_https_is_off() {
    let env = new_env_with(|cfg| cfg.export_webdav_enabled = true).await;
    let (status, _, challenged) = dav_on_plain(&env.router(), PEER, "/dav/").await;
    assert_eq!(status, 401);
    assert!(challenged, "the normal sign-in challenge");
}

// --- limits that hyper has not -------------------------------------------

fn limits(total: usize, per_address: usize) -> Limits {
    Limits {
        total,
        per_address,
        exempt: Box::new(|_| false),
    }
}

/// Set when the endless answer of [`stalls`] is dropped.
#[derive(Default)]
struct Dropped {
    set: std::sync::atomic::AtomicBool,
    wake: tokio::sync::Notify,
}

impl Dropped {
    fn is_set(&self) -> bool {
        self.set.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn wait(&self) {
        self.wake.notified().await;
    }
}

/// A router with the handlers the limit tests need.
fn stalls() -> (Router, Arc<Dropped>) {
    struct Guard(Arc<Dropped>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.set.store(true, std::sync::atomic::Ordering::SeqCst);
            // Kept for a later `wait` when nobody waits yet.
            self.0.wake.notify_one();
        }
    }
    let dropped = Arc::new(Dropped::default());
    let flag = Arc::clone(&dropped);
    let router = Router::new()
        // Reads its body: a body that stops coming must not hold it for good.
        .route(
            "/echo",
            axum::routing::post(|body: Bytes| async move { body.len().to_string() }),
        )
        // An endless answer: a client that does not read must not hold it.
        .route(
            "/endless",
            get(move || {
                let guard = Guard(Arc::clone(&flag));
                async move {
                    let chunks = futures_util::stream::unfold(guard, |guard| async move {
                        Some((
                            Ok::<_, std::io::Error>(Bytes::from(vec![7u8; 64 * 1024])),
                            guard,
                        ))
                    });
                    Body::from_stream(chunks)
                }
            }),
        )
        // Silent for longer than every limit between two chunks.
        .route(
            "/quiet",
            get(|| async {
                let chunks = futures_util::stream::unfold(0, |n| async move {
                    if n == 2 {
                        return None;
                    }
                    if n == 1 {
                        tokio::time::sleep(crate::platform::http::idle::IDLE * 2).await;
                    }
                    Some((Ok::<_, std::io::Error>(Bytes::from_static(b"x")), n + 1))
                });
                Body::from_stream(chunks)
            }),
        );
    (router, dropped)
}

#[tokio::test(start_paused = true)]
async fn a_request_body_that_stops_coming_ends_the_request_and_frees_the_slot() {
    let (extra, _) = stalls();
    let head = format!("POST /echo HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 1000\r\n\r\nabc");
    let mut io = request_in_memory(memory_router(extra), &head).await;
    let begun = tokio::time::Instant::now();
    let mut seen = Vec::new();
    let closed = tokio::time::timeout(
        crate::platform::http::idle::BODY * 4,
        io.read_to_end(&mut seen),
    )
    .await;
    assert!(closed.is_ok(), "the connection stayed open");
    assert_at_limit(begun.elapsed(), crate::platform::http::idle::BODY);
    assert!(
        String::from_utf8_lossy(&seen).starts_with("HTTP/1.1 4"),
        "{seen:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_client_that_does_not_read_is_cut_when_a_write_stalls() {
    let (extra, dropped) = stalls();
    let head = format!("GET /endless HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    let _silent = request_in_memory(memory_router(extra), &head).await;
    // The pipe is full at once.
    let begun = tokio::time::Instant::now();
    let limit = crate::platform::http::idle::WRITE_STALL;
    let cut = tokio::time::timeout(limit * 3, dropped.wait()).await;
    cut.expect("never cut");
    assert_at_limit(begun.elapsed(), limit);
}

#[tokio::test(start_paused = true)]
async fn a_handler_that_is_silent_between_chunks_is_not_cut() {
    let (extra, _) = stalls();
    let head = format!("GET /quiet HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n");
    let mut io = request_in_memory(memory_router(extra), &head).await;
    let mut seen = Vec::new();
    let read = tokio::time::timeout(
        crate::platform::http::idle::IDLE * 4,
        io.read_to_end(&mut seen),
    )
    .await;
    read.expect("an answer").expect("read");
    let text = String::from_utf8_lossy(&seen);
    assert!(
        text.starts_with("HTTP/1.1 200") && text.ends_with("0\r\n\r\n"),
        "{text:?}"
    );
    assert_eq!(text.matches("1\r\nx\r\n").count(), 2, "{text:?}");
}

/// `GET path` as the first stream of a raw HTTP/2 client of `router` over
/// memory: the connection preface, its SETTINGS (`settings`, as written on
/// the wire), and the request.
async fn h2_get(router: Router, path: &str, settings: &[u8]) -> Pipe {
    let mut io = serve_in_memory(router, true);
    let mut sent = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    sent.extend(frame(4, 0, 0, settings));
    // :method GET, :scheme https, :path (literal), :authority (literal).
    let mut head = vec![0x82, 0x87, 0x44, path.len() as u8];
    head.extend(path.as_bytes());
    head.extend([0x41, HOST.len() as u8]);
    head.extend(HOST.as_bytes());
    sent.extend(frame(1, 0x5, 1, &head));
    io.write_all(&sent).await.expect("preface and request");
    io
}

/// What the server sends on a raw HTTP/2 connection, frame by frame, until it
/// ends or says GOAWAY. PINGs from the server are answered; the client sends a
/// PING of its own every `ping_every`, if given.
fn h2_frames(io: Pipe, ping_every: Option<Duration>) -> mpsc::UnboundedReceiver<(u8, u8, u32)> {
    let (mut reader, mut writer) = tokio::io::split(io);
    let (frames, got) = mpsc::unbounded_channel();
    let (answers, mut to_answer) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        loop {
            let mut head = [0; 9];
            if reader.read_exact(&mut head).await.is_err() {
                return;
            }
            let length = u32::from_be_bytes([0, head[0], head[1], head[2]]);
            let mut payload = vec![0; length as usize];
            if reader.read_exact(&mut payload).await.is_err() {
                return;
            }
            let stream = u32::from_be_bytes([head[5] & 0x7f, head[6], head[7], head[8]]);
            if head[3] == 6 && head[4] & 1 == 0 {
                let _ = answers.send(frame(6, 1, 0, &payload));
            }
            let _ = frames.send((head[3], head[4], stream));
            if head[3] == 7 {
                return;
            }
        }
    });
    tokio::spawn(async move {
        loop {
            let tick = async {
                match ping_every {
                    Some(every) => tokio::time::sleep(every).await,
                    None => std::future::pending().await,
                }
            };
            let out = tokio::select! {
                out = to_answer.recv() => match out { Some(out) => out, None => return },
                _ = tick => frame(6, 0, 0, &[0; 8]),
            };
            if writer.write_all(&out).await.is_err() {
                return;
            }
        }
    });
    got
}

/// Waits for a frame that ends stream 1.
async fn until_stream_one_ends(got: &mut mpsc::UnboundedReceiver<(u8, u8, u32)>) {
    while let Some((kind, flags, stream)) = got.recv().await {
        if stream == 1 && (kind == 0 || kind == 1) && flags & 1 != 0 {
            return;
        }
    }
    panic!("the connection ended before the stream did");
}

/// How long until the server says GOAWAY or closes.
async fn until_closed(
    got: &mut mpsc::UnboundedReceiver<(u8, u8, u32)>,
    within: Duration,
) -> Option<Duration> {
    let begun = tokio::time::Instant::now();
    let ended = tokio::time::timeout(within, async {
        while let Some((kind, ..)) = got.recv().await {
            if kind == 7 {
                return;
            }
        }
    })
    .await;
    ended.ok().map(|()| begun.elapsed())
}

#[tokio::test(start_paused = true)]
async fn an_http2_connection_without_streams_closes_a_minute_after_the_last_one() {
    let io = h2_get(memory_router(Router::new()), OK, &[]).await;
    // The client pings every 20 s: traffic that is not a request must not keep
    // the connection open, and the server's own pings are answered.
    let mut got = h2_frames(io, Some(Duration::from_secs(20)));
    until_stream_one_ends(&mut got).await;
    let waited = until_closed(&mut got, crate::platform::http::idle::IDLE * 4).await;
    let waited = waited.expect("the connection stayed open");
    assert_at_limit(waited, crate::platform::http::idle::IDLE);
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_a_silent_handler_is_not_cut_over_http2() {
    use http_body_util::BodyExt as _;
    let (extra, _) = stalls();
    let io = serve_in_memory(memory_router(extra), true);
    let (mut send, connection) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(io))
            .await
            .expect("handshake");
    tokio::spawn(connection);
    let request = Request::get(format!("https://{HOST}/quiet"))
        .body(http_body_util::Empty::<Bytes>::new())
        .expect("request");
    let answer = tokio::time::timeout(
        crate::platform::http::idle::IDLE * 4,
        send.send_request(request),
    )
    .await
    .expect("an answer")
    .expect("send");
    let body = tokio::time::timeout(
        crate::platform::http::idle::IDLE * 4,
        answer.into_body().collect(),
    )
    .await
    .expect("a body")
    .expect("bytes")
    .to_bytes();
    assert_eq!(&body[..], b"xx");
}

#[tokio::test(start_paused = true)]
async fn an_http2_client_that_gives_no_window_is_cut_after_the_stall_limit() {
    let (extra, dropped) = stalls();
    // SETTINGS_INITIAL_WINDOW_SIZE (4) = 0: no stream may receive data, the
    // pipe is never full.
    let settings = [0, 4, 0, 0, 0, 0];
    let io = h2_get(memory_router(extra), "/endless", &settings).await;
    let _frames = h2_frames(io, None);
    let begun = tokio::time::Instant::now();
    let limit = crate::platform::http::idle::WRITE_STALL;
    let cut = tokio::time::timeout(limit * 2, dropped.wait()).await;
    cut.expect("never cut");
    assert_at_limit(begun.elapsed(), limit);
}

#[tokio::test(start_paused = true)]
async fn a_tunnel_that_ended_does_not_exempt_its_http2_connection() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let held = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&held);
    let extra = Router::new().route(
        "/tunnel",
        axum::routing::on(
            axum::routing::MethodFilter::GET.or(axum::routing::MethodFilter::CONNECT),
            move |axum::Extension(tunnel): axum::Extension<crate::platform::http::idle::Tunnel>| {
                let seen = Arc::clone(&seen);
                async move {
                    // Like a socket task: holds the tunnel, then ends.
                    tokio::spawn(async move {
                        seen.store(true, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(90)).await;
                        drop(tunnel);
                        seen.store(false, Ordering::SeqCst);
                    });
                    "ok"
                }
            },
        ),
    );
    let io = h2_get(memory_router(extra), "/tunnel", &[]).await;
    let mut got = h2_frames(io, None);
    until_stream_one_ends(&mut got).await;
    // While the tunnel is held the connection is not idle, even past a minute.
    tokio::time::sleep(crate::platform::http::idle::IDLE + Duration::from_secs(10)).await;
    assert!(held.load(Ordering::SeqCst), "the tunnel task ended early");
    assert!(
        until_closed(&mut got, Duration::from_secs(1))
            .await
            .is_none(),
        "closed while the tunnel was open"
    );
    // After it ends (at 90 s), the idle limit applies again.
    let waited = until_closed(&mut got, crate::platform::http::idle::IDLE * 4).await;
    let waited = waited.expect("the connection stayed open for good");
    let ended =
        Duration::from_secs(90) - (crate::platform::http::idle::IDLE + Duration::from_secs(11));
    assert_at_limit(waited, ended + crate::platform::http::idle::IDLE);
}

#[tokio::test(start_paused = true)]
async fn a_connect_that_was_refused_does_not_turn_off_the_limits_of_its_connection() {
    // Answered 4xx by the router, and hyper keeps the connection.
    let connect = format!("CONNECT {HOST}:443 HTTP/1.1\r\nHost: {HOST}:443\r\n\r\n");
    let refused = async || {
        let mut io = request_in_memory(memory_router(Router::new()), &connect).await;
        let mut answer = [0; 1024];
        let n = io.read(&mut answer).await.expect("an answer");
        let text = String::from_utf8_lossy(&answer[..n]).to_string();
        assert!(
            !text.starts_with("HTTP/1.1 2") && !text.starts_with("HTTP/1.1 101"),
            "{text}"
        );
        io
    };
    // The idle limit still applies, counted from the answer ...
    let mut io = refused().await;
    let answered = tokio::time::Instant::now();
    assert!(closed_within(&mut io, crate::platform::http::idle::IDLE * 2).await);
    assert_at_limit(answered.elapsed(), crate::platform::http::idle::IDLE);
    // ... and the head limit too.
    let mut io = refused().await;
    let cut = trickle_head(&mut io).await;
    assert_at_limit(
        cut.expect("the head trickled on"),
        crate::platform::http::idle::HEAD,
    );
}

#[tokio::test]
async fn a_public_request_body_has_a_total_deadline() {
    // The app's router, set up on the real clock (it waits on the database).
    let env = new_env_with(|_| {}).await;
    let router = env.router();
    tokio::time::pause();
    let head = format!(
        "POST /api/v1/auth/login HTTP/1.1\r\nHost: {HOST}\r\nContent-Type: application/json\r\nContent-Length: 200\r\n\r\n"
    );
    let mut io = request_in_memory(router, &head).await;
    let begun = tokio::time::Instant::now();
    // A byte every 8 s: well inside the frame limit, never done.
    let mut seen = Vec::new();
    loop {
        if io.write_all(b" ").await.is_err() {
            break;
        }
        let mut chunk = [0; 512];
        match tokio::time::timeout(Duration::from_secs(8), io.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(n)) => seen.extend_from_slice(&chunk[..n]),
            Err(_) => {}
        }
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "the body trickled on"
        );
    }
    assert_at_limit(begun.elapsed(), crate::platform::api::routes::PUBLIC_BODY);
    let seen = String::from_utf8_lossy(&seen);
    assert!(seen.starts_with("HTTP/1.1 408"), "{seen}");
    assert!(seen.contains(r#""code":"body_timeout""#), "{seen}");
    tokio::time::resume();
    env.app.close().await.expect("close");
}

#[test]
fn an_ipv6_client_is_one_client_by_its_64() {
    use super::listener::share_key;
    use std::net::IpAddr;
    let a: IpAddr = "2001:db8:1:2::1".parse().unwrap();
    let b: IpAddr = "2001:db8:1:2:ffff:ffff:ffff:ffff".parse().unwrap();
    let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
    assert_eq!(share_key(a), share_key(b));
    assert_ne!(share_key(a), share_key(other));
    let v4: IpAddr = "192.0.2.7".parse().unwrap();
    assert_eq!(share_key(v4), v4);
}

/// A reader that takes `bytes` every `every` of the endless answer, and the
/// time until the server drops the answer, if it does within `within`.
async fn reader_cut_after(bytes: usize, every: Duration, within: Duration) -> Option<Duration> {
    let (extra, dropped) = stalls();
    let head = format!("GET /endless HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    let mut io = request_in_memory(memory_router(extra), &head).await;
    let begun = tokio::time::Instant::now();
    let mut buffer = vec![0; bytes];
    loop {
        if dropped.is_set() {
            return Some(begun.elapsed());
        }
        if begun.elapsed() > within {
            return None;
        }
        tokio::time::sleep(every).await;
        let read = tokio::time::timeout(Duration::from_millis(1), io.read(&mut buffer)).await;
        if matches!(read, Ok(Ok(0)) | Ok(Err(_))) {
            return Some(begun.elapsed());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_takes_a_byte_a_minute_is_cut_but_a_slow_one_is_not() {
    let stall = crate::platform::http::idle::WRITE_STALL;
    // One byte every 59 s is no progress.
    let cut = reader_cut_after(1, Duration::from_secs(59), stall * 3).await;
    let cut = cut.expect("a trickle reader was not cut");
    assert!(
        cut >= stall && cut < stall + Duration::from_secs(70),
        "{cut:?}"
    );
    // 256 KiB every 30 s is slow, and well above 16 KiB in five minutes.
    let cut = reader_cut_after(256 * 1024, Duration::from_secs(30), stall * 3).await;
    assert_eq!(cut, None, "a reader above the rate was cut");
}

#[tokio::test]
async fn the_wait_for_a_graceful_close_is_bounded() {
    use crate::platform::http::idle::Activity;
    // A connection that never ends, however it is asked to.
    let mut never = std::pin::pin!(std::future::pending::<()>());
    let activity = Activity::new(true);
    let stop = CancellationToken::new();
    tokio::time::pause();
    let begun = tokio::time::Instant::now();
    super::listener::watch(never.as_mut(), |_| {}, &activity, &stop).await;
    let waited = begun.elapsed();
    let want = crate::platform::http::idle::IDLE + crate::platform::http::idle::HEAD;
    assert!(
        waited >= want && waited < want + Duration::from_secs(1),
        "{waited:?}"
    );
}

#[tokio::test]
async fn one_address_cannot_take_more_than_its_share() {
    let accepted = |limits: Limits| async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let stop = CancellationToken::new();
        let release = Arc::new(tokio::sync::Notify::new());
        let (started, mut starts) = mpsc::unbounded_channel();
        let rel = Arc::clone(&release);
        let serving = tokio::spawn(super::listener::accept_loop(
            listener,
            stop.clone(),
            Duration::from_secs(1),
            limits,
            move |stream, _| {
                let (rel, started) = (Arc::clone(&rel), started.clone());
                async move {
                    let _open = stream;
                    started.send(()).expect("send");
                    rel.notified().await;
                }
            },
        ));
        let mut clients = Vec::new();
        for _ in 0..3 {
            clients.push(TcpStream::connect(addr).await.expect("connect"));
        }
        let mut served = 0;
        while tokio::time::timeout(Duration::from_millis(300), starts.recv())
            .await
            .is_ok()
        {
            served += 1;
        }
        // The third, if refused, is closed at once.
        let mut byte = [0; 1];
        let refused = tokio::time::timeout(Duration::from_millis(300), clients[2].read(&mut byte))
            .await
            .is_ok();
        // A slot given back is used again.
        release.notify_waiters();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _again = TcpStream::connect(addr).await.expect("connect");
        let again = tokio::time::timeout(Duration::from_secs(5), starts.recv())
            .await
            .is_ok();
        release.notify_waiters();
        stop.cancel();
        serving.await.expect("ends");
        (served, refused, again)
    };
    assert_eq!(accepted(limits(10, 2)).await, (2, true, true));
    // A trusted proxy's address is not limited.
    let proxy = Limits {
        exempt: Box::new(|_| true),
        ..limits(10, 2)
    };
    assert_eq!(accepted(proxy).await, (3, false, true));
}

#[tokio::test]
async fn a_connection_that_ends_at_once_gives_its_slot_back() {
    // A failed TLS handshake ends its task like this.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = CancellationToken::new();
    let (started, mut starts) = mpsc::unbounded_channel();
    let serving = tokio::spawn(super::listener::accept_loop(
        listener,
        stop.clone(),
        Duration::from_secs(1),
        limits(1, 1),
        move |_stream, _| {
            let started = started.clone();
            async move {
                started.send(()).expect("send");
            }
        },
    ));
    for _ in 0..4 {
        let _client = TcpStream::connect(addr).await.expect("connect");
        tokio::time::timeout(LONG, starts.recv())
            .await
            .expect("served")
            .expect("open");
    }
    stop.cancel();
    serving.await.expect("ends");
}
