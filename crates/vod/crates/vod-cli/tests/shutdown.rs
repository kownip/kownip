//! `cmd/vod`'s shutdown contract, against the Go binary.
//!
//! Go's `main` waits for `SIGINT`/`SIGTERM`, then `srv.Shutdown` with a fixed
//! 10-second context: it stops accepting, closes idle keep-alive connections
//! at once, and lets requests in flight finish. If the drain reaches the
//! deadline, `logger.Fatalf("shutdown: %v", err)` exits 1 and `engine.Close`
//! (and `stopped`) never runs. `-close-timeout` is the engine's own close
//! budget and does not shorten the server drain.
//!
//! The port used to wait for `min(-close-timeout, 10s)` on *every open*
//! connection, so an idle keep-alive client held shutdown for 10 s, and a
//! short `-close-timeout` cut a drain short and still printed `stopped`.
//!
//! Three real-signal tests pin the three arms, each with the Go oracle when
//! this checkout can build it:
//!
//! * idle keep-alive, `-close-timeout 30s` -> closes at once, exit 0,
//!   `stopped`;
//! * a request that finishes inside the drain, `-close-timeout 50ms` -> its
//!   502 completes, exit 0, `stopped`;
//! * a request that outlives 10 s, `-close-timeout 50ms` -> exit 1,
//!   `shutdown: context deadline exceeded`, no `stopped` and no `close:`.
//!
//! The server ports are probed with what a local tool sends to a newly opened
//! port (`GET /` and a TLS ClientHello) when `VOD_TEST_FOREIGN_PROBER=1`: these
//! tests read the log for their own lifecycle lines (`shutting down`, `stopped`,
//! `close:`), so a probe's request line must not be able to stand in for one.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SEGMENT: &str = "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts";

/// The hidden prober test in this binary; each server port below is probed by a
/// child re-executed with this filter (see `vod_test_support::prober`).
const PROBER_CHILD_TEST: &str = "foreign_prober_child";

#[test]
fn foreign_prober_child() {
    vod_test_support::prober::foreign_prober_child();
}

// Each of these tests owns server processes, a fake encoder and wall-clock
// deadlines; run together on a loaded machine one read once took the whole
// 30 s timeout. They take the shared child-process slot and then the single
// `shutdown` slot, so they run one at a time (also against a second test
// binary); ~35 s total, still well inside the suite's runtime.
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

/// The fake encoder from `disconnect.rs`: the capability probes answer a
/// canned listing both servers accept, and a playback job runs `tail`.
fn write_fake_ffmpeg(dir: &Path, tail: &str) -> PathBuf {
    let path = dir.join("ffmpeg");
    let script = format!(
        r#"#!/bin/sh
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
{tail}
"#
    );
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
    child: Option<Child>,
    port: u16,
    log: Arc<Mutex<String>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start(binary: &Path, root: &Path, extra: &[&str]) -> Server {
        // A free-port probe and a child bind are two steps; another test in
        // this binary can take the port in between. Retry with a fresh port
        // instead of talking to that other server, and require this child's
        // own "listening" line before using it.
        let mut failure = String::new();
        for _ in 0..5 {
            let port = free_port();
            let mut child = Command::new(binary)
                .arg("-root")
                .arg(root)
                .arg("-listen")
                .arg(format!("127.0.0.1:{port}"))
                .args(extra)
                .env("TZ", "UTC")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
            let log = Arc::new(Mutex::new(String::new()));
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
            let deadline = Instant::now() + Duration::from_secs(20);
            let listening = format!("listening on http://127.0.0.1:{port}");
            let mut line_seen = false;
            let mut connected = false;
            while Instant::now() < deadline {
                line_seen |= log.lock().unwrap().contains(&listening);
                if line_seen && TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    connected = true;
                    break;
                }
                if let Ok(Some(status)) = child.try_wait() {
                    failure = format!("exited {status}: {}", log.lock().unwrap());
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if connected {
                // This child logs before it binds (Go does); a bind failure
                // arrives just after. Give it a moment so a collision retries.
                std::thread::sleep(Duration::from_millis(50));
            }
            if connected && matches!(child.try_wait(), Ok(None)) {
                vod_test_support::ensure_foreign_prober(PROBER_CHILD_TEST);
                vod_test_support::probe_port(port);
                return Server {
                    child: Some(child),
                    port,
                    log,
                    reader: Some(reader),
                };
            }
            if failure.is_empty() {
                failure = format!("no {listening:?} line");
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
        }
        panic!("server did not start: {failure}");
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

    /// A keep-alive request whose response is fully read, leaving the
    /// connection open for the next request, as a browser does. Returns the
    /// still-open socket.
    fn keepalive(&self, path: &str) -> TcpStream {
        let mut stream = self.connect();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let (status, length) = read_head(&mut stream).unwrap_or_else(|error| {
            panic!(
                "port {}: no response for {path}: {error}\nlog:\n{}",
                self.port,
                self.log()
            )
        });
        assert!(status.starts_with("HTTP/1.1 "), "{status}");
        read_body(&mut stream, length);
        stream
    }

    fn terminate(&self) {
        let pid = self.child.as_ref().unwrap().id().to_string();
        let status = Command::new("/bin/kill")
            .arg("-TERM")
            .arg(pid)
            .status()
            .expect("run kill -TERM");
        assert!(status.success(), "kill -TERM failed: {status}");
    }

    fn wait(mut self) -> (ExitStatus, String) {
        let status = self.child.as_mut().unwrap().wait().unwrap();
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
        (status, self.log())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// Read the status line and `Content-Length`, leaving the body in the socket.
fn read_head(stream: &mut TcpStream) -> std::io::Result<(String, usize)> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => head.push(byte[0]),
            Err(error) => {
                return Err(std::io::Error::new(
                    error.kind(),
                    format!(
                        "{error} (after {} response bytes: {:?})",
                        head.len(),
                        String::from_utf8_lossy(&head)
                    ),
                ))
            }
        }
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let status = text.lines().next().unwrap_or_default().to_string();
    let length = text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    Ok((status, length))
}

fn read_body(stream: &mut TcpStream, length: usize) {
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).unwrap();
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

fn exit_code(status: ExitStatus) -> Option<i32> {
    status.code()
}

#[test]
fn idle_keepalive_closes_at_once_and_reaches_stopped() {
    let _slot = vod_test_support::child_slot();
    let _serial = vod_test_support::serial_slot("shutdown");
    let work = tempfile::tempdir().expect("tempdir");
    let root = work.path();
    let rust = Server::start(
        Path::new(env!("CARGO_BIN_EXE_vod")),
        root,
        &["-close-timeout", "30s"],
    );
    let mut idle = rust.keepalive("/hls/nope.mp4/master.m3u8");
    // The connection is open and idle; Go's Shutdown closes it rather than
    // waiting out the 30 s engine budget (and the 10 s drain).
    let started = Instant::now();
    rust.terminate();
    let (status, log) = rust.wait();
    let elapsed = started.elapsed();
    assert_eq!(exit_code(status), Some(0), "{log}");
    // Go's Shutdown closes an idle keep-alive connection at once; the
    // alternative is the 10 s drain (or the 30 s engine budget). Eight
    // seconds is below the drain and far above a busy machine's exit time.
    assert!(
        elapsed < Duration::from_secs(8),
        "an idle keep-alive connection held shutdown for {elapsed:?}: {log}"
    );
    assert!(log.contains("shutting down"), "{log}");
    assert!(log.contains("stopped"), "{log}");
    // The idle socket sees the close.
    let mut sink = [0u8; 16];
    assert_eq!(idle.read(&mut sink).unwrap_or(0), 0);

    let Some(root_dir) = module_root() else {
        eprintln!("Go sources are not here; the Go half was skipped");
        return;
    };
    if !go_toolchain() {
        eprintln!("no Go toolchain; the Go half was skipped");
        return;
    }
    let go_binary = build_go_oracle(&root_dir, work.path());
    let go = Server::start(&go_binary, root, &["-close-timeout", "30s"]);
    let _idle = go.keepalive("/hls/nope.mp4/master.m3u8");
    let started = Instant::now();
    go.terminate();
    let (status, log) = go.wait();
    let go_elapsed = started.elapsed();
    assert_eq!(exit_code(status), Some(0), "{log}");
    assert!(go_elapsed < Duration::from_secs(8), "{go_elapsed:?}");
    assert!(log.contains("stopped"), "{log}");
}

#[test]
fn clean_in_flight_request_completes_then_stopped() {
    let _slot = vod_test_support::child_slot();
    let _serial = vod_test_support::serial_slot("shutdown");
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping: corpus not built");
        return;
    };
    let work = tempfile::tempdir().expect("tempdir");
    let ffmpeg = write_fake_ffmpeg(work.path(), "sleep 1\nexit 1");
    let rust = Server::start(
        Path::new(env!("CARGO_BIN_EXE_vod")),
        &corpus,
        &[
            "-ffmpeg",
            ffmpeg.to_str().unwrap(),
            "-transcode-storage",
            "memory",
            "-close-timeout",
            "50ms",
            "-log-level",
            "debug",
        ],
    );
    let mut stream = rust.connect();
    write!(stream, "GET {SEGMENT} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    rust.wait_log("transcode: ffmpeg started", Duration::from_secs(30));
    let started = Instant::now();
    rust.terminate();
    let response = read_to_end(&mut stream);
    let (status, log) = rust.wait();
    let elapsed = started.elapsed();
    assert_eq!(exit_code(status), Some(0), "{log}");
    assert_eq!(
        status_line(&response),
        "HTTP/1.1 502 Bad Gateway",
        "the in-flight request must be answered before the drain ends: {:?}\n{log}",
        String::from_utf8_lossy(&response)
    );
    // A drain that timed out would exit 1 and never log "stopped" (asserted
    // below): the elapsed bound is only a hang guard, not the proof.
    assert!(
        elapsed < Duration::from_secs(30),
        "the drain cut the request short: {elapsed:?} {log}"
    );
    assert!(log.contains("shutting down"), "{log}");
    assert!(log.contains("stopped"), "{log}");
    let Some(root_dir) = module_root() else {
        eprintln!("Go sources are not here; the Go half was skipped");
        return;
    };
    if !go_toolchain() {
        eprintln!("no Go toolchain; the Go half was skipped");
        return;
    }
    let go_binary = build_go_oracle(&root_dir, work.path());
    let go = Server::start(
        &go_binary,
        &corpus,
        &[
            "-ffmpeg",
            ffmpeg.to_str().unwrap(),
            "-transcode-storage",
            "memory",
            "-close-timeout",
            "50ms",
            "-log-level",
            "debug",
        ],
    );
    let mut stream = go.connect();
    write!(stream, "GET {SEGMENT} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    go.wait_log("transcode: ffmpeg started", Duration::from_secs(30));
    let started = Instant::now();
    go.terminate();
    let response = read_to_end(&mut stream);
    let (status, log) = go.wait();
    let elapsed = started.elapsed();
    assert_eq!(exit_code(status), Some(0), "{log}");
    assert_eq!(
        status_line(&response),
        "HTTP/1.1 502 Bad Gateway",
        "{:?}\n{log}",
        String::from_utf8_lossy(&response)
    );
    assert!(elapsed < Duration::from_secs(30), "{elapsed:?} {log}");
    assert!(log.contains("stopped"), "{log}");
}

#[test]
fn drain_deadline_is_fatal_at_ten_seconds() {
    let _slot = vod_test_support::child_slot();
    let _serial = vod_test_support::serial_slot("shutdown");
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping: corpus not built");
        return;
    };
    let work = tempfile::tempdir().expect("tempdir");
    // Never uploads: the segment request stays in the Manager's wait for its
    // 30 s timeout, well past the server's 10 s drain.
    let ffmpeg = write_fake_ffmpeg(work.path(), "sleep 60");
    let rust = Server::start(
        Path::new(env!("CARGO_BIN_EXE_vod")),
        &corpus,
        &[
            "-ffmpeg",
            ffmpeg.to_str().unwrap(),
            "-transcode-storage",
            "memory",
            "-close-timeout",
            "50ms",
            "-log-level",
            "debug",
        ],
    );
    let mut stream = rust.connect();
    write!(stream, "GET {SEGMENT} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    rust.wait_log("transcode: ffmpeg started", Duration::from_secs(30));
    let started = Instant::now();
    rust.terminate();
    let (status, log) = rust.wait();
    let elapsed = started.elapsed();
    assert_eq!(exit_code(status), Some(1), "{log}");
    assert!(
        elapsed >= Duration::from_secs(9),
        "-close-timeout shortened the 10 s server drain: {elapsed:?}"
    );
    assert!(log.contains("shutdown: context deadline exceeded"), "{log}");
    assert!(
        !log.contains("stopped"),
        "the engine close must not run after a timed-out drain: {log}"
    );
    assert!(
        !log.contains("close: "),
        "the engine close must not run after a timed-out drain: {log}"
    );
    drop(stream);

    let Some(root_dir) = module_root() else {
        eprintln!("Go sources are not here; the Go half was skipped");
        return;
    };
    if !go_toolchain() {
        eprintln!("no Go toolchain; the Go half was skipped");
        return;
    }
    let go_binary = build_go_oracle(&root_dir, work.path());
    let go = Server::start(
        &go_binary,
        &corpus,
        &[
            "-ffmpeg",
            ffmpeg.to_str().unwrap(),
            "-transcode-storage",
            "memory",
            "-close-timeout",
            "50ms",
            "-log-level",
            "debug",
        ],
    );
    let mut stream = go.connect();
    write!(stream, "GET {SEGMENT} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    go.wait_log("transcode: ffmpeg started", Duration::from_secs(30));
    let started = Instant::now();
    go.terminate();
    let (status, log) = go.wait();
    let elapsed = started.elapsed();
    assert_eq!(exit_code(status), Some(1), "{log}");
    assert!(elapsed >= Duration::from_secs(9), "{elapsed:?}");
    assert!(log.contains("shutdown: context deadline exceeded"), "{log}");
    assert!(!log.contains("stopped"), "{log}");
    drop(stream);
}

/// Go's `closeIdleConns` also covers a connection accepted but with no request
/// head read yet: it stays `StateNew` for five seconds (issue 22682), is then
/// treated as idle, and `Shutdown` returns 0. The old port's plain open-socket
/// count waited the whole 10 s (and a short `-close-timeout` cut it short).
#[test]
fn silent_connection_uses_gos_five_second_state_new_grace() {
    let _slot = vod_test_support::child_slot();
    let _serial = vod_test_support::serial_slot("shutdown");
    let work = tempfile::tempdir().expect("tempdir");
    let root = work.path();
    let check = |server: Server, label: &str| {
        // Connect and send nothing: the server reads a request head that never
        // completes, so net/http keeps the connection in StateNew.
        let _silent = server.connect();
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        server.terminate();
        let (status, log) = server.wait();
        let elapsed = started.elapsed();
        assert_eq!(exit_code(status), Some(0), "{label}: {log}");
        assert!(
            elapsed >= Duration::from_secs(4),
            "{label}: a StateNew connection must keep its five-second grace: {elapsed:?}"
        );
        // The drain times out at 10 s and that exits 1 (asserted above), so a
        // correct answer cannot reach it even on a loaded machine; 10 s leaves
        // the 5 s grace 2x of slack instead of a tight 8 s.
        assert!(
            elapsed < Duration::from_secs(10),
            "{label}: the StateNew connection was not closed after its grace: {elapsed:?}"
        );
        assert!(log.contains("stopped"), "{label}: {log}");
    };

    check(
        Server::start(
            Path::new(env!("CARGO_BIN_EXE_vod")),
            root,
            &["-close-timeout", "50ms"],
        ),
        "rust",
    );

    let Some(root_dir) = module_root() else {
        eprintln!("Go sources are not here; the Go half was skipped");
        return;
    };
    if !go_toolchain() {
        eprintln!("no Go toolchain; the Go half was skipped");
        return;
    }
    let go_binary = build_go_oracle(&root_dir, work.path());
    check(
        Server::start(&go_binary, root, &["-close-timeout", "50ms"]),
        "go",
    );
}
