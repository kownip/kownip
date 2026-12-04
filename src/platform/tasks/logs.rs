//! Task log lines: the process log, the live stream and the stored job log.
//! Port of `internal/platform/tasks/logs.go`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::mpsc;

use crate::timestamp::Timestamp;

/// How many lines the live stream remembers per running task.
pub const RECENT_PER_TASK: usize = 100;

/// How many log lines a job keeps.
pub const DEFAULT_LOG_ENTRIES: i64 = 500;

/// How many live lines a subscriber may fall behind before it loses them.
pub const SUBSCRIBER_BUFFER: usize = 256;

/// A log level. Go's `slog.Level`, reduced to the four names the queue uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Level {
    /// Diagnostic detail.
    #[default]
    Debug,
    /// Normal progress.
    Info,
    /// Something was degraded.
    Warn,
    /// Something failed.
    Error,
}

impl Level {
    /// The stored and API name.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    /// The value used for filtering; an unknown level counts as debug, as Go's
    /// zero rank does.
    pub fn rank(self) -> u8 {
        match self {
            Level::Debug => 0,
            Level::Info => 1,
            Level::Warn => 2,
            Level::Error => 3,
        }
    }

    /// Reads a level name; `None` for an unknown one.
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "debug" => Some(Level::Debug),
            "info" => Some(Level::Info),
            "warn" => Some(Level::Warn),
            "error" => Some(Level::Error),
            _ => None,
        }
    }
}

/// One stored job log line. `seq` is assigned by [`super::Store::append_logs`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogLine {
    /// The job-local sequence number, 1-based.
    pub seq: i64,
    /// When it was written.
    pub at: Timestamp,
    /// Its level name.
    pub level: String,
    /// The message.
    pub message: String,
    /// Warn and error lines carry the task's id, kind, key and attempt.
    pub attrs: Option<Value>,
}

/// A log line with where it came from, for the live stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogEvent {
    /// The line itself.
    pub line: LogLine,
    /// The job; empty for a standalone task.
    pub job_id: String,
    /// The task.
    pub task_id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
}

/// Selects live lines. Empty fields match everything; `min_level` is
/// "debug" (also the empty value), "info", "warn" or "error".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFilter {
    /// Only this job.
    pub job_id: String,
    /// Only this task.
    pub task_id: String,
    /// Only this kind.
    pub kind: String,
    /// At least this level.
    pub min_level: String,
}

impl LogFilter {
    /// Whether `e` passes.
    pub fn matches(&self, e: &LogEvent) -> bool {
        (self.job_id.is_empty() || self.job_id == e.job_id)
            && (self.task_id.is_empty() || self.task_id == e.task_id)
            && (self.kind.is_empty() || self.kind == e.kind)
            && Level::parse(&e.line.level).unwrap_or(Level::Debug).rank()
                >= Level::parse(&self.min_level).unwrap_or(Level::Debug).rank()
    }
}

struct Subscriber {
    filter: LogFilter,
    tx: mpsc::Sender<LogEvent>,
}

#[derive(Default)]
struct HubInner {
    next_sub: u64,
    subs: BTreeMap<u64, Subscriber>,
    recent: BTreeMap<String, Vec<LogEvent>>,
    pending: BTreeMap<String, Vec<LogLine>>,
}

/// What the log paths share: live subscribers, the recent lines of running
/// tasks, and the stored lines waiting for the batched writer.
pub struct LogHub {
    inner: Mutex<HubInner>,
    cap: usize,
}

impl LogHub {
    /// A hub that keeps `cap` lines per job.
    pub fn new(cap: usize) -> LogHub {
        LogHub {
            inner: Mutex::new(HubInner::default()),
            cap,
        }
    }

    /// Records `e` for the live stream and, when `store` is set and the line
    /// belongs to a job, for the stored log. A slow subscriber loses lines.
    /// The line is scrubbed first, so the live stream never shows a secret.
    pub fn publish(&self, mut e: LogEvent, store: bool) {
        if let std::borrow::Cow::Owned(clean) = crate::platform::logs::scrub::scrub(&e.line.message)
        {
            e.line.message = clean;
        }
        if let Some(attrs) = e.line.attrs.as_mut() {
            crate::platform::logs::scrub::scrub_json(attrs);
        }
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if !e.task_id.is_empty() {
            let recent = inner.recent.entry(e.task_id.clone()).or_default();
            recent.push(e.clone());
            if recent.len() > RECENT_PER_TASK {
                let drop = recent.len() - RECENT_PER_TASK;
                recent.drain(..drop);
            }
        }
        inner.subs.retain(|_, sub| {
            if !sub.filter.matches(&e) {
                return !sub.tx.is_closed();
            }
            !matches!(
                sub.tx.try_send(e.clone()),
                Err(mpsc::error::TrySendError::Closed(_))
            )
        });
        if store && !e.job_id.is_empty() {
            let pending = inner.pending.entry(e.job_id.clone()).or_default();
            pending.push(e.line.clone());
            if self.cap > 0 && pending.len() > self.cap {
                let drop = pending.len() - self.cap;
                pending.drain(..drop);
            }
        }
    }

    /// Forgets the recent lines of a finished task.
    pub fn forget(&self, task_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.recent.remove(task_id);
        }
    }

    /// Takes the stored lines buffered for a job.
    pub fn take(&self, job_id: &str) -> Vec<LogLine> {
        if job_id.is_empty() {
            return Vec::new();
        }
        match self.inner.lock() {
            Ok(mut inner) => inner.pending.remove(job_id).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    /// Takes every buffered stored line.
    pub fn take_all(&self) -> BTreeMap<String, Vec<LogLine>> {
        match self.inner.lock() {
            Ok(mut inner) => std::mem::take(&mut inner.pending),
            Err(_) => BTreeMap::new(),
        }
    }

    /// Streams live lines matching `filter` and returns the cancel that ends the
    /// subscription, closing the channel — Go's `Scheduler.Subscribe`. Calling
    /// the cancel more than once is harmless. A subscriber whose receiver is
    /// dropped is removed on the next published line.
    pub fn subscribe_cancellable(
        self: &Arc<Self>,
        filter: LogFilter,
    ) -> (mpsc::Receiver<LogEvent>, impl Fn() + Send + Sync + 'static) {
        let (tx, rx) = mpsc::channel(SUBSCRIBER_BUFFER);
        let mut id = None;
        if let Ok(mut inner) = self.inner.lock() {
            let next = inner.next_sub;
            inner.next_sub += 1;
            inner.subs.insert(next, Subscriber { filter, tx });
            id = Some(next);
        }
        let hub = Arc::clone(self);
        let cancel = move || {
            let Some(id) = id else {
                return;
            };
            if let Ok(mut inner) = hub.inner.lock() {
                // Dropping the subscriber drops its sender: the receiver sees
                // the close, so a pending `recv` returns `None`.
                inner.subs.remove(&id);
            }
        };
        (rx, cancel)
    }

    /// The last lines of the running tasks, oldest first per task, matching
    /// `filter`.
    pub fn recent(&self, filter: &LogFilter) -> Vec<LogEvent> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for lines in inner.recent.values() {
            for e in lines {
                if filter.matches(e) {
                    out.push(e.clone());
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(message: &str) -> LogEvent {
        LogEvent {
            line: LogLine {
                message: message.to_string(),
                ..LogLine::default()
            },
            task_id: "t1".to_string(),
            ..LogEvent::default()
        }
    }

    fn subscriber_count(hub: &LogHub) -> usize {
        hub.inner.lock().expect("hub lock").subs.len()
    }

    #[test]
    fn publish_removes_subscribers_whose_receiver_is_gone() {
        let hub = Arc::new(LogHub::new(10));
        let (rx, _cancel) = hub.subscribe_cancellable(LogFilter::default());
        let (_kept, _cancel_kept) = hub.subscribe_cancellable(LogFilter::default());
        assert_eq!(subscriber_count(&hub), 2);
        drop(rx);
        hub.publish(line("one"), false);
        assert_eq!(subscriber_count(&hub), 1);
    }

    #[test]
    fn publish_removes_closed_subscribers_the_filter_skips() {
        let hub = Arc::new(LogHub::new(10));
        let filter = LogFilter {
            task_id: "other".to_string(),
            ..LogFilter::default()
        };
        let (rx, _cancel) = hub.subscribe_cancellable(filter);
        drop(rx);
        hub.publish(line("one"), false);
        assert_eq!(subscriber_count(&hub), 0);
    }

    #[test]
    fn a_full_channel_drops_the_line_and_keeps_the_subscriber() {
        let hub = Arc::new(LogHub::new(10));
        let (mut rx, _cancel) = hub.subscribe_cancellable(LogFilter::default());
        for i in 0..SUBSCRIBER_BUFFER + 5 {
            hub.publish(line(&format!("line {i}")), false);
        }
        assert_eq!(subscriber_count(&hub), 1);
        let mut got = 0;
        while rx.try_recv().is_ok() {
            got += 1;
        }
        assert_eq!(got, SUBSCRIBER_BUFFER);
    }
}
