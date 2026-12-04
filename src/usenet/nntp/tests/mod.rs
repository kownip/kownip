// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/{pool,client,loopback}.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Pool and client behaviour against loopback NNTP servers.

mod client;
mod connection;
mod pool;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::connection::Endpoint;
use super::downloads::Downloads;
use super::metrics::{Metrics, Outcome, Reason, Workload};
use super::pool::{Pool, PoolConfig};
use super::{Client, ClientOptions, Provider, Secret};
use crate::usenet::testkit::LoopbackServer;

pub(crate) const ARTICLE_SIZE: usize = 16 * 1024;

/// A plain-TCP provider on `127.0.0.1:port`, keyed by its port.
pub(crate) fn provider(port: u16, priority: u32) -> Provider {
    Provider {
        key: port.to_string(),
        host: "127.0.0.1".to_owned(),
        port,
        tls: false,
        user: String::new(),
        secret: Secret::default(),
        max_connections: 2,
        min_connections: 0,
        priority,
        backup: false,
    }
}

pub(crate) fn options(depth: usize) -> ClientOptions {
    ClientOptions {
        pipeline_depth: depth,
        timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(5),
    }
}

/// A client over `providers` that records its metrics.
pub(crate) fn new_client(
    providers: impl IntoIterator<Item = Provider>,
    options: ClientOptions,
) -> (Client, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let client = Client::new(
        providers,
        options,
        Arc::clone(&recorder) as Arc<dyn Metrics>,
    )
    .expect("valid providers");
    (client, recorder)
}

/// One pool on its own, as a [`Client`] builds it.
pub(crate) fn pool(
    server: &LoopbackServer,
    max_connections: usize,
    pipeline_depth: usize,
    downloads: Arc<Downloads>,
) -> Pool {
    pool_with(
        server.addr().port(),
        PoolConfig {
            max_connections,
            pipeline_depth,
            idle_timeout: Duration::from_secs(5),
            min_connections: 0,
        },
        downloads,
    )
}

pub(crate) fn pool_with(port: u16, config: PoolConfig, downloads: Arc<Downloads>) -> Pool {
    let endpoint = Endpoint::new(&provider(port, 0), Duration::from_secs(5)).unwrap();
    Pool::new(endpoint, config, downloads).unwrap()
}

/// Position of an outcome in [`Recorder`] counts: retrieved, not found, cancelled, then
/// timeout, auth, network, protocol, corrupt, other.
pub(crate) const fn slot(outcome: Outcome) -> usize {
    match outcome {
        Outcome::Retrieved => 0,
        Outcome::NotFound => 1,
        Outcome::Cancelled => 2,
        Outcome::NotRetrieved(reason) => {
            3 + match reason {
                Reason::Timeout => 0,
                Reason::Auth => 1,
                Reason::Network => 2,
                Reason::Protocol => 3,
                Reason::Corrupt => 4,
                Reason::Other => 5,
            }
        }
    }
}

/// [`Metrics`] that keeps every count, for assertions.
#[derive(Default)]
pub(crate) struct Recorder {
    attempts: Mutex<HashMap<(String, Workload), [u64; 9]>>,
    bytes: Mutex<HashMap<String, u64>>,
    failed: Mutex<HashMap<(String, Workload), u64>>,
    connect_failures: Mutex<HashMap<String, u64>>,
    trips: Mutex<HashMap<String, u64>>,
    rescues: Mutex<Vec<(String, String, Outcome)>>,
}

impl Recorder {
    pub(crate) fn attempts(&self, provider: u16, workload: Workload) -> [u64; 9] {
        let key = (provider.to_string(), workload);
        self.attempts
            .lock()
            .unwrap()
            .get(&key)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn total(&self, provider: u16, workload: Workload) -> u64 {
        self.attempts(provider, workload).iter().sum()
    }

    pub(crate) fn bytes(&self, provider: u16) -> u64 {
        let bytes = self.bytes.lock().unwrap();
        bytes
            .get(&provider.to_string())
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn failed(&self, provider: u16, workload: Workload) -> u64 {
        let key = (provider.to_string(), workload);
        self.failed
            .lock()
            .unwrap()
            .get(&key)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn connect_failures(&self, provider: u16) -> u64 {
        let failures = self.connect_failures.lock().unwrap();
        failures
            .get(&provider.to_string())
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn trips(&self, provider: u16) -> u64 {
        let trips = self.trips.lock().unwrap();
        trips
            .get(&provider.to_string())
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn rescues(&self) -> Vec<(String, String, Outcome)> {
        self.rescues.lock().unwrap().clone()
    }
}

impl Metrics for Recorder {
    fn request(
        &self,
        provider: &str,
        workload: Workload,
        outcome: Outcome,
        bytes: u32,
        _took: Duration,
    ) {
        self.attempts
            .lock()
            .unwrap()
            .entry((provider.to_owned(), workload))
            .or_default()[slot(outcome)] += 1;
        *self
            .bytes
            .lock()
            .unwrap()
            .entry(provider.to_owned())
            .or_default() += u64::from(bytes);
    }

    fn failed(&self, provider: &str, workload: Workload) {
        *self
            .failed
            .lock()
            .unwrap()
            .entry((provider.to_owned(), workload))
            .or_default() += 1;
    }

    fn connect_failed(&self, provider: &str) {
        *self
            .connect_failures
            .lock()
            .unwrap()
            .entry(provider.to_owned())
            .or_default() += 1;
    }

    fn tripped(&self, provider: &str) {
        *self
            .trips
            .lock()
            .unwrap()
            .entry(provider.to_owned())
            .or_default() += 1;
    }

    fn rescued(&self, from: &str, to: &str, reason: Outcome) {
        self.rescues
            .lock()
            .unwrap()
            .push((from.to_owned(), to.to_owned(), reason));
    }
}

/// Waits up to `within` for `done`, checking every 10 ms; panics with `what` if it never
/// holds.
pub(crate) async fn eventually(within: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + within;
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "never happened: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
