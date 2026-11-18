//! `-pprof` is accepted for command-line compatibility but profiling is not
//! ported (decision V4): the CLI writes exactly one clear stderr warning and
//! starts no listener there.
//!
//! Go's `cmd/vod` starts a second `net/http` server on `-pprof` and logs
//! `pprof on http://<addr>`; it exits through `logger.Fatalf` when the bind
//! fails. The port cannot be silent about the difference, and it must not look
//! like it took effect. For the listener half the test holds the address bound
//! for the whole run: a port that tried to listen there would fail its bind
//! (Go's `logger.Fatalf`) and the startup assertions would trip, so "the server
//! is up" is proof that nothing bound it.
//!
//! The content port is probed with what a local tool sends to a newly opened
//! port (`GET /` and a TLS ClientHello) when `VOD_TEST_FOREIGN_PROBER=1`: the
//! warning lines counted below are the ones about `-pprof`, so a probe's request
//! line must not reach them.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The hidden prober test in this binary; each server port below is probed by a
/// child re-executed with this filter (see `vod::test_support::prober`).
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
}

impl Server {
    fn start(pprof: Option<&str>) -> Server {
        for _ in 0..5 {
            let port = free_port();
            let root = std::env::temp_dir();
            let mut command = Command::new(env!("CARGO_BIN_EXE_vod"));
            command.args([
                "-root",
                root.to_str().unwrap(),
                "-listen",
                &format!("127.0.0.1:{port}"),
            ]);
            if let Some(addr) = pprof {
                command.args(["-pprof", addr]);
            }
            let mut child = command
                .env("TZ", "UTC")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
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
                // opened port: the pprof lines asserted on must be the ones the
                // flag produced, not a probe's request line.
                vod::test_support::ensure_foreign_prober(PROBER_CHILD_TEST);
                vod::test_support::probe_port(port);
                return Server { child, port };
            }
            // The child lost the free-port race; try another port.
            let _ = child.kill();
            let _ = child.wait();
        }
        panic!("server did not start listening");
    }

    fn get(&self) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .write_all(
                b"GET /hls/nope.mp4/master.m3u8 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn stop(mut self) -> String {
        self.child.kill().unwrap();
        let mut stderr = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        let _ = self.child.wait();
        stderr
    }
}

/// The one warning line about `-pprof`, if any.
fn pprof_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.contains("-pprof"))
        .collect()
}

/// With `-pprof`, exactly one warning line names the flag and the address, the
/// content listener still serves, and nothing ever binds or connects to the
/// requested address.
#[test]
fn pprof_is_accepted_with_a_warning_and_no_listener() {
    // Starts a CLI server binary: hold a child-process slot.
    let _slot = vod::test_support::child_slot();
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    held.set_nonblocking(true).unwrap();
    let addr = held.local_addr().unwrap();
    // This listener is a control port, not a server port: it exists so that the
    // one connection it must never see (the server's) would be visible. A
    // foreign probe into it would look exactly like that connection, so keep the
    // prober away from it.
    vod::test_support::prober::ignore_port(addr.port());
    // The prober scans this process's listeners every 25 ms, so a probe can race
    // the bind above and be queued before `ignore_port` takes effect. The server
    // has not started yet, so nothing in the queue can be its connection: drop
    // what is there and leave the assertion below about the server only.
    while held.accept().is_ok() {}

    let server = Server::start(Some(&addr.to_string()));
    let response = server.get();
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    let stderr = server.stop();

    let lines = pprof_lines(&stderr);
    assert_eq!(lines.len(), 1, "pprof warning lines: {stderr}");
    assert!(
        lines[0].contains("profiling is not available in this build"),
        "{stderr}"
    );
    assert!(
        lines[0].contains(&addr.to_string()),
        "the warning names the address: {stderr}"
    );
    // Go's success line (`pprof on http://<addr>`) must never appear, and no
    // error from a bind attempt either.
    assert!(!stderr.contains("pprof on http://"), "{stderr}");
    assert!(!stderr.contains("pprof listen:"), "{stderr}");
    // The server never even connected to the address it was handed.
    assert!(
        held.accept().is_err(),
        "the server made a connection to the pprof address"
    );
}

/// Without `-pprof` the warning is absent: the line is tied to the flag, not to
/// every startup.
#[test]
fn no_pprof_flag_means_no_warning() {
    // Starts a CLI server binary: hold a child-process slot.
    let _slot = vod::test_support::child_slot();
    let server = Server::start(None);
    assert!(server.get().starts_with("HTTP/1.1 404"));
    let stderr = server.stop();
    assert!(pprof_lines(&stderr).is_empty(), "{stderr}");
}

/// The value is not validated or used: an unusable address is a warning, not a
/// startup failure, because no listener is ever asked for. Go would fail here
/// (`pprof listen: ...`); this build keeps serving and the warning says why.
#[test]
fn unusable_pprof_address_still_serves() {
    // Starts a CLI server binary: hold a child-process slot.
    let _slot = vod::test_support::child_slot();
    let server = Server::start(Some("not-an-address"));
    assert!(server.get().starts_with("HTTP/1.1 404"));
    let stderr = server.stop();
    let lines = pprof_lines(&stderr);
    assert_eq!(lines.len(), 1, "{stderr}");
    assert!(lines[0].contains("not-an-address"), "{stderr}");
}
