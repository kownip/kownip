//! Bounds how many playback viewers moss lets into transcoding at once.
//!
//! Two caps apply. moss's own `KOWNIP_TRANSCODE_MAX_STREAMS` counts viewers: vod
//! shares one encoder run and its finished segments between viewers of the same
//! stream, so vod's process cap alone would let one popular stream use the whole
//! budget. vod's max-concurrent is a separate cap on ffmpeg processes; a start
//! that would exceed it is refused here with the same answer, instead of leaving
//! the client to discover vod's 503 on its first segment. A viewer of a stream
//! that is already running shares its run and is never refused by vod's cap.
//!
//! A playback session has no explicit end. A viewer slot is released when vod
//! reports the matching stream's last run ended for good (idle, finished,
//! closed or evicted), which is when nobody is watching it any more. A
//! transient end (seek, ahead, merged, source, error) keeps the slot, because
//! vod restarts the run for the same viewer. As a fallback for a link that never
//! starts a run, the slot also expires with the signed link's TTL, after which
//! the client cannot fetch anything anyway. Port of
//! `internal/playback/admission`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use moss_platform::timestamp::{Duration, Timestamp, MILLISECOND};
use moss_vodengine::{TranscodeEvent, TranscodeSpec};

/// The busy hint for a refused request. It matches vod's own `Retry-After` for
/// a full concurrency cap; it is an estimate, not a promise.
pub const RETRY_AFTER: Duration = Duration(5 * 1_000_000_000);

/// Answers whether a start is admitted: `(0, true)` when it is, and
/// `(RetryAfter, false)` when a cap refused it.
pub type Decision = (Duration, bool);

/// Counts admitted transcode viewers and the vod runs currently alive. It is
/// safe for concurrent use.
pub struct Limiter {
    on_reject: Option<Arc<dyn Fn() + Send + Sync>>,
    on_idle: Option<Arc<dyn Fn() + Send + Sync>>,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    inner: Mutex<Inner>,
}

struct Inner {
    max_streams: i64,
    vod_max: i64,
    ttl: i64,
    viewers: Vec<Viewer>,
    /// vod's running count from the last transcode event.
    running: i64,
    /// stream key -> live vod runs.
    active: HashMap<String, i64>,
}

struct Viewer {
    key: String,
    expires: Timestamp,
}

impl std::fmt::Debug for Limiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Limiter").finish_non_exhaustive()
    }
}

impl Limiter {
    /// Builds a limiter. `max_streams` is moss's viewer cap and `vod_max` is
    /// vod's ffmpeg-process cap; zero means unlimited for either. `ttl` is the
    /// signed playback link's lifetime, the fallback slot expiry.
    pub fn new(max_streams: i64, vod_max: i64, ttl: Duration) -> Limiter {
        Limiter {
            on_reject: None,
            on_idle: None,
            now: Arc::new(Timestamp::now),
            inner: Mutex::new(Inner {
                max_streams,
                vod_max,
                ttl: ttl.nanos() / MILLISECOND.nanos(),
                viewers: Vec::new(),
                running: 0,
                active: HashMap::new(),
            }),
        }
    }

    /// Installs a callback that runs whenever [`Limiter::admit`] refuses a
    /// request. The application uses it to count rejections in its metrics.
    pub fn with_on_reject(mut self, callback: Arc<dyn Fn() + Send + Sync>) -> Limiter {
        self.on_reject = Some(callback);
        self
    }

    /// Installs a callback that runs when an end event releases the last
    /// viewer slot (the limiter goes idle before the slots' expiry).
    pub fn with_on_idle(mut self, callback: Arc<dyn Fn() + Send + Sync>) -> Limiter {
        self.on_idle = Some(callback);
        self
    }

    /// Overrides the clock, as Go's unexported `now` field let its tests.
    pub fn set_clock(&mut self, now: Option<Arc<dyn Fn() -> Timestamp + Send + Sync>>) {
        if let Some(now) = now {
            self.now = now;
        }
    }

    /// Changes moss's viewer cap. Zero means unlimited. Viewers already
    /// admitted keep their slot; the cap applies to the next admit.
    pub fn set_max_streams(&self, n: i64) {
        self.inner.lock().expect("admission: lock").max_streams = n;
    }

    /// Changes vod's ffmpeg-process cap. Zero means unlimited. A stream already
    /// running keeps going; the cap applies to the next admit.
    pub fn set_max_concurrent(&self, n: i64) {
        self.inner.lock().expect("admission: lock").vod_max = n;
    }

    /// Changes the fallback viewer-slot expiry used for links admitted
    /// afterwards. Slots already admitted keep the expiry they were given.
    pub fn set_ttl(&self, ttl: Duration) {
        self.inner.lock().expect("admission: lock").ttl = ttl.nanos() / MILLISECOND.nanos();
    }

    /// Reserves one viewer slot for a playback start of `id` at `spec`.
    pub fn admit(&self, id: &str, spec: Option<&TranscodeSpec>) -> Decision {
        let key = stream_key(id, spec);
        let now = (self.now)();
        let mut inner = self.inner.lock().expect("admission: lock");
        inner.expire(now);
        if inner.over_cap(&key) {
            drop(inner);
            if let Some(on_reject) = &self.on_reject {
                on_reject();
            }
            return (RETRY_AFTER, false);
        }
        let expires = Timestamp(now.0.saturating_add(inner.ttl));
        inner.viewers.push(Viewer { key, expires });
        (Duration::ZERO, true)
    }

    /// Returns the number of playback viewers currently holding a slot.
    /// Expired slots are dropped first, so the answer follows the same clock as
    /// [`Limiter::admit`]. It is a snapshot for reporting; the count can change
    /// immediately.
    pub fn active(&self) -> usize {
        let now = (self.now)();
        let mut inner = self.inner.lock().expect("admission: lock");
        inner.expire(now);
        inner.viewers.len()
    }

    /// When the viewer slots held now expire, the latest a busy limiter
    /// stays busy without an end event; `None` when no slot is held.
    pub fn busy_until(&self) -> Option<Timestamp> {
        let now = (self.now)();
        let mut inner = self.inner.lock().expect("admission: lock");
        inner.expire(now);
        inner
            .viewers
            .iter()
            .map(|viewer| viewer.expires)
            .max_by_key(|at| at.0)
    }

    /// Updates the limiter from a vod transcode event. Every event carries the
    /// live run count, and an end event releases the viewers of that stream.
    pub fn observe(&self, event: &TranscodeEvent) {
        if self.release(event) {
            if let Some(on_idle) = &self.on_idle {
                on_idle();
            }
        }
    }

    /// Applies `event`; true when it released the last viewer slot.
    fn release(&self, event: &TranscodeEvent) -> bool {
        let key = stream_key(&moss_vodengine::id_text(&event.id), Some(&event.spec));
        let mut inner = self.inner.lock().expect("admission: lock");
        inner.running = event.running;
        match event.kind.as_str() {
            "start" => {
                *inner.active.entry(key).or_insert(0) += 1;
                false
            }
            "end" => {
                let runs = inner.active.get(&key).copied().unwrap_or(0);
                if runs > 1 {
                    inner.active.insert(key, runs - 1);
                    return false;
                }
                inner.active.remove(&key);
                // Only a run that stopped for good frees its viewers. seek,
                // ahead, merged, source and error runs are replaced while their
                // viewers keep watching, so their slots stay until the link TTL
                // expires.
                if matches!(
                    event.reason.as_str(),
                    "idle" | "finished" | "closed" | "evicted" | "released"
                ) {
                    let held = inner.viewers.len();
                    inner.viewers.retain(|viewer| viewer.key != key);
                    return held > 0 && inner.viewers.is_empty();
                }
                false
            }
            _ => false,
        }
    }
}

impl Inner {
    /// Whether a start for `key` must be refused. A stream that is already
    /// running shares a vod run, so only vod's process cap can refuse it; moss's
    /// viewer cap still applies because it counts viewers.
    fn over_cap(&self, key: &str) -> bool {
        if self.max_streams > 0 && self.viewers.len() as i64 >= self.max_streams {
            return true;
        }
        if self.vod_max > 0
            && self.running >= self.vod_max
            && self.active.get(key).copied().unwrap_or(0) == 0
        {
            return true;
        }
        false
    }

    /// Drops viewers whose signed link has expired.
    fn expire(&mut self, now: Timestamp) {
        self.viewers.retain(|viewer| viewer.expires.0 > now.0);
    }
}

/// Identifies one transcode stream: the item plus the output spec. Every
/// viewer of the same item at the same quality shares a vod run, so they share
/// this key. It mirrors the fields of vod's `TranscodeEvent.spec`.
fn stream_key(id: &str, spec: Option<&TranscodeSpec>) -> String {
    match spec {
        None => id.to_string(),
        Some(spec) => format!(
            "{id}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
            spec.video_codec, spec.max_height, spec.max_bitrate_bps, spec.burn_subtitle
        ),
    }
}

#[cfg(test)]
mod tests;
