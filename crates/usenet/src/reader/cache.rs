// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/stream/src/cache.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Segment cache shared by every reader: decoded bodies by message-id in memory, and one
//! fetch in flight per article that concurrent readers join instead of repeating.

use std::collections::HashMap;
use std::hash::RandomState;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use futures_util::future::{BoxFuture, FutureExt, Shared, WeakShared};
use quick_cache::sync::DefaultLifecycle;
use quick_cache::{OptionsBuilder, Weighter};
use tokio::sync::watch;

use crate::nntp::{BodyOpts, Client, Error, Progress, Stage, Workload};

/// Typical article size, to size the cache's index up front.
const TYPICAL_SEGMENT: u64 = 700 * 1024;

pub(super) type Body = Result<Bytes, Arc<Error>>;
type Flight = Shared<BoxFuture<'static, Body>>;

pub(super) enum FlightLookup {
    Hit(Bytes),
    Join(Flight, watch::Receiver<Stage>),
    Start(Flight),
}

#[derive(Clone)]
struct ByLength;

impl Weighter<Arc<str>, Bytes> for ByLength {
    fn weight(&self, _: &Arc<str>, data: &Bytes) -> u64 {
        (data.len() as u64).max(1)
    }
}

type Memory = quick_cache::sync::Cache<
    Arc<str>,
    Bytes,
    ByLength,
    RandomState,
    DefaultLifecycle<Arc<str>, Bytes>,
>;

/// Decoded bodies shared by readers, bounded by bytes.
pub struct Cache {
    memory: Memory,
    inflight: Mutex<Inflight>,
    memory_hits: AtomicU64,
    joined: AtomicU64,
    misses: AtomicU64,
    bytes_served: AtomicU64,
}

#[derive(Default)]
struct Inflight {
    generation: u64,
    /// Weak, so a fetch every reader abandoned is dropped (and its request cancelled).
    flights: HashMap<Arc<str>, WeakFlight>,
}

struct WeakFlight {
    generation: u64,
    flight: WeakShared<BoxFuture<'static, Body>>,
    stage: watch::Receiver<Stage>,
    workload: Workload,
}

/// Counters since start, and what the cache holds now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub memory_bytes: u64,
    pub memory_capacity: u64,
    pub memory_items: u64,
    pub memory_hits: u64,
    /// Segments taken from a fetch another reader already had in flight.
    pub joined: u64,
    /// Segments fetched from providers.
    pub misses: u64,
    /// Bytes served without a provider request of their own.
    pub bytes_served: u64,
}

impl Cache {
    #[must_use]
    pub fn new(capacity: u64) -> Self {
        let options = OptionsBuilder::new()
            .shards(4)
            .estimated_items_capacity(
                usize::try_from(capacity / TYPICAL_SEGMENT).unwrap_or(usize::MAX) + 16,
            )
            .weight_capacity(capacity)
            .build()
            .expect("both required options are set");
        Self {
            memory: Memory::with_options(
                options,
                ByLength,
                RandomState::new(),
                DefaultLifecycle::default(),
            ),
            inflight: Mutex::default(),
            memory_hits: AtomicU64::new(0),
            joined: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            bytes_served: AtomicU64::new(0),
        }
    }

    /// Changes the byte bound; a smaller one evicts at once.
    pub fn set_capacity(&self, capacity: u64) {
        self.memory.set_capacity(capacity);
    }

    /// Keeps a decoded body for later readers.
    pub fn insert(&self, message_id: &str, data: Bytes) {
        self.memory.insert(message_id.into(), data);
    }

    #[must_use]
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            memory_bytes: self.memory.weight(),
            memory_capacity: self.memory.capacity(),
            memory_items: self.memory.len() as u64,
            memory_hits: self.memory_hits.load(Ordering::Relaxed),
            joined: self.joined.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            bytes_served: self.bytes_served.load(Ordering::Relaxed),
        }
    }

    /// The article's body from memory, another reader's fetch in flight, or providers.
    /// Only a fetch this call starts sends to `progress`; a joined one forwards the
    /// leader's stages to `stage`.
    pub(super) async fn body(
        self: &Arc<Self>,
        client: &Arc<Client>,
        message_id: &str,
        workload: Workload,
        begin: Option<u64>,
        stage: Option<Arc<watch::Sender<Stage>>>,
        progress: Option<Progress>,
    ) -> Body {
        if let Some(data) = self.memory.get(message_id) {
            self.served(&self.memory_hits, &data);
            return Ok(data);
        }
        let (flight, mut leader) =
            match self.flight(client, message_id, workload, begin, stage.clone(), progress) {
                FlightLookup::Hit(data) => return Ok(data),
                FlightLookup::Start(flight) => return flight.await,
                FlightLookup::Join(flight, leader) => (flight, leader),
            };
        let forward = async {
            if let Some(stage) = &stage {
                loop {
                    stage.send_replace(*leader.borrow_and_update());
                    if leader.changed().await.is_err() {
                        break;
                    }
                }
            }
            std::future::pending::<()>().await;
        };
        let data = tokio::select! {
            data = flight => data?,
            () = forward => unreachable!("forwarding never ends on its own"),
        };
        self.served(&self.joined, &data);
        Ok(data)
    }

    /// Races a slow fetch from providers outside any shared flight, keeping the result.
    pub(super) async fn hedge(
        &self,
        client: &Client,
        message_id: &str,
        workload: Workload,
        begin: Option<u64>,
    ) -> Body {
        self.misses.fetch_add(1, Ordering::Relaxed);
        let opts = BodyOpts {
            begin,
            ..BodyOpts::default()
        };
        let body = client.provider_hedge(message_id, workload, opts).await;
        let data = body.map_err(Arc::new)?.data;
        self.insert(message_id, data.clone());
        Ok(data)
    }

    fn served(&self, counter: &AtomicU64, data: &Bytes) {
        counter.fetch_add(1, Ordering::Relaxed);
        self.bytes_served
            .fetch_add(data.len() as u64, Ordering::Relaxed);
    }

    /// The fetch in flight for `message_id`, a memory hit when another fetch
    /// landed after the unlocked check in `body`, or a newly started fetch.
    /// A fetch is joined only when it started at least as urgent as `workload`:
    /// playback never waits behind a health check's admission.
    pub(super) fn flight(
        self: &Arc<Self>,
        client: &Arc<Client>,
        message_id: &str,
        workload: Workload,
        begin: Option<u64>,
        stage: Option<Arc<watch::Sender<Stage>>>,
        progress: Option<Progress>,
    ) -> FlightLookup {
        let mut inflight = self.inflight.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((flight, leader)) = inflight
            .flights
            .get(message_id)
            .filter(|running| running.workload.lane() <= workload.lane())
            .and_then(|running| Some((running.flight.upgrade()?, running.stage.clone())))
        {
            return FlightLookup::Join(flight, leader);
        }
        // Re-check memory under `inflight.lock()`: another fetch may have inserted
        // the body and dropped `Landing` after the unlocked check in `body()`.
        if let Some(data) = self.memory.get(message_id) {
            self.served(&self.memory_hits, &data);
            return FlightLookup::Hit(data);
        }
        inflight.generation += 1;
        let generation = inflight.generation;
        let stage = stage.unwrap_or_else(|| Arc::new(watch::channel(Stage::Queued).0));
        let leader = stage.subscribe();
        let landing = Landing {
            cache: Arc::downgrade(self),
            key: message_id.into(),
            generation,
        };
        let (cache, client) = (Arc::clone(self), Arc::clone(client));
        let flight = async move {
            cache.misses.fetch_add(1, Ordering::Relaxed);
            let opts = BodyOpts {
                begin,
                size: None,
                progress,
                stage: Some(stage),
            };
            let body = client
                .provider_body_with(&landing.key, workload, opts)
                .await
                .map_err(Arc::new)
                .map(|body| body.data);
            if let Ok(data) = &body {
                cache.insert(&landing.key, data.clone());
            }
            drop(landing);
            body
        }
        .boxed()
        .shared();
        if let Some(weak) = flight.downgrade() {
            inflight.flights.insert(
                message_id.into(),
                WeakFlight {
                    generation,
                    flight: weak,
                    stage: leader,
                    workload,
                },
            );
        }
        FlightLookup::Start(flight)
    }
}

/// Removes its flight from the in-flight map when the fetch ends or every reader
/// waiting on it has gone.
struct Landing {
    cache: std::sync::Weak<Cache>,
    key: Arc<str>,
    generation: u64,
}

impl Drop for Landing {
    fn drop(&mut self) {
        let Some(cache) = self.cache.upgrade() else {
            return;
        };
        let mut inflight = cache
            .inflight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if inflight
            .flights
            .get(&self.key)
            .is_some_and(|running| running.generation == self.generation)
        {
            inflight.flights.remove(&self.key);
        }
    }
}
