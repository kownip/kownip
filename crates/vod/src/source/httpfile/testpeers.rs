//! Test-only peer attribution, and the foreign-traffic prober.
//!
//! A test double listens on a loopback port, which is a machine-wide resource:
//! VS Code helpers, the T3 Code app and other local tools dial newly opened
//! localhost ports with `GET /` to detect dev servers, and a concurrent client
//! can even be handed the same port number after the kernel recycles it. Nothing
//! in an accept, a request head or a TLS ClientHello says whose connection it
//! is, so a bare count of `accept`, `hit` or `handshake` is a property of the
//! *machine*, not of the client under test.
//!
//! Every double therefore records, for each connection it accepts, the peer that
//! opened it and what that peer sent (a [`Recorded`] in a [`Log`]). A test then
//! asks for the connections belonging to *its* client, a [`Client`]:
//!
//! - a child client writes the local address of every connection it makes to
//!   `$VOD_PROXY_CHILD_DIAL_TRACE` -- both routes report, the raw transport's
//!   dialler and the `reqwest` connector layer (`tracedial`) -- and the parent
//!   reads that trace, [`Client::child`];
//! - an in-process client (a test calling `open` directly) dials from a socket
//!   in this process's own file-descriptor table, which no foreign connection
//!   can be, read with [`Client::in_process`].
//!
//! A count is attributed only to one of those; anything else is foreign, is
//! reported in the failure messages and is never counted.
//!
//! `VOD_TEST_FOREIGN_PROBER=1` starts a child process that probes every listener
//! this process opens with the request a local dev-server detector sends (and a
//! real TLS ClientHello variant), so a test that still counts a connection it
//! cannot attribute fails instead of passing by luck. The prober itself lives in
//! `crate::test_support::prober`, so the CLI integration tests start the same one
//! over their server children's ports.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Monotonic sequence for every record any double makes, so a client is only
/// credited with connections recorded before it was identified.
///
/// The kernel recycles local port numbers: a child that exits frees the port its
/// socket used, and the next client in the same test can be handed the same
/// number for a connection to the same double. Filtering by peer address alone
/// would then credit one client with the other's connection, so a [`Client`]
/// also carries the sequence at which it was created and never matches a later
/// record.
static SEQ: AtomicU64 = AtomicU64::new(0);

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst)
}

/// Who a recorded connection may be attributed to: the client under test.
///
/// A child client is credited with two kinds of connection: the ones it dialled
/// itself (the local addresses it reported) and the ones a test double of this
/// process opened *on its behalf* -- a proxy's upstream socket, a SOCKS server's
/// tunnel, a TLS proxy's connection to the origin. The second kind is only ever
/// opened in response to the child's request, and no other client of this test
/// runs at that moment, so it is part of the same chain.
#[derive(Clone, Debug)]
pub(super) struct Client {
    /// The local addresses a child client reported dialling from.
    child: Vec<SocketAddr>,
    /// Whether the client under test runs in this test process.
    in_process: bool,
    /// Records made at or after this point are not this client's: they happened
    /// after the client reported its sockets, so they belong to a later run
    /// (which can reuse one of its local port numbers).
    before: u64,
}

impl Client {
    fn new(child: Vec<SocketAddr>, in_process: bool) -> Client {
        Client {
            child,
            in_process,
            before: next_seq(),
        }
    }

    /// A child process client, identified by the local addresses it reported.
    pub(super) fn child(peers: impl IntoIterator<Item = SocketAddr>) -> Client {
        Client::new(peers.into_iter().collect(), false)
    }

    /// A client that runs in this process: its connections come from sockets in
    /// our own descriptor table.
    pub(super) fn in_process() -> Client {
        Client::new(Vec::new(), true)
    }

    pub(super) fn describes<T>(&self, record: &Recorded<T>) -> bool {
        if record.seq >= self.before {
            return false;
        }
        if self.in_process {
            return record.own;
        }
        if record.own {
            // A relay of this process (a proxy's upstream socket, a SOCKS
            // tunnel) opened this one for the child.
            return true;
        }
        let Some(peer) = record.peer.parse::<SocketAddr>().ok().map(canonical) else {
            return false;
        };
        self.child.iter().any(|p| canonical(*p) == peer)
    }
}

/// A peer address in its one comparable form: an IPv4-mapped IPv6 address is
/// the IPv4 one the kernel reports on the other side (`[::ffff:127.0.0.1]:P` and
/// `127.0.0.1:P` are the same connection).
fn canonical(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(std::net::IpAddr::V4(v4), v6.port()),
            None => addr,
        },
        _ => addr,
    }
}

/// One thing a test double received, and the peer that sent it.
#[derive(Clone, Debug)]
pub(super) struct Recorded<T> {
    pub peer: String,
    /// Whether the peer is a socket owned by this test process.
    pub own: bool,
    /// When this was recorded, for [`Client`]'s upper bound.
    pub seq: u64,
    pub hit: T,
}

/// An append-only log of what a test double received, tagged with the peer that
/// sent it.
///
/// One mutex holds the whole record, so the peer and the payload can never drift
/// apart (three parallel vectors pushed from serving threads could interleave).
pub(super) struct Log<T> {
    inner: Arc<Mutex<Vec<Recorded<T>>>>,
}

impl<T> Clone for Log<T> {
    fn clone(&self) -> Log<T> {
        Log {
            inner: self.inner.clone(),
        }
    }
}

impl<T> Default for Log<T> {
    fn default() -> Log<T> {
        Log::new()
    }
}

impl<T> Log<T> {
    pub(super) fn new() -> Log<T> {
        Log {
            inner: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub(super) fn push(&self, peer: &str, own: bool, hit: T) {
        let seq = next_seq();
        self.inner.lock().unwrap().push(Recorded {
            peer: peer.to_string(),
            own,
            seq,
            hit,
        });
    }

    /// Everything recorded, whoever sent it. Diagnostics only.
    pub(super) fn len(&self) -> usize {
        self.inner.lock().unwrap().len()
    }

    pub(super) fn clear(&self) {
        self.inner.lock().unwrap().clear();
    }
}

impl<T: Clone> Log<T> {
    /// Everything recorded, whoever sent it. Diagnostics only.
    pub(super) fn all(&self) -> Vec<Recorded<T>> {
        self.inner.lock().unwrap().clone()
    }

    /// What the client under test sent, in arrival order.
    pub(super) fn for_client(&self, client: &Client) -> Vec<T> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .filter(|r| client.describes(r))
            .map(|r| r.hit.clone())
            .collect()
    }

    pub(super) fn count_for(&self, client: &Client) -> usize {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .filter(|r| client.describes(r))
            .count()
    }

    /// What reached this double from anyone else. Never asserted on; reported in
    /// failure messages so a strict count that fails can name the traffic it
    /// refused to attribute.
    pub(super) fn foreign(&self, client: &Client) -> Vec<Recorded<T>> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !client.describes(r))
            .cloned()
            .collect()
    }

    /// `hit`s whose payload satisfies `keep`, whoever sent them. Used for a Go
    /// oracle child, which cannot report its sockets: a request carrying a
    /// marker unique to this test's own resources could only have been made for
    /// this test, while a foreign probe's `GET /` carries none.
    pub(super) fn matching(&self, keep: impl Fn(&T) -> bool) -> Vec<T> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .filter(|r| keep(&r.hit))
            .map(|r| r.hit.clone())
            .collect()
    }

    /// What `client` sent from index `at` on, for a run whose start was
    /// snapshotted with [`Log::len`].
    pub(super) fn since_for(&self, at: usize, client: &Client) -> Vec<T> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .skip(at)
            .filter(|r| client.describes(r))
            .map(|r| r.hit.clone())
            .collect()
    }

    /// What anyone sent from index `at` on whose payload satisfies `keep`.
    pub(super) fn since_matching(&self, at: usize, keep: impl Fn(&T) -> bool) -> Vec<T> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .skip(at)
            .filter(|r| keep(&r.hit))
            .map(|r| r.hit.clone())
            .collect()
    }

    /// Peers recorded from index `at` on, for failure messages.
    pub(super) fn peers_since(&self, at: usize) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .iter()
            .skip(at)
            .map(|r| r.peer.clone())
            .collect()
    }
}

/// Strings that identify a request as one made for this test's own resources.
///
/// A Go oracle child cannot report which sockets it dialled from, so its phase
/// attributes by content instead: every request it makes for the test's URLs
/// carries the origin's port (an absolute-form target or a `CONNECT` authority)
/// or the target path it was asked for, while a local tool probing the port sends
/// `GET /` -- a bare origin-form target that carries neither. This is never used
/// for a client that reports its peers.
#[derive(Clone, Debug, Default)]
pub(super) struct Markers {
    needles: Vec<String>,
}

impl Markers {
    pub(super) fn new() -> Markers {
        Markers::default()
    }

    /// An origin, proxy or tunnel port this test opened.
    pub(super) fn port(mut self, port: u16) -> Markers {
        self.needles.push(format!(":{port}"));
        self
    }

    /// A request target this test asked for.
    pub(super) fn path(mut self, path: &str) -> Markers {
        self.needles.push(path.to_string());
        self
    }

    /// Any other string only this test's traffic carries.
    pub(super) fn text(mut self, text: &str) -> Markers {
        self.needles.push(text.to_string());
        self
    }

    pub(super) fn names(&self, text: &str) -> bool {
        self.needles.iter().any(|needle| text.contains(needle))
    }
}

/// Whether `peer` is a socket this process owns (an in-process client).
pub(super) fn peer_is_own(peer: &SocketAddr) -> bool {
    crate::test_support::peer_is_own(peer)
}

/// Start the foreign-traffic prober once per test process, if it was asked for.
///
/// Called by every test double as it starts; a no-op after the first call and
/// unless `VOD_TEST_FOREIGN_PROBER` is set. The prober itself lives in
/// `crate::test_support` so the CLI integration tests can start the same one over
/// their server children's ports.
pub(super) fn ensure_prober() {
    crate::test_support::prober::ensure_foreign_prober(PROBER_CHILD_TEST);
}

/// This binary's hidden prober child, re-executed by
/// [`crate::test_support::prober::ensure_foreign_prober`].
const PROBER_CHILD_TEST: &str = "source::httpfile::testpeers::foreign_prober_child";

#[test]
fn foreign_prober_child() {
    crate::test_support::prober::foreign_prober_child();
}
