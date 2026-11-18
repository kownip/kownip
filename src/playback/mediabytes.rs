//! Counts the media bytes moss writes to clients on `/video/`. The counter is
//! process-wide; the metrics and session features read it. Port of
//! `internal/playback/mediabytes`.
//!
//! Go wrapped its `ResponseWriter`; axum has no writer to wrap, so the port
//! wraps the response *body*: every data frame that goes out is counted as it
//! streams, which is the same set of bytes Go's `Write` saw.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::response::Response;
use http_body_util::BodyExt as _;

/// A per-request sink for the bytes one response writes. The session registry
/// installs it so it can count bytes per playback session on top of the
/// process-wide total.
#[derive(Clone)]
pub struct Sink(pub Arc<dyn Fn(u64) + Send + Sync>);

/// Totals the bytes written to the responses it wraps. It is safe for
/// concurrent use.
pub struct Counter {
    total: AtomicU64,
    on_add: Option<Arc<dyn Fn(u64) + Send + Sync>>,
}

impl Counter {
    /// Returns a counter. `on_add` is called with each positive addition after
    /// the total is updated; `None` means no mirror.
    pub fn new(on_add: Option<Arc<dyn Fn(u64) + Send + Sync>>) -> Arc<Counter> {
        Arc::new(Counter {
            total: AtomicU64::new(0),
            on_add,
        })
    }

    /// Adds `n` bytes to the total.
    pub fn add(&self, n: u64) {
        if n == 0 {
            return;
        }
        self.total.fetch_add(n, Ordering::Relaxed);
        if let Some(on_add) = &self.on_add {
            on_add(n);
        }
    }

    /// Returns the bytes counted so far.
    pub fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    /// Returns a response whose body reports every positive write to this
    /// counter and, when the request installed one, to the per-request
    /// [`Sink`].
    pub fn wrap(self: &Arc<Self>, sink: Option<Sink>, response: Response) -> Response {
        let counter = Arc::clone(self);
        let (parts, body) = response.into_parts();
        let body = body.map_frame(move |frame| {
            if let Some(data) = frame.data_ref() {
                let n = data.len() as u64;
                counter.add(n);
                if let Some(sink) = &sink {
                    if n > 0 {
                        (sink.0)(n);
                    }
                }
            }
            frame
        });
        Response::from_parts(parts, Body::new(body))
    }
}

impl std::fmt::Debug for Counter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Counter")
            .field("total", &self.total())
            .finish_non_exhaustive()
    }
}

// The metrics history sampler reads the byte total through its own trait so
// the package does not depend on this one.
impl crate::admin::metricshistory::sampler::ByteCounter for Counter {
    fn total(&self) -> u64 {
        Counter::total(self)
    }
}

#[cfg(test)]
mod tests;
