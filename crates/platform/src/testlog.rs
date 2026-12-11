//! Log capture for tests that check what shared code logs.
//!
//! `tracing-core` caches each callsite's interest for the whole process.
//! While at most one dispatcher is registered, a thread that hits a callsite
//! for the first time computes that interest from its own default dispatcher
//! without a lock, and stores it after the fact. With no global dispatcher,
//! a thread with no capture computes "never"; if a test registered its
//! capture meanwhile, the late store overwrites the interest that the
//! capture's registration had just rebuilt, and the test sees nothing
//! (seen in parallel test runs).
//!
//! [`capture`] fixes that at the cause. On first use it installs one global
//! dispatcher, [`Unowned`], for the whole process. It is always registered
//! and always says "sometimes", so a callsite's cached interest can never be
//! "never", and every later registration takes the locked path. Each test
//! then owns the events of its own thread through a scoped default: the
//! thread-local route `tracing` already keeps. The test's subscriber (often
//! the real log pipeline from [`crate::logs::build`]) is unchanged,
//! so layer tests still test the real layer. An event on a thread no test
//! owns reaches [`Unowned`], which drops it.
//!
//! A scoped default covers one thread. No test that uses this module checks
//! events logged on another thread (`spawn_blocking`, a multi-thread runtime
//! worker); such a test must run its work on the capturing thread.

use std::sync::OnceLock;

use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, Interest};
use tracing::{Event, Metadata, Subscriber};

/// The process-wide dispatcher: interested in every callsite, so the cache
/// asks per event, and drops what reaches it (events no test owns).
struct Unowned;

impl Subscriber for Unowned {
    fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }

    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        false
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        // Not called: `enabled` is false for every span.
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, _event: &Event<'_>) {}

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// Installs [`Unowned`] once. Nothing else in the test binary installs a
/// global subscriber (`logs::init` runs only in `main`).
fn install() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        tracing::subscriber::set_global_default(Unowned)
            .expect("only testlog installs a global subscriber in tests");
    });
}

/// Routes the events of the current thread to `subscriber` until the guard
/// is dropped.
pub fn capture<S>(subscriber: S) -> DefaultGuard
where
    S: Subscriber + Send + Sync + 'static,
{
    install();
    tracing::subscriber::set_default(subscriber)
}

/// Runs `f` with the current thread's events routed to `subscriber`.
pub fn with<S, T>(subscriber: S, f: impl FnOnce() -> T) -> T
where
    S: Subscriber + Send + Sync + 'static,
{
    let _guard = capture(subscriber);
    f()
}
