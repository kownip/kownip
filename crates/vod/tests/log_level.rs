//! End-to-end `-log-level`: the flag must filter the library's request line
//! (Go's slog handler threshold) while the CLI's own standard-log startup and
//! shutdown lines stay unfiltered (Go's `log.Logger` has no level), and no
//! request line may carry a URL token or an Authorization header.
//!
//! A 404 needs no media: the request line is Info, so `warn` and `error`
//! suppress it and `info` keeps it. That pins the wiring the previous binary
//! missed (it accepted the flag and ignored it).
//!
//! Every count here is over the test's *own* request (method, item id, kind),
//! never over the server's total: a local tool probing the new port sends
//! `GET /` and makes the server write a line of its own
//! (`vod::test_support::requestlog`). `VOD_TEST_FOREIGN_PROBER=1` injects that
//! traffic.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use vod::test_support::requestlog::RequestLog;

/// The hidden prober test in this binary; the port below is probed by a child
/// re-executed with this filter (see `vod::test_support::prober`).
const PROBER_CHILD_TEST: &str = "foreign_prober_child";

#[test]
fn foreign_prober_child() {
    vod::test_support::prober::foreign_prober_child();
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
    /// Ends at EOF, which the kill in `stop` produces.
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start(level: &str) -> Server {
        // The free-port probe and the child's bind are separate steps; another
        // test binary can claim the port in between, leaving this child to die
        // on bind. Its first request would then reach that other server, which
        // may be shutting down (a reset instead of a response). Retry with a
        // fresh port when the child exits during startup.
        for _ in 0..5 {
            let port = free_port();
            let root = std::env::temp_dir();
            let mut child = Command::new(env!("CARGO_BIN_EXE_vod"))
                .args([
                    "-root",
                    root.to_str().unwrap(),
                    "-listen",
                    &format!("127.0.0.1:{port}"),
                    "-log-level",
                    level,
                ])
                // A fixed zone keeps the timestamp shape stable; the line's offset
                // itself is pinned by the library tests.
                .env("TZ", "UTC")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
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
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut up = false;
            while Instant::now() < deadline {
                if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    up = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if up {
                // A failed bind reports just after the listener would be up.
                std::thread::sleep(Duration::from_millis(50));
            }
            if up && child.try_wait().ok().flatten().is_none() {
                // Probe this server with what a local tool sends to a newly
                // opened port, so the counts below have to attribute.
                vod::test_support::ensure_foreign_prober(PROBER_CHILD_TEST);
                vod::test_support::probe_port(port);
                return Server {
                    child,
                    port,
                    log,
                    reader: Some(reader),
                };
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
        }
        panic!("server did not start listening");
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    /// Wait until the request line for *this test's* request is in the log.
    ///
    /// The line is written after the response, so the client can hold the whole
    /// response before the server has logged it; a single read of stderr after
    /// the kill would race a busy machine. Waiting for the test's own request
    /// (method, item id and kind) instead of any `vod: request` line keeps a
    /// foreign probe from satisfying the wait.
    fn wait_for_request_line(&self, method: &str, id: &str, kind: &str, timeout: Duration) {
        vod::test_support::wait_until(
            &format!("the {method} {id} {kind} request line"),
            timeout,
            || {
                let log = self.log();
                log.ends_with('\n')
                    && !RequestLog::parse(&log)
                        .for_request(method, id, kind)
                        .is_empty()
            },
        );
    }

    fn get(&self, path: &str, extra: &[(&str, &str)]) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let mut head = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
        for (name, value) in extra {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn stop(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        self.log()
    }
}

#[test]
fn log_level_filters_request_lines_only() {
    // Three server binaries, one after another.
    let _slot = vod::test_support::child_slot();
    for (level, want_request) in [("info", true), ("warn", false), ("error", false)] {
        let server = Server::start(level);
        let response = server.get("/hls/nope.mp4/master.m3u8", &[]);
        assert!(response.starts_with("HTTP/1.1 404"), "{response}");
        if want_request {
            server.wait_for_request_line("GET", "nope.mp4", "master", Duration::from_secs(30));
        }
        let stderr = server.stop();
        // The standard-log startup line is never filtered.
        assert!(
            stderr.contains("vod: ") && stderr.contains("listening on http://"),
            "level {level}: {stderr}"
        );
        // Only the test's own request counts: a foreign `GET /` probe has an
        // empty id and kind, so it can neither pad nor empty these rows.
        let log = RequestLog::parse(&stderr);
        let own = log.for_request("GET", "nope.mp4", "master");
        if want_request {
            assert_eq!(
                own.len(),
                1,
                "level {level}: one line for the test's request: {stderr}"
            );
            let row = own[0];
            assert_eq!(row.level, "INFO", "level {level}: {row:?}");
            assert_eq!(row.status, 404, "level {level}: {row:?}");
            assert_eq!(row.id, "nope.mp4", "level {level}: {row:?}");
            assert_eq!(row.kind, "master", "level {level}: {row:?}");
        } else {
            assert!(
                own.is_empty(),
                "level {level}: the flag must suppress the test's request line: {stderr}"
            );
        }
    }
}

#[test]
fn request_lines_carry_no_secret() {
    let _slot = vod::test_support::child_slot();
    let server = Server::start("debug");
    let response = server.get(
        "/hls/nope.mp4/master.m3u8?token=super-secret",
        &[("Authorization", "Bearer super-secret")],
    );
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    server.wait_for_request_line("GET", "nope.mp4", "master", Duration::from_secs(30));
    let stderr = server.stop();
    let log = RequestLog::parse(&stderr);
    let own = log.for_request("GET", "nope.mp4", "master");
    assert_eq!(
        own.len(),
        1,
        "one line for the test's request, and it names the item: {stderr}"
    );
    for secret in ["super-secret", "Authorization", "token="] {
        assert!(
            !stderr.contains(secret),
            "a log line leaked {secret:?}: {stderr}"
        );
    }
}

#[test]
fn an_unknown_log_level_is_a_fatal_error() {
    let _slot = vod::test_support::child_slot();
    let output = Command::new(env!("CARGO_BIN_EXE_vod"))
        .args(["-root", "/tmp", "-log-level", "trace"])
        .env("TZ", "UTC")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("-log-level \"trace\": want debug, info, warn or error"),
        "{stderr}"
    );
    // Go's logger.Fatalf carries the standard log prefix and timestamp.
    assert!(stderr.starts_with("vod: 20"), "{stderr}");
}
