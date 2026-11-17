//! A client that goes away while a transcoded segment is being produced.
//!
//! Go's net/http keeps one read on the connection while the handler runs
//! (`connReader.backgroundRead`); EOF cancels the request context, the
//! transcode waiter resolves with `context.Canceled`, and `ServeHTTP` returns
//! *without writing anything*: one hook event with status 0 and no request
//! line (plan §8, `internal/httpx/server/transcode_test.go:
//! TestTranscodeClientDisconnect`). net/http then puts its implicit answer on
//! the wire, `200` with `Content-Length: 0` — visible to a client that only
//! half-closed its write side.
//!
//! This test drives the Rust binary and `go build ./cmd/vod` over the same
//! corpus with a fake ffmpeg that never uploads, so the segment request is
//! certainly inside the Manager's wait (its `-transcode-timeout` default is
//! 30 s, far beyond this test's deadlines). It checks, on both:
//!
//! * a half-close releases the wait at once and answers Go's
//!   `200` + `Content-Length: 0`, byte for byte after `Date`;
//! * a full close releases it too, and writes no request line;
//! * the encoder run is not restarted by the next request (one
//!   `transcode: ffmpeg started` line for both exchanges), i.e. the run keeps
//!   going for the reaper.
//!
//! The test skips when the corpus, the Go toolchain or the Go sources are not
//! available.
//!
//! Every count is taken over the test's *own* requests (the item `avc_aac.mp4`,
//! which both URLs name), never over the server's total: a local tool probing
//! the new port sends `GET /` and makes the server write a line of its own
//! (`vod_test_support::requestlog`). `VOD_TEST_FOREIGN_PROBER=1` injects that
//! traffic.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vod_test_support::requestlog::{RequestLog, RequestRow};

/// A 12-second AVC/AAC file: a `-q` URL of it is a valid transcode plan.
const ITEM: &str = "avc_aac.mp4";
const SEGMENT: &str = "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts";
const MASTER: &str = "/hls/avc_aac.mp4/master.m3u8";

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

/// A fake ffmpeg: the capability probes answer a canned listing both servers
/// accept (`ffargs.Require`: libx264/aac, scale/overlay/format; the Rust
/// engine additionally needs the five video decoders it advertises), and a
/// playback job sleeps without ever uploading, so the segment request waits
/// until its request context ends.
fn write_fake_ffmpeg(dir: &Path) -> PathBuf {
    let path = dir.join("ffmpeg");
    let script = r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    -version)
      echo "ffmpeg version 0.0-fake Copyright (c) 2000-2026 the FFmpeg developers"
      exit 0
      ;;
    -encoders)
      printf 'Encoders:\n V..... = Video\n ------\n V....D libx264 H.264 (codec h264)\n A....D aac AAC (Advanced Audio Coding)\n'
      exit 0
      ;;
    -decoders)
      printf 'Decoders:\n V..... = Video\n ------\n V....D h264 H.264\n V....D hevc HEVC\n V....D av1 AV1\n V....D vp8 VP8\n V....D vp9 VP9\n A....D aac AAC\n'
      exit 0
      ;;
    -filters)
      printf 'Filters:\n ...C scale V->V Scale the input video size\n ...C overlay V->V Overlay a video source on top of the input\n ...C format V->V Convert the input video\n'
      exit 0
      ;;
  esac
done
# A real playback job: produce nothing, ever.
sleep 60
"#;
    std::fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
    }
    path
}

struct Server {
    child: Child,
    port: u16,
    /// Everything the server wrote to stderr, appended by a reader thread.
    log: Arc<Mutex<String>>,
}

impl Server {
    fn start(binary: &Path, root: &Path, ffmpeg: &Path) -> Server {
        let port = free_port();
        let mut child = Command::new(binary)
            .args([
                "-root",
                root.to_str().unwrap(),
                "-listen",
                &format!("127.0.0.1:{port}"),
                "-log-level",
                "debug",
                "-ffmpeg",
                ffmpeg.to_str().unwrap(),
                "-transcode-storage",
                "memory",
            ])
            .env("TZ", "UTC")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
        let log = Arc::new(Mutex::new(String::new()));
        {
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
            });
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "server did not listen on {port}");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Probe this server with what a local tool sends to a newly opened
        // port, so the counts below have to attribute.
        vod_test_support::ensure_foreign_prober(PROBER_CHILD_TEST);
        vod_test_support::probe_port(port);
        Server { child, port, log }
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    fn wait_log(&self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !self.log().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "server never logged {needle:?}: {}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        stream
    }

    /// Send the segment request and leave it waiting inside the Manager.
    fn waiting_segment(&self) -> TcpStream {
        let mut stream = self.connect();
        write!(
            stream,
            "GET {SEGMENT} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream
    }

    /// Every `vod: request` line the server wrote, parsed.
    fn requests(&self) -> RequestLog {
        RequestLog::parse(&self.log())
    }

    /// The rows for the requests *this test* sent.
    ///
    /// Both URLs name the item `avc_aac.mp4`; a local tool probing the port asks
    /// for `/`, which has no item id at all, so it cannot match.
    fn own_requests(&self) -> Vec<RequestRow> {
        let log = self.requests();
        log.rows()
            .iter()
            .filter(|row| row.id == ITEM)
            .cloned()
            .collect()
    }

    /// The transcoder runs started for this test's item.
    fn ffmpeg_starts(&self) -> usize {
        let needle = format!("id={ITEM}");
        self.log()
            .lines()
            .filter(|line| line.contains("transcode: ffmpeg started") && line.contains(&needle))
            .count()
    }

    fn master_status(&self) -> String {
        let mut stream = self.connect();
        write!(
            stream,
            "GET {MASTER} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let response = read_to_end(&mut stream);
        status_line(&response)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_to_end(stream: &mut TcpStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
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

fn status_line(response: &[u8]) -> String {
    String::from_utf8_lossy(response)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The head with the `Date` value replaced: two live servers cannot share a
/// wall-clock second.
fn normalized_head(response: &[u8]) -> String {
    let end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map_or(response.len(), |at| at + 4);
    let head = String::from_utf8_lossy(&response[..end]);
    head.split_inclusive("\r\n")
        .map(|line| {
            if line
                .split_once(':')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case("date"))
            {
                "Date: <date>\r\n".to_string()
            } else {
                line.to_string()
            }
        })
        .collect()
}

fn body_bytes(response: &[u8]) -> Vec<u8> {
    match response.windows(4).position(|window| window == b"\r\n\r\n") {
        Some(at) => response[at + 4..].to_vec(),
        None => Vec::new(),
    }
}

/// One server's answer to both disconnects, for the cross-implementation
/// comparison.
struct Outcome {
    half_head: String,
    half_body: Vec<u8>,
    half_elapsed: Duration,
    alive: String,
    /// Only the rows for this test's own requests.
    lines: Vec<RequestRow>,
    /// Every row the server wrote, for failure messages.
    rows: Vec<RequestRow>,
    starts: usize,
}

fn exercise(server: &Server) -> Outcome {
    // 1. A half-closing client: the request must be released by its context
    //    long before the Manager's 30 s segment timeout, and the answer is
    //    net/http's implicit 200 for a handler that wrote nothing.
    let mut stream = server.waiting_segment();
    server.wait_log("transcode: ffmpeg started", Duration::from_secs(30));
    let started = Instant::now();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let response = read_to_end(&mut stream);
    let half_elapsed = started.elapsed();
    drop(stream);
    // 15 s is half the Manager's 30 s segment timeout: the wait was released by
    // the cancelled request's context, not by that timeout. A correct release
    // takes microseconds, so the bound only has to absorb a busy machine, and
    // the `200` below is what proves the cancellation path ran at all (the
    // timeout path would answer 504).
    assert!(
        half_elapsed < Duration::from_secs(15),
        "the transcode wait was not released by the cancelled request: {half_elapsed:?}"
    );
    assert_eq!(
        status_line(&response),
        "HTTP/1.1 200 OK",
        "net/http writes its implicit 200 for a handler that wrote nothing"
    );
    assert!(
        body_bytes(&response).is_empty(),
        "a cancelled request writes no body: {:?}",
        String::from_utf8_lossy(&response)
    );

    // 2. A client that closes outright: nothing to observe on the wire, so the
    //    proof is the request line that must not appear and the server that
    //    must stay responsive.
    let stream = server.waiting_segment();
    std::thread::sleep(Duration::from_millis(400));
    drop(stream);
    std::thread::sleep(Duration::from_millis(400));
    let alive = server.master_status();
    // The master request's own line is written after its response, so the
    // client can have read every byte while the log is still one scheduling
    // slice behind. Wait for the event instead of reading the log once: the
    // reader thread appends in pipe order, so once this line is in, every
    // earlier write (including any line a cancelled request wrongly wrote) is
    // in too. Only this test's own rows can satisfy the wait: a foreign probe's
    // `GET /` row has no item id.
    vod_test_support::wait_until(
        "the master request's log line",
        Duration::from_secs(30),
        || server.own_requests().iter().any(|row| row.kind == "master"),
    );

    // 3. The run the cancelled requests started is still the run the second
    //    request joined: a stopped run would have started another ffmpeg. The
    //    cancelled requests write no line at all; brief poll so a line that
    //    arrives after the master's (a connection task noticed the close late)
    //    is caught rather than missed.
    let settle = Instant::now() + Duration::from_secs(2);
    while Instant::now() < settle {
        if server.own_requests().len() > 1 || server.ffmpeg_starts() > 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Outcome {
        half_head: normalized_head(&response),
        half_body: body_bytes(&response),
        half_elapsed,
        alive,
        lines: server.own_requests(),
        rows: server.requests().rows().to_vec(),
        starts: server.ffmpeg_starts(),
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

#[test]
fn a_disconnected_transcode_request_is_released_without_a_response() {
    // Two server binaries (and, when the checkout can build it, the Go oracle):
    // hold one of the shared child-process slots for the whole test.
    let _slot = vod_test_support::child_slot();
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping: corpus not built");
        return;
    };
    let work = tempfile::tempdir().expect("tempdir");
    let ffmpeg = write_fake_ffmpeg(work.path());

    let rust = Server::start(Path::new(env!("CARGO_BIN_EXE_vod")), &corpus, &ffmpeg);
    let rust_outcome = exercise(&rust);
    // One line for the master request, none for either cancelled segment.
    assert_eq!(
        rust_outcome.lines.len(),
        1,
        "a status-0 request writes no line: {:?} (every row: {:?})",
        rust_outcome.lines,
        rust_outcome.rows
    );
    assert_eq!(
        rust_outcome.lines[0].kind, "master",
        "the surviving line is the master: {:?}",
        rust_outcome.rows
    );
    assert_eq!(
        rust_outcome.half_head,
        "HTTP/1.1 200 OK\r\nDate: <date>\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "net/http's answer to a handler that wrote nothing"
    );
    assert!(rust_outcome.half_body.is_empty());
    assert_eq!(rust_outcome.alive, "HTTP/1.1 200 OK");
    assert_eq!(
        rust_outcome.starts, 1,
        "the run keeps going: a stopped run would restart ffmpeg"
    );

    // The Go oracle, when this checkout can build it.
    let Some(root) = module_root() else {
        eprintln!("Go sources are not here; the Go half of the comparison was skipped");
        return;
    };
    if !go_toolchain() {
        eprintln!("no Go toolchain; the Go half of the comparison was skipped");
        return;
    }
    let go_binary = build_go_oracle(&root, work.path());
    let go = Server::start(&go_binary, &corpus, &ffmpeg);
    let go_outcome = exercise(&go);
    assert_eq!(
        go_outcome.lines.len(),
        1,
        "Go also writes no line for a cancelled request: {:?} (every row: {:?})",
        go_outcome.lines,
        go_outcome.rows
    );
    assert_eq!(
        go_outcome.half_head, rust_outcome.half_head,
        "the half-closed answer must match Go byte for byte (Date aside)"
    );
    assert_eq!(go_outcome.half_body, rust_outcome.half_body);
    assert_eq!(go_outcome.alive, rust_outcome.alive);
    assert_eq!(
        go_outcome.starts, rust_outcome.starts,
        "both keep the run the cancelled requests joined"
    );
    assert!(
        go_outcome.half_elapsed < Duration::from_secs(15),
        "Go released the wait by the context: {:?}",
        go_outcome.half_elapsed
    );
}
