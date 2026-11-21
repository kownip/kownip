//! `GET /api/v1/admin/metrics`. Port of
//! `internal/admin/metricshistory/http.go`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::platform::api::{self, Failure, Query};
use crate::server::{add, Level};
use crate::timestamp::{Duration, Timestamp};

use super::{Ring, Sample, INTERVAL, RETENTION};

/// The window a request gets when it names none.
pub const DEFAULT_WINDOW: Duration = Duration(crate::timestamp::HOUR.0);
/// The step a request gets when it names none.
pub const DEFAULT_STEP: Duration = INTERVAL;

/// The bucket sizes a request may ask for. Each is a multiple of [`INTERVAL`],
/// so every bucket holds whole samples.
fn steps() -> [Duration; 4] {
    [
        Duration(10 * crate::timestamp::SECOND.0),
        Duration(30 * crate::timestamp::SECOND.0),
        Duration(crate::timestamp::MINUTE.0),
        Duration(5 * crate::timestamp::MINUTE.0),
    ]
}

/// A request's window and step after clamping. `window` is a multiple of
/// `step`, so the response covers exactly the buckets it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepQuery {
    /// The window the request asks for.
    pub window: Duration,
    /// The bucket size.
    pub step: Duration,
}

/// Reads the window and step parameters. An absent parameter takes its
/// default. A window above [`RETENTION`] is cut to it, one below the step is
/// raised to the step, and the rest is rounded down to whole buckets.
pub fn parse_query(values: &Query) -> Result<StepQuery, Failure> {
    let mut step = DEFAULT_STEP;
    if let Some(raw) = values.get("step") {
        if !raw.is_empty() {
            match Duration::parse(raw) {
                Ok(d) if steps().contains(&d) => step = d,
                _ => {
                    return Err(Failure::Api(
                        api::Invalid::new("step", api::Expected::OneOf, api::Got::Unknown)
                            .allowed(["10s", "30s", "1m", "5m"])
                            .error(
                                api::ErrorCode::InvalidStep,
                                "step must be one of 10s, 30s, 1m, 5m",
                            ),
                    ))
                }
            }
        }
    }

    let mut window = DEFAULT_WINDOW;
    if let Some(raw) = values.get("window") {
        if !raw.is_empty() {
            match Duration::parse(raw) {
                Ok(d) if d.0 > 0 => window = d,
                _ => {
                    return Err(Failure::Api(
                        api::Invalid::new("window", api::Expected::Duration, api::Got::Invalid)
                            .error(
                                api::ErrorCode::InvalidWindow,
                                "window must be a positive duration such as 1h",
                            ),
                    ))
                }
            }
        }
    }
    window = if window.0 < RETENTION.0 {
        window
    } else {
        RETENTION
    };
    window = if window.0 < step.0 { step } else { window };
    window = Duration(window.0 - window.0 % step.0);
    Ok(StepQuery { window, step })
}

/// Serves `GET /api/v1/admin/metrics`.
pub struct Handler {
    ring: Arc<Ring>,
    now: Box<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Handler {
    /// Builds the handler over `ring`.
    pub fn new(ring: Arc<Ring>) -> Handler {
        Handler {
            ring,
            now: Box::new(Timestamp::now),
        }
    }

    /// Replaces the clock; the tests pin it.
    pub fn with_now(mut self, now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Handler {
        self.now = Box::new(now);
        self
    }

    /// Registers the endpoint on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        let h = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/metrics",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.get(request).await }
            },
        );
    }

    pub(crate) async fn get(&self, request: Request) -> Response {
        let values = match Query::parse(request.uri().query().unwrap_or_default()) {
            Ok(values) => values,
            Err(failure) => return api::write_error(failure),
        };
        let q = match parse_query(&values) {
            Ok(q) => q,
            Err(failure) => return api::write_error(failure),
        };

        let series = self.ring.series((self.now)(), q.window, q.step);
        let samples: Vec<Option<SampleJson>> = series.iter().map(to_json).collect();
        api::write_json(
            StatusCode::OK,
            &Response_ {
                window_s: q.window.0 / 1_000_000_000,
                step_s: q.step.0 / 1_000_000_000,
                samples,
            },
        )
    }
}

#[derive(Serialize)]
struct CpuJson {
    process_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_pct: Option<f64>,
}

#[derive(Serialize)]
struct NetJson {
    out_bytes_per_s: f64,
}

/// One bucket. A `None` element is a bucket with no sample, so it is never
/// written as an object.
#[derive(Serialize)]
struct SampleJson {
    time: Timestamp,
    cpu: CpuJson,
    net: NetJson,
    #[serde(skip_serializing_if = "Option::is_none")]
    streams: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcodes: Option<i64>,
}

#[derive(Serialize)]
struct Response_ {
    window_s: i64,
    step_s: i64,
    samples: Vec<Option<SampleJson>>,
}

fn to_json(sample: &Option<Sample>) -> Option<SampleJson> {
    let sample = sample.as_ref()?;
    Some(SampleJson {
        time: sample.time,
        cpu: CpuJson {
            process_pct: sample.process_pct,
            host_pct: sample.host_pct,
        },
        net: NetJson {
            out_bytes_per_s: sample.out_bytes_per_s,
        },
        streams: sample.streams,
        transcodes: sample.transcodes,
    })
}
