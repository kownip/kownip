//! The request line after the write, over real sockets, against Go.
//!
//! Go's `ServeHTTP` fires `OnRequest` and writes the one `vod: request` line
//! after `writeResponse`, so both report the status that went out, the body
//! bytes the transport accepted and a failed write as Warn. The binary's
//! completion path does the same, and this test drives both servers with raw
//! sockets and compares the lines they write for the same exchanges:
//!
//! * a whole GET body (Debug, the body's length in bytes),
//! * a HEAD (Debug, 0 bytes),
//! * a 404 (Info, the error page's length, the typed error),
//! * a GET and a HEAD of a route the parser rejects (Info, status 400, **0
//!   bytes**: Go's parse-failure path calls `logRequest` with an event whose
//!   `Bytes` it never fills in, unlike `emit`'s error pages),
//! * a client that resets the connection while the body is on the wire
//!   (exactly one line, status 200; Go reports the write error as Warn, the
//!   port cannot see a partial count and reports 0 bytes).
//!
//! The Go side is `go build ./cmd/vod` from this checkout. The test skips when
//! the corpus, the Go toolchain or the Go sources are not available.
//!
//! Every count is taken over the test's *own* requests (method, item id, kind;
//! the parser's refusals by the path in their error), never over the server's
//! total: a local tool probing the new port sends `GET /` and makes the server
//! write a line of its own (`vod_test_support::requestlog`).
//! `VOD_TEST_FOREIGN_PROBER=1` injects that traffic.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use vod_test_support::requestlog::{RequestLog, RequestRow};

const MASTER: &str = "/hls/avc_aac.mp4/master.m3u8";
/// A ~4.8 MB segment: larger than the loopback socket buffers, so a client
/// that stops reading after the head makes the body write fail.
const SEGMENT: &str = "/hls/avc_aac_pgs.mkv/seg-1-v1-a1.ts";
const MISSING: &str = "/hls/nope.mp4/master.m3u8";
/// A path no descriptor matches: `ParseRoute` fails before an item ID exists,
/// and Go's `ServeHTTP` then calls `logRequest` with a zero `RequestEvent`.
const UNPARSEABLE: &str = "/nope";
/// How many times the reset exchange is tried: one of them must fail its body
/// write on any machine whose socket buffers are smaller than the segment.
const RESET_ATTEMPTS: usize = 4;

/// The item ids the exchanges ask for; the log line names them and nothing else.
const MASTER_ITEM: &str = "avc_aac.mp4";
const MISSING_ITEM: &str = "nope.mp4";
const SEGMENT_ITEM: &str = "avc_aac_pgs.mkv";

/// The hidden prober test in this binary; each server port below is probed by a
/// child re-executed with this filter (see `vod_test_support::prober`).
const PROBER_CHILD_TEST: &str = "foreign_prober_child";

#[test]
fn foreign_prober_child() {
    vod_test_support::prober::foreign_prober_child();
}

fn corpus_dir() -> Option<PathBuf> {
    let candidates = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .into_iter()
        .chain(Some(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/files"),
        ));
    candidates
        .into_iter()
        .find(|dir| dir.join("avc_aac.mp4").is_file())
}

fn module_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    (root.join("go.mod").is_file() && root.join("cmd/vod/main.go").is_file())
        .then(|| root.to_path_buf())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Server {
    child: Child,
    port: u16,
    /// Everything the server wrote to stderr, appended by a reader thread.
    log: std::sync::Arc<std::sync::Mutex<String>>,
    /// Ends at EOF, which the kill below produces.
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start(binary: &Path, root: &Path) -> Server {
        let port = free_port();
        let mut child = Command::new(binary)
            .args([
                "-root",
                root.to_str().unwrap(),
                "-listen",
                &format!("127.0.0.1:{port}"),
                "-log-level",
                "debug",
            ])
            .env("TZ", "UTC")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
        let log = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let reader = {
            let mut stderr = child.stderr.take().unwrap();
            let log = log.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => log
                            .lock()
                            .unwrap()
                            .push_str(&String::from_utf8_lossy(&chunk[..n])),
                    }
                }
            })
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "server did not listen on {port}");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Probe this server with what a local tool sends to a newly opened
        // port, so the counts below have to attribute.
        vod_test_support::ensure_foreign_prober(PROBER_CHILD_TEST);
        vod_test_support::probe_port(port);
        Server {
            child,
            port,
            log,
            reader: Some(reader),
        }
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    /// Wait until every one of this test's exchanges has its line.
    ///
    /// The last exchange in `exchanges` resets its connection while the body is
    /// on the wire; its line is written when the server notices the failed
    /// write, which a busy machine can put a long way after the client closed.
    /// Poll for this test's own rows instead of sleeping once and hoping -- and
    /// never for a total, which a foreign probe could satisfy on its own.
    fn wait_for_request_lines(&self, timeout: Duration) {
        vod_test_support::wait_until("this test's request lines", timeout, || {
            let log = self.log();
            // Only complete lines count: a line the reader caught mid-write is
            // not a row yet, and the row parser drops it.
            if !log.ends_with('\n') {
                return false;
            }
            let parsed = RequestLog::parse(&log);
            let own = own_rows(&parsed);
            own.whole.len() == 1
                && own.head.len() == 1
                && own.missing.len() == 1
                && own.unparseable.len() == 1
                && own.unparseable_head.len() == 1
                && own.resets.len() == RESET_ATTEMPTS
        });
    }

    /// One request read to close; returns the response head and body length.
    fn get(&self, method: &str, path: &str) -> (String, usize) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|at| at + 4)
            .unwrap_or(response.len());
        (
            String::from_utf8_lossy(&response[..end]).into_owned(),
            response.len() - end,
        )
    }

    /// Send a request, read the head, then close the connection so the rest
    /// of the body is written to a socket nobody reads: a closed peer answers
    /// further data with a reset, so the body write fails on the server side
    /// (or the body fit in the socket buffers, which the assertions allow).
    fn reset_while_writing(&self, path: &str) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut head = Vec::new();
        let mut chunk = [0u8; 1024];
        while !head.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => head.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        drop(stream);
    }

    fn stop(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Closing the pipe ends the reader at EOF; join before reading so every
        // line written before the kill is in.
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        self.log()
    }
}

/// This test's own rows, one group per exchange.
///
/// Every exchange asks for a known item (or, for a route the parser rejects, a
/// known path), so no count here is a total: the `GET /` a local tool probes the
/// new port with carries an empty item id and an error naming `/`.
#[derive(Debug, Default)]
struct OwnRows<'a> {
    whole: Vec<&'a RequestRow>,
    head: Vec<&'a RequestRow>,
    missing: Vec<&'a RequestRow>,
    unparseable: Vec<&'a RequestRow>,
    unparseable_head: Vec<&'a RequestRow>,
    resets: Vec<&'a RequestRow>,
}

fn own_rows(log: &RequestLog) -> OwnRows<'_> {
    OwnRows {
        whole: log.for_request("GET", MASTER_ITEM, "master"),
        head: log.for_request("HEAD", MASTER_ITEM, "master"),
        missing: log.for_request("GET", MISSING_ITEM, "master"),
        unparseable: log.for_route_error("GET", UNPARSEABLE),
        unparseable_head: log.for_route_error("HEAD", UNPARSEABLE),
        resets: log.for_request("GET", SEGMENT_ITEM, "segment"),
    }
}

fn content_length(head: &str) -> i64 {
    head.lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(-1)
}

/// The exchanges, in order, against one server. The first five produce one
/// request line each; the reset exchanges follow.
fn exchanges(server: &Server) -> Vec<(String, usize)> {
    let whole = server.get("GET", MASTER);
    let head = server.get("HEAD", MASTER);
    let missing = server.get("GET", MISSING);
    let unparseable = server.get("GET", UNPARSEABLE);
    let unparseable_head = server.get("HEAD", UNPARSEABLE);
    for _ in 0..RESET_ATTEMPTS {
        server.reset_while_writing(SEGMENT);
    }
    vec![whole, head, missing, unparseable, unparseable_head]
}

/// Rows for the parser's own error: Go reports the status and the typed error
/// but leaves `Bytes` at 0, because this path calls `logRequest` directly
/// instead of building an event through `emit` (`server.go:157-171`).
fn check_parse_failure_rows(rows: &[&RequestRow], label: &str) {
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.level, "INFO", "{label} row {index}: {row:?}");
        assert!(
            (400..500).contains(&row.status),
            "{label} row {index}: the route error's status: {row:?}"
        );
        assert_eq!(
            row.bytes, 0,
            "{label} row {index}: a parse failure reports no bytes: {row:?}"
        );
        assert!(
            row.err.is_some(),
            "{label} row {index}: the parse error is reported: {row:?}"
        );
    }
}

/// The reset rows: exactly one line per attempt, status 200, and either a
/// recorded failed write (Warn, no byte count) or a body that fit the socket
/// buffers (Debug, the whole body).
fn check_reset_rows(rows: &[&RequestRow], label: &str, zero_bytes: bool) -> bool {
    assert_eq!(
        rows.len(),
        RESET_ATTEMPTS,
        "{label}: one line per reset request: {rows:?}"
    );
    let mut warned = false;
    for row in rows {
        assert_eq!(row.status, 200, "{label}: {row:?}");
        match row.level.as_str() {
            "WARN" => {
                assert!(
                    row.err.is_some(),
                    "{label}: a Warn line carries the error: {row:?}"
                );
                if zero_bytes {
                    assert_eq!(row.bytes, 0, "{label}: hyper reports no count: {row:?}");
                } else {
                    assert!(row.bytes >= 0, "{label}: {row:?}");
                }
                warned = true;
            }
            "DEBUG" => {
                assert!(row.err.is_none(), "{label}: {row:?}");
                assert!(
                    row.bytes > 0,
                    "{label}: a whole write reports bytes: {row:?}"
                );
            }
            other => panic!("{label}: unexpected level {other}: {row:?}"),
        }
    }
    warned
}

fn build_go_oracle(root: &Path, dir: &Path) -> PathBuf {
    let binary = dir.join("vod-go");
    let output = Command::new("go")
        .args(["build", "-o"])
        .arg(&binary)
        .arg("./cmd/vod")
        .current_dir(root)
        .output()
        .expect("run go build");
    assert!(
        output.status.success(),
        "go build ./cmd/vod failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    binary
}

#[test]
fn request_lines_match_go_after_the_write() {
    // Two server binaries and (when available) the Go oracle build.
    let _slot = vod_test_support::child_slot();
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping request_lines_match_go_after_the_write: corpus not built");
        return;
    };
    let rust_binary = Path::new(env!("CARGO_BIN_EXE_vod"));

    let server = Server::start(rust_binary, &corpus);
    let responses = exchanges(&server);
    server.wait_for_request_lines(Duration::from_secs(30));
    let rust_log = RequestLog::parse(&server.stop());
    let rust = own_rows(&rust_log);

    // The hook fires exactly once per served request: one line per exchange,
    // including the reset ones.
    assert_eq!(
        rust.whole.len(),
        1,
        "the whole-GET exchange writes exactly one line: {rust_log:?}"
    );
    assert_eq!(
        rust.head.len(),
        1,
        "the HEAD exchange writes exactly one line: {rust_log:?}"
    );
    assert_eq!(
        rust.missing.len(),
        1,
        "the 404 exchange writes exactly one line: {rust_log:?}"
    );
    assert_eq!(
        rust.unparseable.len(),
        1,
        "the rejected GET writes exactly one line: {rust_log:?}"
    );
    assert_eq!(
        rust.unparseable_head.len(),
        1,
        "the rejected HEAD writes exactly one line: {rust_log:?}"
    );

    let whole = rust.whole[0];
    assert_eq!(whole.level, "DEBUG", "{whole:?}");
    assert_eq!(whole.status, 200);
    assert_eq!(
        whole.bytes,
        content_length(&responses[0].0),
        "a whole write reports the body length"
    );
    assert!(whole.err.is_none());

    let head = rust.head[0];
    assert_eq!(head.level, "DEBUG", "{head:?}");
    assert_eq!((head.status, head.bytes), (200, 0));
    assert!(head.err.is_none(), "HEAD has no write result");

    let missing = rust.missing[0];
    assert_eq!(missing.level, "INFO", "{missing:?}");
    assert_eq!(missing.status, 404);
    assert_eq!(
        missing.bytes,
        content_length(&responses[2].0),
        "an error page reports the bytes it built"
    );
    assert!(missing.err.is_some(), "a 404 carries its typed error");

    check_parse_failure_rows(&rust.unparseable, "rust");
    check_parse_failure_rows(&rust.unparseable_head, "rust");

    // The reset requests: exactly one line each, status 200, and at least one
    // real failed write (Go's Warn) on this machine.
    assert!(
        check_reset_rows(&rust.resets, "rust", true),
        "no reset attempt failed its write; the Warn path was not exercised: {:?}",
        rust.resets
    );

    // The Go oracle, when this checkout can build it.
    let Some(root) = module_root() else {
        eprintln!("Go sources are not here; the Go half of the comparison was skipped");
        return;
    };
    if Command::new("go")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| !status.success())
        .unwrap_or(true)
    {
        eprintln!("no Go toolchain; the Go half of the comparison was skipped");
        return;
    }
    let work = tempfile::tempdir().expect("tempdir");
    let go_binary = build_go_oracle(&root, work.path());
    let go_server = Server::start(&go_binary, &corpus);
    let go_responses = exchanges(&go_server);
    go_server.wait_for_request_lines(Duration::from_secs(30));
    let go_log = RequestLog::parse(&go_server.stop());
    let go = own_rows(&go_log);
    // Go must also write exactly one line per request.
    assert_eq!(go.whole.len(), 1, "Go, the whole GET: {go_log:?}");
    assert_eq!(go.head.len(), 1, "Go, the HEAD: {go_log:?}");
    assert_eq!(go.missing.len(), 1, "Go, the 404: {go_log:?}");
    assert_eq!(go.unparseable.len(), 1, "Go, the rejected GET: {go_log:?}");
    assert_eq!(
        go.unparseable_head.len(),
        1,
        "Go, the rejected HEAD: {go_log:?}"
    );
    let pairs = [
        (rust.whole[0], go.whole[0], 0usize),
        (rust.head[0], go.head[0], 1),
        (rust.missing[0], go.missing[0], 2),
        (rust.unparseable[0], go.unparseable[0], 3),
        (rust.unparseable_head[0], go.unparseable_head[0], 4),
    ];
    for (rust_row, go_row, index) in pairs {
        assert_eq!(
            rust_row.outcome(),
            go_row.outcome(),
            "line {index} differs from Go (Go response length {}): Rust {rust_row:?}, Go {go_row:?}",
            go_responses[index].1
        );
    }
    check_parse_failure_rows(&go.unparseable, "go");
    check_parse_failure_rows(&go.unparseable_head, "go");
    // Go reports its own write error text and partial count; both
    // implementations agree that each request has one line and status 200, and
    // at least one of the attempts must fail its write on this machine.
    assert!(
        check_reset_rows(&go.resets, "go", false),
        "Go never failed a reset write: {:?}",
        go.resets
    );
}
