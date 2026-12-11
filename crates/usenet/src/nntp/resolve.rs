// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/resolve.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Combines lookups of one host name that overlap in time. Nothing is kept after a
//! lookup ends, so the system resolver still decides how long an answer lives.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;

// Whole addresses, not IPs: IPv6 link-local answers carry a scope id.
type Outcome = Result<Arc<[SocketAddr]>, (io::ErrorKind, String)>;
type Slot = watch::Receiver<Option<Outcome>>;
type Map = Arc<Mutex<HashMap<String, (Slot, Instant)>>>;

/// How long new callers join a pending lookup before starting their own.
const MAX_AGE: Duration = Duration::from_secs(5);

/// Lookups for provider connects, shared by the whole process.
pub(crate) static PROVIDERS: LazyLock<Lookups> = LazyLock::new(Lookups::default);

/// The system resolver, as [`Lookups::resolve`] calls it.
pub(crate) async fn system(host: String) -> io::Result<Vec<SocketAddr>> {
    Ok(tokio::net::lookup_host((host.as_str(), 0)).await?.collect())
}

/// Lookups in flight, by host name.
// ponytail: a resolver call that never returns still holds its blocking thread; past
// `MAX_AGE` new callers only stop waiting on it. Upgrade path: a resolver with its own
// timeout (e.g. an async DNS client) instead of the system's blocking call.
#[derive(Default)]
pub(crate) struct Lookups {
    map: Map,
}

/// Removes a lookup's entry when its task ends, even if it never ran, unless a newer
/// lookup has replaced it.
struct Remove {
    map: Map,
    host: String,
    slot: Slot,
}

impl Drop for Remove {
    fn drop(&mut self) {
        let mut map = lock(&self.map);
        if map
            .get(&self.host)
            .is_some_and(|(slot, _)| slot.same_channel(&self.slot))
        {
            map.remove(&self.host);
        }
    }
}

fn lock(map: &Map) -> std::sync::MutexGuard<'_, HashMap<String, (Slot, Instant)>> {
    map.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lookups {
    /// Resolves `host` with `lookup`, sharing the answer with every caller whose call
    /// overlaps. Callers set their own port; each one waits only as long as it is polled.
    pub(crate) async fn resolve<L, F>(
        &self,
        host: &str,
        port: u16,
        lookup: L,
    ) -> io::Result<Vec<SocketAddr>>
    where
        L: Fn(String) -> F,
        F: Future<Output = io::Result<Vec<SocketAddr>>> + Send + 'static,
    {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![SocketAddr::new(ip, port)]);
        }
        let slot = self.join(host, &lookup);
        wait(slot, host, port, lookup).await
    }

    /// Subscribes to `host`'s lookup in flight, or starts one when there is none or it
    /// is older than [`MAX_AGE`].
    fn join<L, F>(&self, host: &str, lookup: &L) -> Slot
    where
        L: Fn(String) -> F,
        F: Future<Output = io::Result<Vec<SocketAddr>>> + Send + 'static,
    {
        let mut map = lock(&self.map);
        if let Some((slot, _)) = map
            .get(host)
            .filter(|(_, started)| started.elapsed() < MAX_AGE)
        {
            return slot.clone();
        }
        let (tx, slot) = watch::channel(None);
        map.insert(host.to_owned(), (slot.clone(), Instant::now()));
        drop(map);
        // Built before the spawn, so the entry goes even if the task is dropped unpolled.
        let remove = Remove {
            map: Arc::clone(&self.map),
            host: host.to_owned(),
            slot: slot.clone(),
        };
        let resolving = lookup(host.to_owned());
        tokio::spawn(async move {
            let started = Instant::now();
            let outcome = resolving
                .await
                .map(Arc::from)
                .map_err(|error| (error.kind(), error.to_string()));
            tracing::debug!(
                host = remove.host.as_str(),
                ms = started.elapsed().as_millis(),
                ok = outcome.is_ok(),
                "provider address lookup"
            );
            tx.send_replace(Some(outcome));
        });
        slot
    }
}

/// Waits for `slot`'s answer; looks up directly if its task ended without one.
async fn wait<L, F>(mut slot: Slot, host: &str, port: u16, lookup: L) -> io::Result<Vec<SocketAddr>>
where
    L: Fn(String) -> F,
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    // `wait_for` checks the stored value before it reports a closed channel.
    let answer = slot
        .wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|v| v.clone());
    let addrs = match answer {
        Some(Ok(addrs)) => addrs,
        Some(Err((kind, message))) => return Err(io::Error::new(kind, message)),
        None => lookup(host.to_owned()).await?.into(),
    };
    Ok(addrs
        .iter()
        .map(|&(mut addr)| {
            addr.set_port(port);
            addr
        })
        .collect())
}
