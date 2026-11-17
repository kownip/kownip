//! Response framing and header bytes against Go, over raw sockets.
//!
//! Go's net/http `chunkWriter` decides the wire framing of a response whose
//! handler header map has no `Content-Length` (`http.Error` deletes it): a body
//! that fits its 2048-byte pre-chunk buffer gets a `Content-Length` (HEAD
//! included, when the page is non-empty), a larger HTTP/1.1 body is chunked,
//! and a larger HTTP/1.0 body is close-delimited. This test starts
//! `go build ./cmd/vod` and the Rust binary over the same corpus and compares
//! the raw response bytes for those rows, plus header order, the `Date`
//! position, the 416 reason phrase and the pipelined case after a chunked
//! page.
//!
//! Two differences are recorded rather than hidden, and asserted exactly:
//!
//! * hyper writes a chunk-size line in upper-case hex; Go's `%x` is lower
//!   case. Sizes, boundaries, body bytes and terminators match after folding
//!   the size token's case.
//! * Go's early pre-handler error path writes its bytes straight to the
//!   socket, so it has no `Content-Length`; hyper frames the same body with
//!   one. Status line (including Go's reason-phrase detail), headers, body and
//!   close behaviour otherwise match.
//!
//! The test skips when the corpus, the Go toolchain or the Go sources are not
//! available.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The hidden prober test in this binary; each server port below is probed by a
/// child re-executed with this filter (see `vod_test_support::prober`). This
/// test compares response bytes rather than counting log lines, but a server
/// port is a machine-wide resource either way, so it is probed like the others.
const PROBER_CHILD_TEST: &str = "foreign_prober_child";

#[test]
fn foreign_prober_child() {
    vod_test_support::prober::foreign_prober_child();
}

/// A page 2048 bytes long (the last size `chunkWriter` buffers) and one byte
/// longer (the first chunked size). `http.Error` writes the error text plus a
/// newline, so the missing-file page is `22 + id.len()` bytes.
const PAGE_AT_BUFFER: usize = 2048;
const PAGE_OVER_BUFFER: usize = PAGE_AT_BUFFER + 1;

const MASTER: &str = "/hls/avc_aac.mp4/master.m3u8";

fn corpus_dir() -> Option<PathBuf> {
    std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .into_iter()
        .chain(Some(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/files"),
        ))
        .find(|dir| dir.join("avc_aac.mp4").is_file())
}

fn module_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    (root.join("go.mod").is_file() && root.join("cmd/vod/main.go").is_file())
        .then(|| root.to_path_buf())
}

fn go_toolchain() -> bool {
    Command::new("go")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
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
}

impl Server {
    fn start(binary: &Path, root: &Path) -> Server {
        let port = free_port();
        let child = Command::new(binary)
            .args([
                "-root",
                root.to_str().unwrap(),
                "-listen",
                &format!("127.0.0.1:{port}"),
                "-log-level",
                "error",
            ])
            .env("TZ", "UTC")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
        let deadline = Instant::now() + Duration::from_secs(15);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "server did not listen on {port}");
            std::thread::sleep(Duration::from_millis(10));
        }
        vod_test_support::ensure_foreign_prober(PROBER_CHILD_TEST);
        vod_test_support::probe_port(port);
        Server { child, port }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        stream
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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

/// One request/response exchange on a fresh connection, read until the server
/// closes (the rows end with `Connection: close` or an HTTP/1.0 request).
fn exchange(server: &Server, request: &[u8]) -> Vec<u8> {
    let mut stream = server.connect();
    stream.write_all(request).unwrap();
    read_to_end(&mut stream)
}

fn read_to_end(stream: &mut TcpStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return out,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                ) =>
            {
                return out
            }
            Err(error) => panic!("read: {error}"),
        }
    }
}

/// A response split the way a client frames it: head bytes, decoded body, the
/// chunk-size tokens (as Go writes them) and any bytes after it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Response {
    head: Vec<u8>,
    body: Vec<u8>,
    chunk_sizes: Vec<String>,
    trailing: Vec<u8>,
}

fn parse_response(bytes: &[u8], sends_body: bool) -> Response {
    let end = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|at| at + 4)
        .unwrap_or_else(|| panic!("no head terminator in {:?}", String::from_utf8_lossy(bytes)));
    let head = bytes[..end].to_vec();
    let text = std::str::from_utf8(&head).unwrap();
    let mut lines = text.split("\r\n");
    let status = lines.next().unwrap();
    assert!(status.starts_with("HTTP/1."), "{status:?}");
    let header = |name: &str| {
        lines
            .clone()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim())
    };
    let chunked = header("transfer-encoding").is_some_and(|value| value.contains("chunked"));
    let length: Option<usize> = header("content-length").map(|value| value.parse().unwrap());
    let mut rest = &bytes[end..];
    let mut body = Vec::new();
    let mut chunk_sizes = Vec::new();
    if !sends_body {
        // HEAD: the head may state a length, but no body follows.
        rest = &[];
    } else if chunked {
        loop {
            let line_end = rest
                .windows(2)
                .position(|window| window == b"\r\n")
                .unwrap_or_else(|| panic!("no chunk line: {:?}", String::from_utf8_lossy(rest)));
            let size = std::str::from_utf8(&rest[..line_end]).unwrap().to_string();
            let n = usize::from_str_radix(size.trim(), 16).unwrap();
            chunk_sizes.push(size);
            rest = &rest[line_end + 2..];
            if n == 0 {
                break;
            }
            body.extend_from_slice(&rest[..n]);
            assert_eq!(&rest[n..n + 2], b"\r\n", "chunk footer");
            rest = &rest[n + 2..];
        }
        // The empty chunk's own terminator (no trailers here).
        assert!(rest.starts_with(b"\r\n"), "chunked terminator: {rest:?}");
        rest = &rest[2..];
    } else if let Some(length) = length {
        assert!(
            rest.len() >= length,
            "short body: {} < {length}",
            rest.len()
        );
        body.extend_from_slice(&rest[..length]);
        rest = &rest[length..];
    } else {
        body.extend_from_slice(rest);
        rest = &[];
    }
    Response {
        head,
        body,
        chunk_sizes,
        trailing: rest.to_vec(),
    }
}

/// The head with the `Date` value replaced, preserving the line and its
/// position. Two live servers cannot share a wall-clock second.
fn normalize_date(head: &[u8]) -> Vec<u8> {
    let text = std::str::from_utf8(head).unwrap();
    let mut out = String::new();
    for line in text.split_inclusive("\r\n") {
        let body = line.strip_suffix("\r\n").unwrap_or(line);
        if body
            .split_once(':')
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case("date"))
        {
            out.push_str("Date: <date>\r\n");
        } else {
            out.push_str(line);
        }
    }
    out.into_bytes()
}

fn missing_path(page_len: usize) -> String {
    // `failed to open "<id>.mp4"\n`
    let id = "a".repeat(page_len - 22);
    format!("/hls/{id}.mp4/master.m3u8")
}

fn get(path: &str, version: &str, close: bool) -> Vec<u8> {
    let connection = if close { "Connection: close\r\n" } else { "" };
    if version == "HTTP/1.0" {
        format!("GET {path} HTTP/1.0\r\n\r\n").into_bytes()
    } else {
        format!("GET {path} {version}\r\nHost: x\r\n{connection}\r\n").into_bytes()
    }
}

#[test]
fn response_framing_and_headers_match_go() {
    // Two server binaries (and the Go oracle build) for the whole test.
    let _slot = vod_test_support::child_slot();
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping response_framing_and_headers_match_go: corpus not built");
        return;
    };
    let Some(root) = module_root() else {
        eprintln!("skipping: Go sources are not here");
        return;
    };
    if !go_toolchain() {
        eprintln!("skipping: no Go toolchain");
        return;
    }
    let rust_binary = Path::new(env!("CARGO_BIN_EXE_vod"));
    let work = tempfile::tempdir().expect("tempdir");
    let go_binary = build_go_oracle(&root, work.path());

    let rust = Server::start(rust_binary, &corpus);
    let go = Server::start(&go_binary, &corpus);

    let at_buffer = missing_path(PAGE_AT_BUFFER);
    let over_buffer = missing_path(PAGE_OVER_BUFFER);
    // Engine responses: every byte except the Date value must match, header
    // order included.
    let rows: &[(&str, Vec<u8>)] = &[
        ("small 404", get("/hls/nope.mp4/master.m3u8", "HTTP/1.1", true)),
        // A route the parser rejects: an `http.Error` page no item owns. HEAD
        // writes no body but net/http still frames the page it buffered
        // (`Content-Length`), which is what Go's event bytes report.
        ("unparseable route", get("/nope", "HTTP/1.1", true)),
        (
            "HEAD unparseable route",
            b"HEAD /nope HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n".to_vec(),
        ),
        ("404 at the 2048 buffer", get(&at_buffer, "HTTP/1.1", true)),
        ("HEAD 404 at the 2048 buffer", {
            format!("HEAD {at_buffer} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").into_bytes()
        }),
        ("HEAD 404 over the buffer", {
            format!("HEAD {over_buffer} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
                .into_bytes()
        }),
        ("404 over the buffer", get(&over_buffer, "HTTP/1.1", true)),
        ("404 over the buffer on HTTP/1.0", get(&over_buffer, "HTTP/1.0", true)),
        ("200 master", get(MASTER, "HTTP/1.1", true)),
        (
            "206 master",
            b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nRange: bytes=0-3\r\nConnection: close\r\n\r\n"
                .to_vec(),
        ),
        (
            "304 master",
            b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nIf-None-Match: *\r\nConnection: close\r\n\r\n"
                .to_vec(),
        ),
        (
            "416 master",
            b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nRange: bytes=999999999-\r\nConnection: close\r\n\r\n"
                .to_vec(),
        ),
        (
            "405 POST",
            b"POST /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec(),
        ),
        (
            "OPTIONS *",
            b"OPTIONS * HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n".to_vec(),
        ),
        (
            "417",
            b"GET /hls/avc_aac.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: bogus\r\nConnection: close\r\n\r\n"
                .to_vec(),
        ),
    ];

    for (label, request) in rows {
        let sends_body = !request.starts_with(b"HEAD ");
        let go_response = parse_response(&exchange(&go, request), sends_body);
        let rust_response = parse_response(&exchange(&rust, request), sends_body);
        assert_eq!(
            rust_response.body, go_response.body,
            "{label}: body bytes differ"
        );
        assert_eq!(
            rust_response.trailing, go_response.trailing,
            "{label}: bytes after the response"
        );
        let (go_head, rust_head) = (
            normalize_date(&go_response.head),
            normalize_date(&rust_response.head),
        );
        if go_response.chunk_sizes.is_empty() && rust_response.chunk_sizes.is_empty() {
            assert_eq!(
                String::from_utf8_lossy(&rust_head),
                String::from_utf8_lossy(&go_head),
                "{label}: head bytes differ"
            );
        } else {
            // hyper emits the chunk-size token in upper-case hex; Go uses
            // `%x`. Everything around the token is compared exactly.
            assert_eq!(
                rust_response
                    .chunk_sizes
                    .iter()
                    .map(|size| size.to_ascii_lowercase())
                    .collect::<Vec<_>>(),
                go_response
                    .chunk_sizes
                    .iter()
                    .map(|size| size.to_ascii_lowercase())
                    .collect::<Vec<_>>(),
                "{label}: chunk boundaries differ"
            );
            assert_eq!(
                String::from_utf8_lossy(&rust_head),
                String::from_utf8_lossy(&go_head),
                "{label}: head bytes differ"
            );
        }
    }

    // The pre-handler error path: Go writes its bytes straight to the socket
    // (no Date, no Content-Length); hyper frames the same body with a
    // Content-Length. Everything else, including Go's reason-phrase detail,
    // matches.
    for request in [
        &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\n\r\n"[..],
        &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: a b\r\n\r\n"[..],
        &b"GET /hls/a.mp4/master.m3u8 HTTP/2.0\r\nHost: x\r\n\r\n"[..],
        &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: gzip\r\n\r\n"[..],
    ] {
        let go_response = parse_response(&exchange(&go, request), true);
        let rust_response = parse_response(&exchange(&rust, request), true);
        assert_eq!(rust_response.body, go_response.body);
        let without_length = |head: &[u8]| {
            String::from_utf8_lossy(head)
                .split_inclusive("\r\n")
                .filter(|line| {
                    !line
                        .split_once(':')
                        .is_some_and(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                })
                .collect::<String>()
        };
        assert_eq!(
            without_length(&rust_response.head),
            without_length(&go_response.head),
            "{}",
            String::from_utf8_lossy(request)
        );
        // Go has no Content-Length on this path; hyper adds exactly one, for
        // the body it frames.
        assert!(!without_length(&go_response.head).contains("Content-Length"));
        let rust_lengths = String::from_utf8_lossy(&rust_response.head)
            .split_inclusive("\r\n")
            .filter(|line| {
                line.split_once(':')
                    .is_some_and(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            })
            .count();
        assert_eq!(
            rust_lengths,
            if rust_response.body.is_empty() { 0 } else { 1 }
        );
    }

    // A chunked page keeps the HTTP/1.1 connection open: the next pipelined
    // request is answered with its own response, not treated as body bytes.
    let pipeline = [
        format!("GET {over_buffer} HTTP/1.1\r\nHost: x\r\n\r\n"),
        format!("GET {MASTER} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
    ];
    let mut raw = Vec::new();
    for request in &pipeline {
        raw.extend_from_slice(request.as_bytes());
    }
    let go_raw = exchange(&go, &raw);
    let rust_raw = exchange(&rust, &raw);
    let go_first = parse_response(&go_raw, true);
    let rust_first = parse_response(&rust_raw, true);
    assert_eq!(rust_first.body, go_first.body);
    assert!(!rust_first.chunk_sizes.is_empty());
    let go_second = parse_response(&go_first.trailing, true);
    let rust_second = parse_response(&rust_first.trailing, true);
    assert_eq!(rust_second.body, go_second.body);
    assert_eq!(
        normalize_date(&rust_second.head),
        normalize_date(&go_second.head)
    );
    assert_eq!(rust_second.trailing, go_second.trailing);
}
