// Outcome and workload types derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/stats.rs and crates/core/src/trace.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! What the client tells moss about its requests: [`Metrics`], implemented by moss.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::Error;

/// Who asked. Also the admission order when request slots run short: a freed slot goes
/// to the most urgent waiting workload first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Workload {
    /// Playback and other reads a person waits on.
    Stream,
    /// Short reads that inspect a file (a media probe, an archive header).
    Probe,
    /// The download queue.
    Queue,
    /// Health checks.
    Health,
}

impl Workload {
    /// Most urgent first.
    pub const ALL: [Self; 4] = [Self::Stream, Self::Probe, Self::Queue, Self::Health];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Probe => "probe",
            Self::Queue => "queue",
            Self::Health => "health",
        }
    }

    /// Position in [`ALL`](Self::ALL).
    pub(crate) const fn lane(self) -> usize {
        self as usize
    }

    /// A person waits on it: admission waits are bounded and a new connection may take
    /// the slot background work leaves free.
    pub(crate) const fn interactive(self) -> bool {
        matches!(self, Self::Stream | Self::Probe)
    }
}

/// Why a request got no article.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    Timeout,
    Auth,
    Network,
    Protocol,
    /// The provider sent the article damaged (bad yEnc or CRC, another part).
    Corrupt,
    Other,
}

/// How one request to one provider ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    Retrieved,
    /// The provider answered that it lacks the article.
    NotFound,
    /// The caller stopped waiting; the connection drained the reply.
    Cancelled,
    NotRetrieved(Reason),
}

impl Outcome {
    /// How a request that got `error` ended.
    pub(crate) const fn of(error: &Error) -> Self {
        let reason = match error {
            Error::NotFound => return Self::NotFound,
            Error::Timeout => Reason::Timeout,
            Error::AuthRejected { .. } => Reason::Auth,
            Error::Io(_) | Error::Closed | Error::Tls(_) => Reason::Network,
            Error::Protocol | Error::Status { .. } => Reason::Protocol,
            Error::Yenc(_) | Error::CrcMismatch { .. } | Error::TooLarge => Reason::Corrupt,
            Error::Unavailable | Error::InvalidArgument(_) | Error::Repair(_) => Reason::Other,
        };
        Self::NotRetrieved(reason)
    }
}

/// Receives the client's counters. Every method defaults to doing nothing, so moss
/// implements only what it shows. `provider` is [`Provider::key`](super::Provider::key).
/// Called on the request path: implementations must not block.
pub trait Metrics: Send + Sync {
    /// One request to one provider ended; `bytes` decoded, `took` from dispatch to end.
    fn request(
        &self,
        _provider: &str,
        _workload: Workload,
        _outcome: Outcome,
        _bytes: u32,
        _took: Duration,
    ) {
    }

    /// A request failed for its caller after every provider, ending on this provider's
    /// error. Missing articles are not counted.
    fn failed(&self, _provider: &str, _workload: Workload) {}

    /// A connect failed, background ones included.
    fn connect_failed(&self, _provider: &str) {}

    /// The provider's circuit breaker opened.
    fn tripped(&self, _provider: &str) {}

    /// Provider `to` served an article after `from` missed or failed it.
    fn rescued(&self, _from: &str, _to: &str, _reason: Outcome) {}
}

/// [`Metrics`] that counts nothing.
pub struct NoMetrics;

impl Metrics for NoMetrics {}

/// One provider's view of the client's [`Metrics`].
#[derive(Clone)]
pub(crate) struct Meter {
    key: Arc<str>,
    metrics: Arc<dyn Metrics>,
}

impl Meter {
    pub(crate) fn new(key: &str, metrics: Arc<dyn Metrics>) -> Self {
        Self {
            key: key.into(),
            metrics,
        }
    }

    pub(crate) fn none() -> Self {
        Self::new("", Arc::new(NoMetrics))
    }

    pub(crate) fn request(&self, workload: Workload, outcome: Outcome, bytes: u32, took: Duration) {
        self.metrics
            .request(&self.key, workload, outcome, bytes, took);
    }

    pub(crate) fn failed(&self, workload: Workload) {
        self.metrics.failed(&self.key, workload);
    }

    pub(crate) fn connect_failed(&self) {
        self.metrics.connect_failed(&self.key);
    }

    pub(crate) fn tripped(&self) {
        self.metrics.tripped(&self.key);
    }

    pub(crate) fn rescued(&self, from: &str, reason: Outcome) {
        self.metrics.rescued(from, &self.key, reason);
    }
}

/// One unexpected-reply warning per provider and reply code this often.
const LOG_UNEXPECTED_EVERY: Duration = Duration::from_secs(3600);

/// Rate limit for unexpected-reply warnings, by reply code (`None`: malformed).
#[derive(Default)]
pub(crate) struct Unexpected(Mutex<HashMap<Option<u16>, (Instant, u64)>>);

impl Unexpected {
    /// `Some(held back)` when an unexpected reply with this code should be logged now.
    pub(crate) fn log(&self, code: Option<u16>, now: Instant) -> Option<u64> {
        let mut logged = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match logged.get_mut(&code) {
            None => {
                logged.insert(code, (now, 0));
                Some(0)
            }
            Some((at, held)) if now.duration_since(*at) < LOG_UNEXPECTED_EVERY => {
                *held += 1;
                None
            }
            Some((at, held)) => {
                *at = now;
                Some(std::mem::take(held))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unexpected_replies_are_logged_once_an_hour_per_code() {
        let unexpected = Unexpected::default();
        let now = Instant::now();
        assert_eq!(unexpected.log(Some(400), now), Some(0));
        assert_eq!(unexpected.log(Some(400), now), None);
        assert_eq!(unexpected.log(Some(400), now), None);
        assert_eq!(unexpected.log(None, now), Some(0));
        let later = now + LOG_UNEXPECTED_EVERY;
        assert_eq!(unexpected.log(Some(400), later), Some(2));
        assert_eq!(unexpected.log(Some(400), later), None);
    }
}
