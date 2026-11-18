//! The sampler: one [`Sample`](super::Sample) per interval, differenced from
//! the previous reading. Port of `internal/admin/metricshistory/sampler.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use tokio_util::sync::CancellationToken;

use super::{tick_of, CpuSource, Ring, Sample, INTERVAL};
use crate::timestamp::{Duration, Timestamp};

/// The shortest gap a sample may follow. A reading closer than this to the
/// last one would make the CPU percentage noise, so it is skipped and the next
/// sample covers the longer gap.
const MIN_ELAPSED: Duration = Duration(crate::timestamp::SECOND.0);

/// Reports the media bytes moss has sent.
pub trait ByteCounter: Send + Sync {
    /// The total so far.
    fn total(&self) -> u64;
}

/// Writes one sample into a [`Ring`] per interval. It is the only writer.
pub struct Sampler {
    ring: Arc<Ring>,
    cpu: Arc<dyn CpuSource>,
    bytes: Arc<dyn ByteCounter>,
    now: Mutex<Box<dyn Fn() -> Timestamp + Send + Sync>>,
    /// Reports the playback viewers and running transcodes for each sample.
    /// `None` leaves both fields out.
    pub streams: Option<Box<dyn Fn() -> (i64, i64) + Send + Sync>>,
    /// Receives the cumulative process CPU after every recorded sample. The
    /// `/metrics` counter is fed from it.
    pub on_sample: Option<Box<dyn Fn(Duration) + Send + Sync>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    prev_at: Timestamp,
    prev_bytes: u64,
    prev_proc: HashMap<i32, Duration>,
    prev_idle: Duration,
    prev_total: Duration,
    /// Cumulative, the sum of every fresh slice of CPU seen.
    process_cpu: Duration,
    host_primed: bool,
    baseline_set: bool,
}

impl Sampler {
    /// A sampler over `ring`, `cpu` and `bytes`.
    pub fn new(ring: Arc<Ring>, cpu: Arc<dyn CpuSource>, bytes: Arc<dyn ByteCounter>) -> Sampler {
        Sampler {
            ring,
            cpu,
            bytes,
            now: Mutex::new(Box::new(Timestamp::now)),
            streams: None,
            on_sample: None,
            state: Mutex::new(State::default()),
        }
    }

    /// Replaces the clock; the tests pin it.
    pub fn with_now(self, now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Sampler {
        *self.now.lock().expect("metricshistory: clock lock") = Box::new(now);
        self
    }

    fn now(&self) -> Timestamp {
        let now = self.now.lock().expect("metricshistory: clock lock");
        now()
    }

    /// Takes the baseline reading, then samples on every interval boundary
    /// until the returned handle is stopped, which waits for the loop to exit.
    pub fn start(self: &Arc<Self>) -> Stop {
        let token = CancellationToken::new();
        let this = Arc::clone(self);
        let loop_token = token.clone();
        let task = tokio::spawn(async move {
            this.baseline();
            this.run(loop_token).await;
        });
        Stop {
            token,
            task: Mutex::new(Some(task)),
        }
    }

    async fn run(self: Arc<Self>, token: CancellationToken) {
        loop {
            let now = self.now();
            let next = tick_of(now) * (INTERVAL.0 / 1_000_000) + INTERVAL.0 / 1_000_000;
            let wait_ms = (next - now.0).max(0) as u64;
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(StdDuration::from_millis(wait_ms)) => {}
            }
            self.sample(Timestamp(next));
        }
    }

    /// Records the readings a first sample is differenced from. A failed read
    /// leaves that part unset; the first sample then waits for the next one.
    pub(crate) fn baseline(&self) {
        let at = self.now();
        let procs = match self.cpu.process_tree() {
            Ok(procs) => procs,
            Err(e) => {
                tracing::warn!(error = %e, "metricshistory: process cpu baseline");
                return;
            }
        };
        {
            let mut state = self.state.lock().expect("metricshistory: state lock");
            state.prev_at = at;
            state.prev_proc = procs;
            state.prev_bytes = self.bytes.total();
            state.baseline_set = true;
        }
        self.read_host();
    }

    /// Records one sample stamped `at`. A sample whose process reading fails,
    /// or that follows the previous one too closely, is skipped and leaves no
    /// slot, so it reads as missing.
    pub(crate) fn sample(&self, at: Timestamp) {
        {
            let state = self.state.lock().expect("metricshistory: state lock");
            if !state.baseline_set {
                drop(state);
                self.baseline();
                return;
            }
        }

        let (prev_at, prev_proc, prev_bytes) = {
            let state = self.state.lock().expect("metricshistory: state lock");
            (state.prev_at, state.prev_proc.clone(), state.prev_bytes)
        };
        let elapsed = Duration((at.0 - prev_at.0) * 1_000_000);
        if elapsed.0 < MIN_ELAPSED.0 {
            return;
        }

        let procs = match self.cpu.process_tree() {
            Ok(procs) => procs,
            Err(e) => {
                tracing::warn!(error = %e, "metricshistory: process cpu");
                return;
            }
        };
        let mut fresh = Duration::ZERO;
        for (pid, current) in &procs {
            match prev_proc.get(pid) {
                // A process that appeared since the last sample has run since
                // then.
                None => fresh = Duration(fresh.0 + current.0),
                Some(previous) if current.0 > previous.0 => {
                    fresh = Duration(fresh.0 + (current.0 - previous.0));
                }
                _ => {}
            }
        }
        let process_cpu = {
            let mut state = self.state.lock().expect("metricshistory: state lock");
            state.process_cpu = Duration(state.process_cpu.0 + fresh.0);
            state.process_cpu
        };

        let bytes = self.bytes.total();
        let elapsed_seconds = elapsed.0 as f64 / 1e9;
        let mut sample = Sample {
            time: at,
            process_pct: 100.0 * (fresh.0 as f64 / 1e9) / elapsed_seconds,
            out_bytes_per_s: (bytes.saturating_sub(prev_bytes)) as f64 / elapsed_seconds,
            ..Sample::default()
        };
        if let Some(host) = self.read_host() {
            sample.host_pct = Some(host);
        }
        if let Some(streams) = &self.streams {
            let (viewers, transcodes) = streams();
            sample.streams = Some(viewers);
            sample.transcodes = Some(transcodes);
        }

        self.ring.put(sample);
        {
            let mut state = self.state.lock().expect("metricshistory: state lock");
            state.prev_at = at;
            state.prev_proc = procs;
            state.prev_bytes = bytes;
        }
        if let Some(on_sample) = &self.on_sample {
            on_sample(process_cpu);
        }
    }

    /// Differences the host CPU against the last good reading and returns the
    /// busy percentage. `None`, keeping the old reading, when the read fails
    /// or no time has passed.
    fn read_host(&self) -> Option<f64> {
        let (idle, total) = match self.cpu.host() {
            Ok(pair) => pair,
            Err(e) => {
                tracing::warn!(error = %e, "metricshistory: host cpu");
                return None;
            }
        };
        let mut state = self.state.lock().expect("metricshistory: state lock");
        let total_delta = total.0 - state.prev_total.0;
        let has_prev = state.host_primed && total_delta > 0;
        let idle_delta = idle.0 - state.prev_idle.0;
        state.prev_idle = idle;
        state.prev_total = total;
        state.host_primed = true;
        if !has_prev {
            return None;
        }
        let busy = 100.0 * (1.0 - (idle_delta as f64 / total_delta as f64));
        Some(busy.clamp(0.0, 100.0))
    }
}

/// Stops a started sampler. Calling [`Stop::stop`] again is a no-op.
pub struct Stop {
    token: CancellationToken,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Stop {
    /// Cancels the loop and waits for it to exit.
    pub async fn stop(&self) {
        self.token.cancel();
        let task = self.task.lock().expect("metricshistory: stop lock").take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}
