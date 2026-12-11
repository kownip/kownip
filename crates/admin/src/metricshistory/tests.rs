//! The Go tests of `internal/admin/metricshistory`, ported.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::handler::Handler as _;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;

use super::http::{get, Handler};
use super::sampler::Sampler;
use super::{tick_of, CpuSource, Ring, Sample};
use moss_platform::timestamp::{Duration, Timestamp, SECOND};

/// A sample time on the 10 s grid, `n` slots after the epoch's first hour.
fn at(n: i64) -> Timestamp {
    Timestamp((3600 + n * 10) * 1000)
}

// --- the ring ---------------------------------------------------------

// --- the sampler ------------------------------------------------------

#[derive(Default)]
struct FakeCpu {
    procs: Mutex<HashMap<i32, Duration>>,
    idle: Mutex<Duration>,
    total: Mutex<Duration>,
    proc_error: Mutex<Option<String>>,
    host_error: Mutex<Option<String>>,
}

impl FakeCpu {
    fn with_procs(procs: HashMap<i32, Duration>) -> FakeCpu {
        let fake = FakeCpu::default();
        *fake.procs.lock().unwrap() = procs;
        fake
    }

    fn set_procs(&self, procs: HashMap<i32, Duration>) {
        *self.procs.lock().unwrap() = procs;
    }

    fn fail_proc(&self, error: Option<&str>) {
        *self.proc_error.lock().unwrap() = error.map(str::to_string);
    }
}

impl CpuSource for FakeCpu {
    fn process_tree(&self) -> Result<HashMap<i32, Duration>, String> {
        if let Some(error) = self.proc_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self.procs.lock().unwrap().clone())
    }

    fn host(&self) -> Result<(Duration, Duration), String> {
        if let Some(error) = self.host_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok((*self.idle.lock().unwrap(), *self.total.lock().unwrap()))
    }
}

struct FakeBytes {
    n: Mutex<u64>,
}

impl FakeBytes {
    fn new(n: u64) -> FakeBytes {
        FakeBytes { n: Mutex::new(n) }
    }
}

impl moss_platform::metrics::ByteCounter for FakeBytes {
    fn total(&self) -> u64 {
        *self.n.lock().unwrap()
    }
}

/// A sampler whose clock reads `at(0)` until a test moves it, with the
/// baseline already taken.
fn new_test_sampler(cpu: Arc<FakeCpu>, bytes: Arc<FakeBytes>) -> (Sampler, Arc<Ring>) {
    let ring = Arc::new(Ring::new());
    let sampler = Sampler::new(Arc::clone(&ring), cpu, bytes).with_now(|| at(0));
    sampler.baseline();
    (sampler, ring)
}

fn sample_at(ring: &Ring, when: Timestamp) -> Option<Sample> {
    let tick = tick_of(when);
    ring.range(tick, tick)[0].clone()
}

#[test]
fn sampler_process_failure_skips_the_slot() {
    let cpu = Arc::new(FakeCpu::with_procs(
        [(1, Duration::ZERO)].into_iter().collect(),
    ));
    let (sampler, ring) = new_test_sampler(Arc::clone(&cpu), Arc::new(FakeBytes::new(0)));
    cpu.fail_proc(Some("gone"));

    sampler.sample(at(1));
    assert!(
        sample_at(&ring, at(1)).is_none(),
        "a failed reading wrote a sample"
    );

    // The next good sample is differenced from the last good reading, so its
    // rate spans the whole gap.
    cpu.fail_proc(None);
    cpu.set_procs([(1, Duration(4 * SECOND.0))].into_iter().collect());
    sampler.sample(at(2));
    let got = sample_at(&ring, at(2)).expect("sample after a gap");
    assert!(
        (got.process_pct - 20.0).abs() < 1e-9,
        "process = {}",
        got.process_pct
    );
}

// --- the HTTP handler -------------------------------------------------

fn new_test_handler(now: Timestamp) -> (Arc<Handler>, Arc<Ring>) {
    let ring = Arc::new(Ring::new());
    let handler = Handler::new(Arc::clone(&ring)).with_now(move || now);
    (Arc::new(handler), ring)
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn serve(handler: &Arc<Handler>, target: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(target)
        .body(Body::empty())
        .unwrap();
    let response = get.call(request, Arc::clone(handler)).await;
    let status = response.status();
    (status, body_json(response).await)
}

#[tokio::test]
async fn handler_serves_samples_with_null_gap_and_omitted_optionals() {
    // 2026-10-29 12:00 UTC, truncated to the interval, plus one interval.
    let now = Timestamp(1_793_275_200_000 + 10_000);
    let (handler, ring) = new_test_handler(now);

    // Six slots end at now. The third is missing; the last has host and
    // streams.
    for i in 0..6i64 {
        if i == 2 {
            continue;
        }
        let when = Timestamp(now.0 + (i - 5) * 10_000);
        let mut sample = Sample {
            time: when,
            process_pct: i as f64,
            out_bytes_per_s: 100.0,
            ..Sample::default()
        };
        if i == 5 {
            sample.host_pct = Some(40.0);
            sample.streams = Some(2);
        }
        ring.put(sample);
    }

    let (status, body) = serve(&handler, "/api/v1/admin/metrics?window=1m").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["window_s"], 60);
    assert_eq!(body["step_s"], 10);
    let samples = body["samples"].as_array().expect("samples");
    assert_eq!(samples.len(), 6);
    assert!(samples[2].is_null(), "gap element = {}", samples[2]);

    assert!(
        samples[0]["cpu"].get("host_pct").is_none(),
        "host_pct without a reading"
    );
    assert!(
        samples[0].get("streams").is_none(),
        "streams without a count"
    );
    assert_eq!(samples[5]["cpu"]["host_pct"], 40.0);
    assert_eq!(samples[5]["streams"], 2.0);
}
