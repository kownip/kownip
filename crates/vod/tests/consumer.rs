//! Port of `testdata/consumer/consumer_test.go`: the out-of-module embedding
//! test for the public `vod` API.
//!
//! Go keeps this in a separate package that imports only `github.com/kownip/vod`
//! and the standard library, so anything that needs `internal/` to compile is a
//! broken public API. A Cargo integration test gives the same guarantee: it is
//! a separate crate that can name only `vod`'s public items.
//!
//! Unlike the in-crate ports in `src/api/*_tests.rs`, this file deliberately
//! builds its own `Source`/`File` (like the Go test's `corpusSource`/`osFile`),
//! opens its own index database and talks to a real HTTP server for `open_url`,
//! so the public surface is exercised the way a media server uses it. The
//! byte-oracle test at the bottom compares the public output with recordings
//! captured from the Go implementation (`testdata/probe` and the handler
//! snapshots).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use vod::api::{
    json, new, open_url, Engine, Hooks, IndexDialect, LoadEvent, MediaInfo, Options, Request,
    RequestCompletion, Response, Target, ERR_CLOSE_TIMEOUT, ERR_NOT_FOUND, MODE_REMUX,
    PACKAGER_FMP4, PACKAGER_MPEGTS, PACKAGER_WEBM, PROTOCOL_DASH, PROTOCOL_HLS, TRACK_AUDIO,
};
use vod::context::Context;
use vod::database::Database;
use vod::error::Error;
use vod::gotime::Time;
use vod::{File, Id, Source};

// ---------------------------------------------------------------------------
// Corpus plumbing (Go's corpusDir and corpusSource).
// ---------------------------------------------------------------------------

/// corpusDir resolves the repository corpus, two levels above this crate.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files"));
    dir.join("avc_aac.mp4").is_file().then_some(dir)
}

/// corpusSource is a media server's own Source: the test implements the public
/// interface rather than using `DirSource`. It mirrors the Go test's checks
/// (`""`, `.`, `..` and anything that is not a base name are not found).
struct CorpusSource {
    root: PathBuf,
}

impl Source for CorpusSource {
    fn open(&self, _ctx: &Context, id: &Id) -> vod::error::Result<Box<dyn File>> {
        let name = id.as_bytes();
        if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
            return Err(ERR_NOT_FOUND.clone());
        }
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            self.root.join(std::ffi::OsStr::from_bytes(name))
        };
        #[cfg(not(unix))]
        let path = self.root.join(String::from_utf8_lossy(name).into_owned());
        let file = std::fs::File::open(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ERR_NOT_FOUND.clone()
            } else {
                Error::from_io(&error)
            }
        })?;
        let metadata = file.metadata().map_err(|error| Error::from_io(&error))?;
        Ok(Box::new(OsFile {
            file,
            size: metadata.len() as i64,
            mod_time: metadata.modified().map(Time::from).unwrap_or_default(),
        }))
    }
}

/// osFile is the Go test's `osFile`: an `*os.File` plus the size and mtime the
/// media server captured at open time.
struct OsFile {
    file: std::fs::File,
    size: i64,
    mod_time: Time,
}

impl File for OsFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if off < 0 {
            return (0, Some(Error::new("readat: negative offset")));
        }
        #[cfg(unix)]
        let result = {
            use std::os::unix::fs::FileExt;
            self.file.read_at(buf, off as u64)
        };
        #[cfg(not(unix))]
        let result = {
            use std::os::windows::fs::FileExt;
            self.file.seek_read(buf, off as u64)
        };
        match result {
            // Go's os.File.ReadAt: a short read is EOF, a full one no error.
            Ok(n) if n < buf.len() => (n, Some(vod::error::EOF.clone())),
            Ok(n) => (n, None),
            Err(error) => (0, Some(Error::from_io(&error))),
        }
    }

    fn close(&self) -> vod::error::Result<()> {
        Ok(())
    }

    fn size(&self) -> i64 {
        self.size
    }

    fn mod_time(&self) -> Time {
        self.mod_time
    }

    fn version(&self) -> String {
        format!("{}-{}", self.size, self.mod_time.unix_nano())
    }
}

fn engine_over(source: Arc<dyn Source>, options: Options) -> Engine {
    new(Options {
        source: Some(source),
        close_timeout: Duration::from_secs(1),
        ..options
    })
    .expect("vod engine")
}

/// serveLocal sends one request through the handler and returns the response.
/// Go cancels the request context when the handler returns; the Rust handler
/// takes no context, so there is nothing to release.
fn serve_local(engine: &Engine, target: &str) -> Response {
    engine.handler().handle(&Request {
        method: "GET".into(),
        path: target.into(),
        ..Default::default()
    })
}

fn status(engine: &Engine, target: &str) -> u16 {
    serve_local(engine, target).status
}

/// Go's `newEngine` cleanup: Close must succeed, and the one tolerated error is
/// ErrCloseTimeout (a lease outlived the timeout and was force-closed).
fn close_engine(engine: &Engine) {
    match engine.close() {
        Ok(()) => {}
        Err(error) if error.is(&ERR_CLOSE_TIMEOUT) => {}
        Err(error) => panic!("Close: {error}"),
    }
}

// ---------------------------------------------------------------------------
// TestHeadersFromWire (out-of-module embedding: the public header contract)
// ---------------------------------------------------------------------------

/// An out-of-module consumer builds `Request::headers` from the `(name, value)`
/// lines its own HTTP front end parsed. Collecting must keep every value in
/// wire order so `get` (Go's `Header.Get`) returns the *first* one: Go's
/// `Header.Add` semantics, not `Header.Set`. Collecting with set semantics made
/// the last `Authorization` win, which flips an accept to a reject.
#[test]
fn headers_from_wire_for_embedding() {
    let wire: &[(&str, &[u8])] = &[
        ("Authorization", b"Bearer first"),
        ("Range", b"bytes=0-0"),
        ("authorization", b"Bearer second"),
        ("X-Raw", b"caf\xff.mp4"),
    ];
    let headers: vod::api::Headers = wire.iter().map(|(name, value)| (*name, *value)).collect();
    assert_eq!(headers.get("authorization"), Some(&b"Bearer first"[..]));
    let all: Vec<&[u8]> = headers.get_all("AUTHORIZATION").collect();
    assert_eq!(all, vec![&b"Bearer first"[..], &b"Bearer second"[..]]);
    assert_eq!(headers.get("range"), Some(&b"bytes=0-0"[..]));
    // obs-text survives: an Authorizer compares bytes, not text.
    assert_eq!(headers.get("x-raw"), Some(&b"caf\xff.mp4"[..]));
    assert_eq!(headers.get_str("x-raw"), None);

    // `insert` is still `Header.Set` when a caller means to replace.
    let mut headers = headers;
    headers.insert("authorization", "Bearer third");
    assert_eq!(headers.get("authorization"), Some(&b"Bearer third"[..]));
    assert_eq!(headers.get_all("authorization").count(), 1);

    // The handler's view after net/http's `readRequest`: `Host` and
    // `Transfer-Encoding` are gone, and a chunked request also loses
    // `Content-Length`/`Trailer`.
    let wire: &[(&[u8], &[u8])] = &[
        (b"Host", b"example.test"),
        (b"Authorization", b"Bearer s3cret"),
        (b"Transfer-Encoding", b"chunked"),
        (b"Content-Length", b"5"),
        (b"Trailer", b"X-T"),
        (b"X-Keep", b"v"),
    ];
    let headers = vod::api::Headers::from_wire(false, wire.iter().copied()).unwrap();
    assert!(!headers.contains_key("host"));
    assert!(!headers.contains_key("transfer-encoding"));
    assert!(!headers.contains_key("content-length"));
    assert!(!headers.contains_key("trailer"));
    assert_eq!(headers.get("authorization"), Some(&b"Bearer s3cret"[..]));
    assert_eq!(headers.get("x-keep"), Some(&b"v"[..]));

    // A smuggling shape is an error, not a map: net/http's `fixLength`
    // refuses disagreeing duplicates with a plain 400 before any handler, so
    // an out-of-module front end cannot build a request Go would not have
    // produced.
    let smuggle: &[(&[u8], &[u8])] = &[(b"Content-Length", b"5"), (b"Content-Length", b"6")];
    let error = vod::api::Headers::from_wire(false, smuggle.iter().copied()).unwrap_err();
    assert_eq!(error.status(), 400);
    assert_eq!(
        error,
        vod::api::WireError::MultipleContentLengths {
            values: vec![b"5".to_vec(), b"6".to_vec()],
        }
    );

    // A request built this way reaches the handler's Authorizer unchanged.
    let request = Request {
        method: "GET".into(),
        path: "/hls/a.mp4/master.m3u8".into(),
        query: Vec::new(),
        headers,
        ..Default::default()
    };
    assert_eq!(
        request.headers.get("authorization"),
        Some(&b"Bearer s3cret"[..])
    );
}

// ---------------------------------------------------------------------------
// Request completion: the hook fires after the transport's write
// ---------------------------------------------------------------------------

/// A media server embeds vod behind its own HTTP front end, so it needs the
/// hook to report what the transport actually did, once, after the write. Go
/// fires `OnRequest` from `ServeHTTP` after `writeResponse`; the port splits
/// that into `Handler::serve` (response + completion) and
/// `RequestCompletion::complete[_with]`. This is the contract moss uses:
///
/// * nothing fires before the write result;
/// * a whole write reports the body bytes, HEAD reports 0;
/// * a partial write reports the partial count and the write error;
/// * an error page keeps its status, intended bytes and typed error whatever
///   the transport did (Go discards `http.Error`'s write result);
/// * dropping the completion counts as a cancelled request (status 0) instead
///   of inventing a success, and still fires exactly once.
#[test]
fn request_completion_for_embedding() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping request_completion_for_embedding: corpus not built");
        return;
    };
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = events.clone();
    let engine = engine_over(
        Arc::new(CorpusSource { root }),
        Options {
            hooks: Hooks {
                on_request: Some(Arc::new(move |event: &vod::api::RequestEvent| {
                    sink.lock().unwrap().push(event.clone())
                })),
                ..Default::default()
            },
            logger: Some(vod::transcode::log::Logger::discard()),
            ..Default::default()
        },
    );
    let handler = engine.handler();
    let get = |method: &str, path: &str| Request {
        method: method.into(),
        path: path.into(),
        ..Default::default()
    };

    let (response, completion) = handler.serve(&get("GET", "/hls/avc_aac.mp4/master.m3u8"));
    assert_eq!(response.status, 200);
    assert!(
        events.lock().unwrap().is_empty(),
        "the hook fired before the transport reported a write"
    );
    completion.expect("completion").complete();
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1, "exactly one event per request");
        let event = &events[0];
        assert_eq!(
            (event.status, event.bytes, event.err.is_none()),
            (200, response.body.len() as i64, true)
        );
        assert_eq!(
            (event.id.as_bytes(), event.kind.as_str()),
            (&b"avc_aac.mp4"[..], "master")
        );
    }

    let (response, completion) = handler.serve(&get("HEAD", "/hls/avc_aac.mp4/master.m3u8"));
    assert!(response.body.is_empty());
    completion.expect("completion").complete();
    let event = events.lock().unwrap().last().cloned().unwrap();
    assert_eq!((event.status, event.bytes), (200, 0), "HEAD writes no body");

    let mut request = get("GET", "/hls/avc_aac.mp4/seg-1-v1-a1.ts");
    request.headers.insert("range", "bytes=0-99");
    let (response, completion) = handler.serve(&request);
    assert_eq!((response.status, response.body.len()), (206, 100));
    completion
        .expect("completion")
        .complete_with(vod::api::WriteOutcome::failed(
            9,
            Error::new("write: broken pipe"),
        ));
    let event = events.lock().unwrap().last().cloned().unwrap();
    assert_eq!((event.status, event.bytes), (206, 9));
    assert_eq!(
        event.err.as_ref().map(Error::message),
        Some("write: broken pipe")
    );

    let (response, completion) = handler.serve(&get("GET", "/hls/nope.mp4/master.m3u8"));
    assert_eq!(response.status, 404);
    let intended = response.body.len() as i64;
    completion
        .expect("completion")
        .complete_with(vod::api::WriteOutcome::failed(
            0,
            Error::new("write: broken pipe"),
        ));
    let event = events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (event.status, event.bytes),
        (404, intended),
        "an error page keeps Go's fields"
    );
    let error = event.err.as_ref().expect("typed error");
    assert!(error.is(&ERR_NOT_FOUND), "{error}");

    let (_response, completion) = handler.serve(&get("GET", "/hls/avc_aac.mp4/master.m3u8"));
    drop(completion);
    let event = events.lock().unwrap().last().cloned().unwrap();
    assert_eq!((event.status, event.bytes), (0, 0));
    let error = event.err.as_ref().expect("aborted error");
    assert!(error.is(&vod::api::ERR_COMPLETION_DROPPED), "{error}");
    assert_eq!(events.lock().unwrap().len(), 5);
    close_engine(&engine);
}

/// The completion is owned by the transport until the write result is known —
/// in the binary it lives in `LoggedBody`, in moss it would live in the
/// response body — so it must move between threads. It is deliberately not
/// `Clone`: exactly one completion exists per served request.
#[test]
fn request_completion_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<RequestCompletion>();
    assert_send::<vod::api::WriteOutcome>();
}

/// The completion drives the hook on whatever thread the transport settles the
/// write on. A hook panic must be recovered there (Go recovers hook panics too)
/// and must not swallow the request line or unwind into the transport.
#[test]
fn panicking_request_hook_is_recovered_after_the_write() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping panicking_request_hook_is_recovered_after_the_write: corpus not built");
        return;
    };
    let lines = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let sink = lines.clone();
    let logger = vod::transcode::log::Logger::new(Arc::new(move |level: &str, message: &str| {
        sink.lock()
            .unwrap()
            .push((level.to_string(), message.to_string()));
    }));
    let engine = engine_over(
        Arc::new(CorpusSource { root }),
        Options {
            hooks: Hooks {
                on_request: Some(Arc::new(|_| panic!("boom"))),
                ..Default::default()
            },
            logger: Some(logger),
            ..Default::default()
        },
    );
    let handler = engine.handler();
    let request = Request {
        method: "GET".into(),
        path: "/hls/avc_aac.mp4/master.m3u8".into(),
        ..Default::default()
    };
    let (response, completion) = handler.serve(&request);
    assert_eq!(response.status, 200);
    completion.expect("completion").complete();
    let lines = lines.lock().unwrap();
    assert!(
        lines
            .iter()
            .any(|(level, message)| level == "WARN" && message.contains("OnRequest hook panic")),
        "the recovered panic is logged: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|(_, message)| message.contains("vod: request") && message.contains("status=200")),
        "the request line still goes out: {lines:?}"
    );
    drop(lines);
    close_engine(&engine);
}

// ---------------------------------------------------------------------------
// TestProbePublicAPI
// ---------------------------------------------------------------------------
#[test]
fn probe_public_api() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping probe_public_api: corpus not built");
        return;
    };
    let engine = engine_over(Arc::new(CorpusSource { root }), Options::default());
    let ctx = Context::background();

    let info = engine.probe(&ctx, "avc_aac_2audio.mp4").expect("Probe MP4");
    assert_eq!(info.container, "mp4", "MP4 container");
    let audio = info
        .tracks
        .iter()
        .filter(|track| track.track_type == TRACK_AUDIO)
        .count();
    assert_eq!(audio, 2, "MP4 audio tracks");

    let mkv = engine.probe(&ctx, "avc_aac.mkv").expect("Probe MKV");
    assert_eq!(mkv.container, "matroska", "MKV container");
    assert_eq!(mkv.tracks.len(), 2, "MKV tracks");

    let error = engine.probe(&ctx, "nope.mp4").expect_err("missing Probe");
    assert!(
        error.is(&ERR_NOT_FOUND),
        "missing Probe error = {error}, want ErrNotFound"
    );
    close_engine(&engine);
}

// ---------------------------------------------------------------------------
// TestTargetsAndLocations
// ---------------------------------------------------------------------------

fn target(protocol: &str, packager: &str, video: i64, audio: i64, only: bool) -> Target {
    Target {
        protocol: protocol.into(),
        packager: packager.into(),
        video,
        audio,
        only_selected: only,
        ..Default::default()
    }
}

/// Walks every supported (protocol, packager) pair on a file each one can
/// serve, asking CanServe and building the manifest path with Location.
#[test]
fn targets_and_locations() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping targets_and_locations: corpus not built");
        return;
    };
    let engine = engine_over(Arc::new(CorpusSource { root }), Options::default());
    let ctx = Context::background();
    let avc = engine.probe(&ctx, "avc_aac_2audio.mp4").expect("Probe avc");
    let vp9 = engine.probe(&ctx, "vp9_opus.mkv").expect("Probe vp9");

    let cases: [(&MediaInfo, Target); 4] = [
        (&avc, target(PROTOCOL_HLS, PACKAGER_MPEGTS, 1, 1, true)),
        (&avc, target(PROTOCOL_HLS, PACKAGER_FMP4, 1, 1, true)),
        (&avc, target(PROTOCOL_DASH, PACKAGER_FMP4, 0, 2, false)),
        (&vp9, target(PROTOCOL_DASH, PACKAGER_WEBM, 0, 0, false)),
    ];
    for (info, target) in cases {
        let label = format!("{}+{}", target.protocol, target.packager);
        let verdict = engine
            .can_serve(info, &target)
            .unwrap_or_else(|error| panic!("CanServe {label}: {error}"));
        assert!(verdict.ok, "{label}: verdict {verdict:?}, want OK");
        assert_eq!(verdict.mode, MODE_REMUX, "{label}: mode");
        let location = engine
            .location(&info.id, &target)
            .unwrap_or_else(|error| panic!("Location {label}: {error}"));
        assert!(!location.is_empty(), "{label}: empty Location");
        assert!(
            !location.starts_with('/'),
            "{label}: Location {location:?} must be relative"
        );
        assert_eq!(
            status(&engine, &format!("/{location}")),
            200,
            "{label}: GET /{location}"
        );
    }
    close_engine(&engine);
}

// ---------------------------------------------------------------------------
// TestOpenURLSource
// ---------------------------------------------------------------------------

/// A small HTTP/1.1 server for one file with Range support: the subset of
/// `http.ServeContent` that `open_url` needs. It answers one request per
/// connection (`Connection: close`), like a presigned object store would.
struct FileServer {
    url: String,
    shutdown: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
}

impl FileServer {
    fn new(name: &str, data: Vec<u8>) -> FileServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let flag = shutdown.clone();
        let counter = requests.clone();
        let data = Arc::new(data);
        let path = format!("/{name}");
        std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // On macOS/BSD an accepted socket inherits the
                        // listener's O_NONBLOCK (Linux never does), and
                        // `serve_one` is written for blocking reads and writes:
                        // a non-blocking head read loses the request whenever it
                        // has not landed yet (EAGAIN), and a non-blocking body
                        // write truncates the response. Put the stream back in
                        // blocking mode before serving it.
                        stream.set_nonblocking(false).expect("blocking stream");
                        let data = data.clone();
                        let counter = counter.clone();
                        let path = path.clone();
                        std::thread::spawn(move || serve_one(stream, &path, &data, &counter));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    // A connection reset before accept (ECONNABORTED) or a
                    // signal (EINTR) is transient: Go's http.Server retries
                    // these instead of shutting the listener down, and so does
                    // the engine's loopback server. Breaking here would kill
                    // every later request on this server.
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted
                        ) =>
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        });
        FileServer {
            url: format!("http://{addr}/{name}"),
            shutdown,
            requests,
        }
    }
}

impl Drop for FileServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

fn serve_one(mut stream: TcpStream, path: &str, data: &[u8], counter: &AtomicUsize) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    // Only this test's own client counts. The listener is a loopback port, so a
    // local tool probing it with `GET /` (see `vod::test_support::prober`) also
    // reaches `serve_one`; that connection is foreign and must not stand in for
    // the ranged request the assertion below looks for. The URL source runs in
    // this process, so its sockets are in our own descriptor table.
    let own = stream
        .peer_addr()
        .map(|peer| vod::test_support::peer_is_own(&peer))
        .unwrap_or(false);
    let mut head = Vec::new();
    let mut chunk = [0u8; 4096];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => head.extend_from_slice(&chunk[..n]),
            Err(_) => return,
        }
    }
    if own {
        counter.fetch_add(1, Ordering::SeqCst);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut fields = request_line.split(' ');
    let _method = fields.next().unwrap_or_default();
    let target = fields.next().unwrap_or_default();
    let target_path = target.split('?').next().unwrap_or_default();
    let mut range = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.eq_ignore_ascii_case("range") {
            continue;
        }
        let Some(spec) = value.trim().strip_prefix("bytes=") else {
            continue;
        };
        let Some((start, end)) = spec.split_once('-') else {
            continue;
        };
        let start: usize = start.trim().parse().unwrap_or(0);
        let end: usize = end.trim().parse().unwrap_or(data.len().saturating_sub(1));
        range = Some((start, end));
    }
    if target_path != path {
        let _ = write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return;
    }
    let last_modified = "Sun, 06 Nov 1994 08:49:37 GMT";
    match range {
        Some((start, end)) if start < data.len() && start <= end => {
            let end = end.min(data.len() - 1);
            let body = &data[start..=end];
            let _ = write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\n\
                 Content-Length: {}\r\nLast-Modified: {last_modified}\r\n\
                 Content-Type: video/mp4\r\nConnection: close\r\n\r\n",
                data.len(),
                body.len()
            );
            let _ = stream.write_all(body);
        }
        _ => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nLast-Modified: {last_modified}\r\n\
                 Content-Type: video/mp4\r\nConnection: close\r\n\r\n",
                data.len()
            );
            let _ = stream.write_all(data);
        }
    }
    let _ = stream.flush();
}

struct UrlSource {
    url: String,
}

impl Source for UrlSource {
    fn open(&self, ctx: &Context, _id: &Id) -> vod::error::Result<Box<dyn File>> {
        open_url(ctx, &self.url)
    }
}

/// Proves OpenURL from outside the crate, both as a File and behind a custom
/// Source.
#[test]
fn open_url_source() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping open_url_source: corpus not built");
        return;
    };
    let data = std::fs::read(root.join("avc_aac.mp4")).expect("read corpus file");
    let server = FileServer::new("media.mp4", data.clone());
    let media_url = format!("{}?X-Amz-Signature=SECRET", server.url);
    let ctx = Context::background();

    let file = open_url(&ctx, &media_url).expect("OpenURL");
    assert_eq!(file.size(), data.len() as i64, "Size");
    assert!(!file.version().is_empty(), "Version is empty");
    file.close().expect("Close");

    let engine = engine_over(
        Arc::new(UrlSource {
            url: media_url.clone(),
        }),
        Options::default(),
    );
    assert_eq!(
        status(&engine, "/hls/media.mp4/master.m3u8"),
        200,
        "OpenURL-backed Source"
    );
    close_engine(&engine);
    assert!(
        server.requests.load(Ordering::SeqCst) >= 2,
        "the URL source made no ranged requests"
    );

    let error = match open_url(&ctx, "http://127.0.0.1:1/x?token=SECRET") {
        Ok(_) => panic!("OpenURL to a dead server succeeded"),
        Err(error) => error,
    };
    assert!(
        !error.to_string().contains("SECRET"),
        "OpenURL error leaked the URL: {error}"
    );
}

// ---------------------------------------------------------------------------
// TestInvalidateAfterReplace
// ---------------------------------------------------------------------------

/// Proves the public invalidate path observes a replaced file without
/// restarting the engine.
#[test]
fn invalidate_after_replace() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping invalidate_after_replace: corpus not built");
        return;
    };
    let work = tempfile::tempdir().expect("tempdir");
    let item = work.path().join("item.mp4");
    std::fs::copy(root.join("avc_aac.mp4"), &item).expect("copy avc_aac");

    let loads = Arc::new(AtomicUsize::new(0));
    let sink = loads.clone();
    let engine = engine_over(
        Arc::new(CorpusSource {
            root: work.path().to_path_buf(),
        }),
        Options {
            hooks: Hooks {
                on_load: Some(Arc::new(move |_: &LoadEvent| {
                    sink.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
            ..Default::default()
        },
    );

    let before = serve_local(&engine, "/hls/item.mp4/master.m3u8");
    assert_eq!(before.status, 200, "before");

    std::fs::copy(root.join("hevc_aac.mp4"), &item).expect("replace with hevc_aac");
    engine.invalidate("item.mp4");

    let after = serve_local(&engine, "/hls/item.mp4/master.m3u8");
    assert_eq!(after.status, 200, "after");
    assert_ne!(
        before.body, after.body,
        "master body did not change after replacing the file and Invalidate"
    );
    assert!(
        loads.load(Ordering::SeqCst) >= 2,
        "load events = {}, want at least 2 (before and after Invalidate)",
        loads.load(Ordering::SeqCst)
    );
    close_engine(&engine);
}

// ---------------------------------------------------------------------------
// TestIndexDBFromConsumer
// ---------------------------------------------------------------------------

/// Proves `Options.IndexDB` works from another crate: the caller opens the
/// database with its own driver, vod owns only the table.
#[test]
fn index_db_from_consumer() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping index_db_from_consumer: corpus not built");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let database = Arc::new(
        Database::sqlite(dir.path().join("index.db")).expect("open sqlite index database"),
    );

    let new_indexed = || {
        let (sender, receiver) = mpsc::channel::<LoadEvent>();
        let engine = engine_over(
            Arc::new(CorpusSource { root: root.clone() }),
            Options {
                index_db: Some(database.clone()),
                index_dialect: IndexDialect::Sqlite,
                hooks: Hooks {
                    on_load: Some(Arc::new(move |event: &LoadEvent| {
                        // The engine fires the hook on its own thread; a
                        // closed receiver just drops the event.
                        let _ = sender.send(event.clone());
                    })),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        (engine, receiver)
    };
    let wait_load = |receiver: &mpsc::Receiver<LoadEvent>| {
        receiver
            .recv_timeout(Duration::from_secs(15))
            .expect("no load event")
    };

    let (cold, cold_loads) = new_indexed();
    assert_eq!(status(&cold, "/hls/avc_aac.mkv/master.m3u8"), 200, "cold");
    let event = wait_load(&cold_loads);
    assert_eq!(event.source, "parse", "cold load source");
    assert!(event.index_saved, "cold load must save the index");

    let (warm, warm_loads) = new_indexed();
    assert_eq!(status(&warm, "/hls/avc_aac.mkv/master.m3u8"), 200, "warm");
    let event = wait_load(&warm_loads);
    assert_eq!(event.source, "index", "warm load source");

    close_engine(&warm);
    close_engine(&cold);
}

// ---------------------------------------------------------------------------
// Byte oracles: the public output against recordings from the Go build.
// ---------------------------------------------------------------------------

/// The public API must produce the bytes Go produced for the same requests.
/// The recordings are plain files captured from the Go implementation (see
/// `tests/capture_goldens.sh` and `testdata/snapshots/index.json`), so this is
/// an oracle independent of this crate's own writers.
#[test]
fn public_output_matches_go_recordings() {
    let Some(root) = corpus_dir() else {
        eprintln!("skipping public_output_matches_go_recordings: corpus not built");
        return;
    };
    // The Go server ignores MP4 edit lists; so must the engine compared with it.
    let engine = engine_over(
        Arc::new(CorpusSource { root }),
        Options {
            ignore_edit_list: true,
            ..Options::default()
        },
    );
    let ctx = Context::background();

    // Probe JSON: byte-for-byte the golden Go wrote with encoding/json. The
    // version is the File's (size, mtime) fingerprint, which a golden must not
    // depend on, so it is normalised exactly as api::probe_tests does.
    let mut info = engine
        .probe(&ctx, "avc_aac_2audio.mp4")
        .expect("Probe avc_aac_2audio");
    info.version = "normalised".into();
    let mut got = json::to_string_pretty(&info).expect("encode MediaInfo");
    got.push('\n');
    let golden = include_str!("../testdata/probe/avc_aac_2audio.mp4.json");
    assert_eq!(got, golden, "MediaInfo JSON differs from the Go recording");

    // Handler bodies: the manifests Go served for the same URLs.
    let recordings: [(&str, &[u8]); 3] = [
        (
            "/hls/avc_aac_2audio.mp4/master.m3u8",
            include_bytes!("../testdata/snapshots/bodies/hls/avc_aac_2audio.mp4/master.m3u8"),
        ),
        (
            "/dash/avc_aac_2audio.mp4/manifest.mpd",
            include_bytes!("../testdata/snapshots/bodies/dash/avc_aac_2audio.mp4/manifest.mpd"),
        ),
        (
            "/hlsfmp4/avc_aac_2audio.mp4/master.m3u8",
            include_bytes!("../testdata/snapshots/bodies/hlsfmp4/avc_aac_2audio.mp4/master.m3u8"),
        ),
    ];
    for (path, want) in recordings {
        let response = serve_local(&engine, path);
        assert_eq!(response.status, 200, "{path}: status");
        assert_eq!(
            response.body, want,
            "{path}: body differs from the Go recording"
        );
    }

    close_engine(&engine);
}
