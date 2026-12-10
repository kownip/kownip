//! The Go tests of `internal/admin/metricshistory`, ported.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::handler::Handler as _;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;

use super::http::{get, parse_query, Handler, StepQuery};
use super::sampler::Sampler;
use super::{tick_of, tick_time, CpuSource, Ring, Sample, CAPACITY, INTERVAL};
use moss_platform::api::{Failure, Query};
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MINUTE, SECOND};

/// A sample time on the 10 s grid, `n` slots after the epoch's first hour.
fn at(n: i64) -> Timestamp {
    Timestamp((3600 + n * 10) * 1000)
}

fn put(ring: &Ring, n: i64, proc: f64, out: f64) {
    ring.put(Sample {
        time: at(n),
        process_pct: proc,
        out_bytes_per_s: out,
        ..Sample::default()
    });
}

// --- the ring ---------------------------------------------------------

#[test]
fn ring_wrap_overwrites_oldest_slot() {
    let ring = Ring::new();
    let base = tick_of(at(0));
    put(&ring, 0, 1.0, 0.0);
    // Capacity slots later the same index belongs to a newer tick.
    put(&ring, CAPACITY as i64, 2.0, 0.0);

    assert!(
        ring.range(base, base)[0].is_none(),
        "an overwritten tick still reads"
    );
    let newer = base + CAPACITY as i64;
    let got = ring.range(newer, newer)[0].clone().expect("newer tick");
    assert_eq!(got.process_pct, 2.0);
}

#[test]
fn range_marks_missing_ticks_nil() {
    let ring = Ring::new();
    let base = tick_of(at(0));
    put(&ring, 1, 10.0, 0.0);
    put(&ring, 3, 30.0, 0.0);

    let got = ring.range(base, base + 4);
    assert_eq!(got.len(), 5);
    let want = [-1.0, 10.0, -1.0, 30.0, -1.0];
    for (i, w) in want.iter().enumerate() {
        match got[i] {
            ref s if *w < 0.0 => assert!(s.is_none(), "tick {i} should be missing"),
            Some(ref s) => assert_eq!(s.process_pct, *w, "tick {i}"),
            None => panic!("tick {i} is missing, want process {w}"),
        }
    }
}

#[test]
fn series_averages_step_and_keeps_gaps_null() {
    let ring = Ring::new();
    // Six slots make one minute. Slots 0..5 hold 10..60 except slot 2, which
    // is missing, so the bucket averages the five present samples.
    for n in 0..6 {
        if n == 2 {
            continue;
        }
        put(&ring, n, (10 * (n + 1)) as f64, n as f64);
    }
    // The next minute has no samples at all, so its bucket is nil.

    let now = at(11);
    let series = ring.series(now, Duration(2 * MINUTE.0), MINUTE);
    assert_eq!(series.len(), 2, "buckets");
    assert!(series[1].is_none(), "empty bucket");
    let first = series[0].clone().expect("first bucket");
    let want_proc = (10.0 + 20.0 + 40.0 + 50.0 + 60.0) / 5.0;
    assert_eq!(first.process_pct, want_proc);
    let want_out = (0.0 + 1.0 + 3.0 + 4.0 + 5.0) / 5.0;
    assert_eq!(first.out_bytes_per_s, want_out);
    // The bucket is stamped with its last slot, which is slot 5.
    assert_eq!(first.time, tick_time(tick_of(now) - 6));
}

#[test]
fn series_at_10_s_is_one_sample_per_bucket() {
    let ring = Ring::new();
    put(&ring, 5, 42.0, 7.0);
    let series = ring.series(at(5), INTERVAL, INTERVAL);
    assert_eq!(series.len(), 1, "series");
    let sample = series[0].clone().expect("one sample");
    assert_eq!(sample.process_pct, 42.0);
    assert_eq!(sample.out_bytes_per_s, 7.0);
    assert_eq!(sample.time, at(5));
}

#[test]
fn average_leaves_optionals_out_unless_some_sample_has_them() {
    let group = vec![
        Some(Sample {
            process_pct: 1.0,
            host_pct: Some(50.0),
            streams: Some(3),
            ..Sample::default()
        }),
        Some(Sample {
            process_pct: 3.0,
            ..Sample::default()
        }),
        None,
    ];
    // `average` is private to the module but this test is inside it.
    let avg = super::average(&group, at(0)).expect("average");
    assert_eq!(avg.host_pct, Some(50.0), "host from the one sample");
    assert_eq!(avg.streams, Some(3));
    assert_eq!(avg.transcodes, None);
    assert_eq!(avg.process_pct, 2.0);
    assert!(super::average(&[None, None], at(0)).is_none());
}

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

    fn set_host(&self, idle: Duration, total: Duration) {
        *self.idle.lock().unwrap() = idle;
        *self.total.lock().unwrap() = total;
    }

    fn fail_proc(&self, error: Option<&str>) {
        *self.proc_error.lock().unwrap() = error.map(str::to_string);
    }

    fn fail_host(&self, error: Option<&str>) {
        *self.host_error.lock().unwrap() = error.map(str::to_string);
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

    fn set(&self, n: u64) {
        *self.n.lock().unwrap() = n;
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
fn sampler_differences_cpu_and_bytes() {
    let mut procs = HashMap::new();
    procs.insert(1, Duration(2 * SECOND.0));
    procs.insert(2, Duration(SECOND.0));
    let cpu = Arc::new(FakeCpu::with_procs(procs));
    let bytes = Arc::new(FakeBytes::new(1000));
    let (mut sampler, ring) = new_test_sampler(Arc::clone(&cpu), Arc::clone(&bytes));
    let cumulative = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&cumulative);
    sampler.on_sample = Some(Box::new(move |d| recorded.lock().unwrap().push(d)));

    // Ten seconds later: moss used 5 s, the old child 2 s, and a new child 4 s.
    // The host was idle for 5 s of the 10 s that passed.
    let mut next = HashMap::new();
    next.insert(1, Duration(7 * SECOND.0));
    next.insert(2, Duration(3 * SECOND.0));
    next.insert(3, Duration(4 * SECOND.0));
    cpu.set_procs(next);
    cpu.set_host(Duration(5 * SECOND.0), Duration(10 * SECOND.0));
    bytes.set(3000);

    sampler.sample(at(1));

    let got = sample_at(&ring, at(1)).expect("no sample at the tick");
    assert!(
        (got.process_pct - 110.0).abs() < 1e-9,
        "process_pct = {}",
        got.process_pct
    );
    match got.host_pct {
        Some(host) => assert!((host - 50.0).abs() < 1e-9, "host_pct = {host}"),
        None => panic!("host_pct missing"),
    }
    assert_eq!(got.out_bytes_per_s, 200.0);
    assert_eq!(*cumulative.lock().unwrap(), vec![Duration(11 * SECOND.0)]);
}

#[test]
fn sampler_keeps_cumulative_when_child_exits() {
    let mut procs = HashMap::new();
    for pid in [1, 2, 3] {
        procs.insert(pid, Duration::ZERO);
    }
    let cpu = Arc::new(FakeCpu::with_procs(procs));
    let bytes = Arc::new(FakeBytes::new(0));
    let (mut sampler, ring) = new_test_sampler(Arc::clone(&cpu), bytes);
    let last = Arc::new(Mutex::new(Duration::ZERO));
    let recorded = Arc::clone(&last);
    sampler.on_sample = Some(Box::new(move |d| *recorded.lock().unwrap() = d));

    // First interval: child 2 used 6 s and then exits before the next sample.
    let mut next = HashMap::new();
    next.insert(1, Duration(SECOND.0));
    next.insert(2, Duration(6 * SECOND.0));
    next.insert(3, Duration::ZERO);
    cpu.set_procs(next);
    sampler.sample(at(1));
    assert_eq!(*last.lock().unwrap(), Duration(7 * SECOND.0));

    // Child 2 is gone; moss used 1 s and a new child 3 used 2 s.
    let mut next = HashMap::new();
    next.insert(1, Duration(2 * SECOND.0));
    next.insert(3, Duration(2 * SECOND.0));
    cpu.set_procs(next);
    sampler.sample(at(2));
    let got = sample_at(&ring, at(2)).expect("sample");
    assert!(
        (got.process_pct - 30.0).abs() < 1e-9,
        "process = {}",
        got.process_pct
    );
    // The exited child's earlier time stays in the total, and a missing pid
    // never subtracts from it.
    assert_eq!(*last.lock().unwrap(), Duration(10 * SECOND.0));
}

#[test]
fn sampler_host_failure_leaves_host_nil() {
    let cpu = Arc::new(FakeCpu::with_procs(
        [(1, Duration::ZERO)].into_iter().collect(),
    ));
    let (sampler, ring) = new_test_sampler(Arc::clone(&cpu), Arc::new(FakeBytes::new(0)));
    cpu.fail_host(Some("no host"));

    sampler.sample(at(1));
    let got = sample_at(&ring, at(1)).expect("a host failure dropped the sample");
    assert_eq!(got.host_pct, None);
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

#[test]
fn sampler_skips_sample_too_close_to_last() {
    let cpu = Arc::new(FakeCpu::with_procs(
        [(1, Duration::ZERO)].into_iter().collect(),
    ));
    let (mut sampler, ring) = new_test_sampler(Arc::clone(&cpu), Arc::new(FakeBytes::new(0)));
    let calls = Arc::new(Mutex::new(0));
    let recorded = Arc::clone(&calls);
    sampler.on_sample = Some(Box::new(move |_| *recorded.lock().unwrap() += 1));

    sampler.sample(Timestamp(at(0).0 + 500));
    assert_eq!(*calls.lock().unwrap(), 0);
    assert!(sample_at(&ring, at(0)).is_none());
}

#[test]
fn sampler_feeds_stream_counts() {
    let cpu = Arc::new(FakeCpu::with_procs(
        [(1, Duration::ZERO)].into_iter().collect(),
    ));
    let (mut sampler, ring) = new_test_sampler(Arc::clone(&cpu), Arc::new(FakeBytes::new(0)));
    sampler.streams = Some(Box::new(|| (3, 1)));

    sampler.sample(at(1));
    let got = sample_at(&ring, at(1)).expect("sample");
    assert_eq!((got.streams, got.transcodes), (Some(3), Some(1)));
}

#[test]
fn sampler_without_stream_source_leaves_counts_nil() {
    let cpu = Arc::new(FakeCpu::with_procs(
        [(1, Duration::ZERO)].into_iter().collect(),
    ));
    let (sampler, ring) = new_test_sampler(Arc::clone(&cpu), Arc::new(FakeBytes::new(0)));

    sampler.sample(at(1));
    let got = sample_at(&ring, at(1)).expect("sample");
    assert_eq!((got.streams, got.transcodes), (None, None));
}

#[tokio::test]
async fn sampler_stops_when_its_background_is_cancelled() {
    let cpu = Arc::new(FakeCpu::with_procs(
        [(1, Duration::ZERO)].into_iter().collect(),
    ));
    let sampler = Arc::new(Sampler::new(
        Arc::new(Ring::new()),
        cpu,
        Arc::new(FakeBytes::new(0)),
    ));
    let background = moss_platform::background::Background::new();
    let task = sampler.start(&background);
    background.cancel();
    task.await.expect("the sampler ends");
}

// --- the HTTP handler -------------------------------------------------

fn query(text: &str) -> Query {
    Query::parse(text).expect("parse query")
}

#[test]
fn parse_query_clamps_and_rounds() {
    let cases: &[(&str, &str, Duration, Duration)] = &[
        ("defaults", "", HOUR, INTERVAL),
        (
            "window above retention is cut",
            "window=48h",
            Duration(24 * HOUR.0),
            INTERVAL,
        ),
        (
            "window below step is raised",
            "window=5s&step=10s",
            INTERVAL,
            INTERVAL,
        ),
        (
            "window rounds down to whole steps",
            "window=95s&step=1m",
            MINUTE,
            MINUTE,
        ),
        (
            "coarse step keeps a whole window",
            "window=1h30m&step=5m",
            Duration(90 * MINUTE.0),
            Duration(5 * MINUTE.0),
        ),
        ("step alone", "step=30s", HOUR, Duration(30 * SECOND.0)),
        ("step spelled as seconds", "step=60s", HOUR, MINUTE),
    ];
    for (name, params, window, step) in cases {
        let got = parse_query(&query(params)).unwrap_or_else(|_| panic!("{name}"));
        assert_eq!(
            got,
            StepQuery {
                window: *window,
                step: *step
            },
            "{name}"
        );
    }
}

#[test]
fn parse_query_rejects_bad_values() {
    let cases: &[(&str, &str, &str)] = &[
        ("step not offered", "step=20s", "invalid_step"),
        ("step too coarse", "step=1h", "invalid_step"),
        ("step not a duration", "step=fast", "invalid_step"),
        ("window not a duration", "window=abc", "invalid_window"),
        ("window zero", "window=0", "invalid_window"),
        ("window negative", "window=-1h", "invalid_window"),
    ];
    for (name, params, code) in cases {
        match parse_query(&query(params)) {
            Err(Failure::Api(error)) => {
                assert_eq!(error.status, StatusCode::BAD_REQUEST, "{name}");
                assert_eq!(error.code, *code, "{name}");
            }
            other => panic!("{name}: want 400 {code}, got {other:?}"),
        }
    }
}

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

#[tokio::test]
async fn handler_empty_history_is_all_nulls() {
    let (handler, _ring) = new_test_handler(Timestamp(1_793_275_200_000));
    let (status, body) = serve(&handler, "/api/v1/admin/metrics?window=30s").await;
    assert_eq!(status, StatusCode::OK);
    let samples = body["samples"].as_array().expect("samples");
    assert_eq!(samples.len(), 3);
    for (i, sample) in samples.iter().enumerate() {
        assert!(sample.is_null(), "sample {i}");
    }
}

#[tokio::test]
async fn handler_bad_step_is_an_api_error() {
    let (handler, _ring) = new_test_handler(Timestamp(1_793_275_200_000));
    let (status, body) = serve(&handler, "/api/v1/admin/metrics?step=7s").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_step");
}
