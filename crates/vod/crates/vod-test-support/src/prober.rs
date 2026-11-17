//! The foreign-traffic prober: inject what a local tool sends to a new port.
//!
//! Every test that listens on a loopback port -- or starts a server on one --
//! shares that port with the machine. VS Code helpers and the T3 Code app dial
//! newly opened localhost ports with `GET / HTTP/1.1` to detect dev servers, and
//! a TLS probe sends a ClientHello with no request behind it. Those requests are
//! a property of the machine, not of the client under test, so a test that counts
//! server log lines, hook events or requests has to attribute them (see
//! [`crate::requestlog`]) instead of counting totals.
//!
//! This module makes that traffic deterministic when `VOD_TEST_FOREIGN_PROBER=1`:
//! [`ensure_foreign_prober`] starts one child process per test binary, and a
//! watcher thread sends it the address of every listener this process opens, plus
//! every port a test registered with [`probe_port`] (the CLI tests' server
//! children listen in another process, so their ports have to be named). The
//! child probes each address a few times, in a loop, so the traffic lands inside
//! the test's assertion windows instead of only before its client connects.
//!
//! The probes come from a **child process on purpose**. The attribution helpers
//! credit an in-process client by its own sockets -- a connection from this
//! process would be attributed, which is exactly what the prober must not be.
//!
//! The child is this test binary re-executed with a test filter, so each test
//! binary that wants the prober declares one hidden test that calls
//! [`foreign_prober_child`] and passes its name to [`ensure_foreign_prober`].

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How many times one address is probed.
///
/// A listener that outlives its probes may be replaced by a recycled port
/// number, which then deserves its own probes, so the count is per live
/// address.
const PROBES_PER_ADDRESS: usize = 8;

/// What the prober does between rounds. Eight rounds cover ~200 ms, which spans
/// the whole "server started, then the test makes its requests" window of the
/// CLI tests, so a count taken at the end of a test always has to face foreign
/// traffic.
const ROUND: Duration = Duration::from_millis(25);

/// The environment variable that turns the prober on.
pub const PROBER_ENV: &str = "VOD_TEST_FOREIGN_PROBER";

/// The environment variable that marks the child (set by the spawn below).
const PROBER_CHILD_ENV: &str = "VOD_TEST_FOREIGN_PROBER_CHILD";

/// Ports the child listens on outside this process (a CLI server child), which
/// the descriptor scan cannot see.
fn registered_ports() -> &'static Mutex<Vec<u16>> {
    static PORTS: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    PORTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Ports the prober must leave alone: a control listener whose whole meaning is
/// "nobody connected here", where a probe would be indistinguishable from the
/// connection the test is looking for.
fn ignored_ports() -> &'static Mutex<Vec<u16>> {
    static IGNORED: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    IGNORED.get_or_init(|| Mutex::new(Vec::new()))
}

/// The addresses the probe child has finished probing, as it reports them.
fn probed() -> &'static Mutex<Vec<String>> {
    static PROBED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    PROBED.get_or_init(|| Mutex::new(Vec::new()))
}

/// Whether the prober is running in this process.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// How long [`probe_port`] waits for the child to confirm a probe.
///
/// The wait is a best effort, not an assertion: attribution is what makes a
/// count correct, and a probe that never lands only makes the test weaker, not
/// wrong. Twenty seconds is far above a probe child's startup on a loaded
/// machine and still bounded.
const PROBE_CONFIRMATION_WAIT: Duration = Duration::from_secs(20);

/// Whether the prober was asked for (`VOD_TEST_FOREIGN_PROBER` set to anything
/// but empty or `0`).
pub fn foreign_prober_enabled() -> bool {
    std::env::var(PROBER_ENV)
        .map(|value| !value.is_empty() && value != "0")
        .unwrap_or(false)
}

/// Start the foreign-traffic prober for this test binary, once, if it was asked
/// for.
///
/// `child_filter` is the exact name of this binary's hidden prober test (the
/// test that calls [`foreign_prober_child`]); the binary is re-executed with
/// that filter. A no-op after the first call and unless [`PROBER_ENV`] is set,
/// so a test double or a server helper can call it as it starts. Returns whether
/// the prober is running.
#[track_caller]
pub fn ensure_foreign_prober(child_filter: &str) -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| {
        if !foreign_prober_enabled() {
            return false;
        }
        let Some(mut child) = spawn_prober_child(child_filter) else {
            eprintln!(
                "foreign prober: could not start the probe child; \
                 no foreign traffic will be injected"
            );
            return false;
        };
        RUNNING.store(true, Ordering::SeqCst);
        // The child confirms each address it probed on stdout, so a test that
        // registered a port can wait for its probe to land instead of hoping.
        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if let Some(addr) = line.strip_prefix("probed ") {
                        lock(probed()).push(addr.trim().to_string());
                    }
                }
            });
        }
        std::thread::spawn(move || {
            let mut rounds: HashMap<String, usize> = HashMap::new();
            loop {
                let live: Vec<String> = probe_targets()
                    .into_iter()
                    .map(|addr| addr.to_string())
                    .collect();
                // A listener that went away may be replaced by a recycled port
                // number, which then deserves its own probes; a registered port
                // stays registered for the process.
                rounds.retain(|addr, _| live.iter().any(|live| live == addr));
                for addr in &live {
                    let count = rounds.entry(addr.clone()).or_insert(0);
                    if *count >= PROBES_PER_ADDRESS {
                        continue;
                    }
                    *count += 1;
                    let Some(stdin) = child.stdin.as_mut() else {
                        return;
                    };
                    use std::io::Write;
                    if writeln!(stdin, "{addr}").is_err() || stdin.flush().is_err() {
                        // The probe child is gone; nothing more can be injected.
                        return;
                    }
                }
                std::thread::sleep(ROUND);
            }
        });
        true
    })
}

/// Probe `port` on the loopback address as well, for a server that listens in
/// another process (the CLI tests' server children).
///
/// Takes effect only when the prober is running, so a test can call it
/// unconditionally. The port stays registered for the rest of the process, and
/// the prober stops after [`PROBES_PER_ADDRESS`] rounds like any other address.
/// Waits (bounded) for the first probe to land, so the traffic is in the
/// server's log before the test reads it.
pub fn probe_port(port: u16) {
    {
        let mut ports = lock(registered_ports());
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    if !RUNNING.load(Ordering::SeqCst) {
        return;
    }
    let addr = format!("127.0.0.1:{port}");
    let started = Instant::now();
    while !lock(probed()).contains(&addr) {
        if Instant::now().duration_since(started) > PROBE_CONFIRMATION_WAIT {
            eprintln!("foreign prober: never confirmed a probe of {addr}");
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Keep the prober off `port`.
///
/// For a control listener: a port the test holds for itself to prove that
/// nothing else connects there (`-pprof`'s address). A probe would arrive on
/// exactly that listener, indistinguishable from the connection under test, so
/// the only honest answer is not to send one. Every port a *server* is started
/// on is probed; this is not a general escape hatch for a count that should be
/// attributed instead.
pub fn ignore_port(port: u16) {
    let mut ignored = lock(ignored_ports());
    if !ignored.contains(&port) {
        ignored.push(port);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The addresses a local dev-server detector dials: every listener this process
/// opened, plus every port a test registered, minus the control ports a test
/// asked the prober to leave alone.
fn probe_targets() -> Vec<SocketAddr> {
    let ignored = lock(ignored_ports()).clone();
    let mut out = Vec::new();
    for addr in crate::listening_addrs() {
        let target = match (addr.ip(), addr) {
            (IpAddr::V4(ip), SocketAddr::V4(v4)) if ip.is_unspecified() => {
                SocketAddr::from(([127, 0, 0, 1], v4.port()))
            }
            (IpAddr::V6(ip), SocketAddr::V6(v6)) if ip.is_unspecified() => {
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), v6.port())
            }
            _ => addr,
        };
        out.push(target);
    }
    for port in lock(registered_ports()).iter().copied() {
        out.push(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    out.retain(|addr| !ignored.contains(&addr.port()));
    out.sort();
    out.dedup();
    out
}

/// Spawn this test binary as the prober child, so the probes come from another
/// process.
fn spawn_prober_child(child_filter: &str) -> Option<std::process::Child> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().ok()?;
    Command::new(exe)
        // `--nocapture` so the child's confirmations reach the pipe instead of
        // libtest's capture buffer.
        .args([child_filter, "--exact", "--test-threads=1", "--nocapture"])
        .env(PROBER_CHILD_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// The prober child: read one listener address per line and probe it with what
/// a local tool sends to a newly opened port -- a plain `GET /` and a real TLS
/// ClientHello.
///
/// Call this from exactly one `#[test]` per test binary; it does nothing unless
/// [`ensure_foreign_prober`] spawned this process as the child.
pub fn foreign_prober_child() {
    use std::io::BufRead;
    if std::env::var_os(PROBER_CHILD_ENV).is_none() {
        return;
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(addr) = line.trim().parse::<SocketAddr>() else {
            continue;
        };
        probe_plain(addr);
        probe_tls(addr);
        // Tell the parent this address is done, so a test that registered it can
        // stop waiting. Straight to the descriptor: libtest's capture would
        // swallow `println!` even with `--nocapture` off.
        let mut out = std::io::stdout();
        let _ = std::io::Write::write_all(&mut out, format!("probed {addr}\n").as_bytes());
        let _ = std::io::Write::flush(&mut out);
    }
}

fn connect_probe(addr: SocketAddr) -> Option<TcpStream> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    Some(stream)
}

/// What VS Code helpers and the T3 Code app send to a newly opened port.
fn probe_plain(addr: SocketAddr) {
    use std::io::Write;
    let Some(mut stream) = connect_probe(addr) else {
        return;
    };
    let port = addr.port();
    let _ =
        stream.write_all(format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// A real TLS ClientHello: the variant that reaches a TLS origin's handshake
/// counter with no request behind it.
fn probe_tls(addr: SocketAddr) {
    use std::io::Write;
    let Some(mut stream) = connect_probe(addr) else {
        return;
    };
    static PROVIDER: OnceLock<()> = OnceLock::new();
    PROVIDER.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let roots = rustls::RootCertStore::empty();
    let config = std::sync::Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let name = match rustls::pki_types::ServerName::try_from("localhost") {
        Ok(name) => name,
        Err(_) => return,
    };
    let Ok(mut conn) = rustls::ClientConnection::new(config, name) else {
        return;
    };
    while conn.wants_write() {
        if conn.write_tls(&mut stream).is_err() {
            return;
        }
    }
    let _ = stream.flush();
    let _ = std::io::Read::read(&mut stream, &mut [0u8; 1]);
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
