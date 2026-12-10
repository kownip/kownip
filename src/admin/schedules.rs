//! `GET /api/v1/admin/schedules`: when recurring work last ran and next runs,
//! and `POST /api/v1/admin/schedules/{id}/run`: "Run now".
//!
//! The server timers record their passes in a [`Registry`]; a library's scan
//! time is worked out from the library row when the route is read, with the
//! same rule the scan timer uses. A time that cannot be known is `null` with a
//! reason, never a guess.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use moss_catalog::Library;
use moss_platform::api::{self, Failure, Level};
use moss_platform::identity::CurrentUser;
use moss_platform::schedules::{cadence_of, Registry, RunError, Schedule, Started};
use moss_platform::timestamp::Timestamp;
use moss_playback::scan::LibraryLister;

/// The schedule of one library's timed scan, by the scan timer's rule: manual
/// has no next run; a library never scanned, or past its interval, is due now
/// (the timer checks every 30 seconds); a cron library waits for its next time.
pub fn scan_schedule(lib: &Library, now: Timestamp, tz: chrono_tz::Tz) -> Schedule {
    let schedule = lib.schedule();
    let mut s = Schedule {
        id: format!("scan.{}", lib.id),
        label: format!("Scan {}", lib.name),
        scope: "library",
        library_id: lib.id.clone(),
        schedule: schedule.text(),
        cadence_s: cadence_of(&schedule),
        last_run: if lib.last_scan_at.is_zero() {
            None
        } else {
            Some(lib.last_scan_at)
        },
        next_run: None,
        next_run_reason: String::new(),
        runs_as_task: true,
        status: None,
        listener: None,
        mount: None,
    };
    s.next_run =
        moss_platform::schedule::library_next_run(&schedule, &lib.id, lib.last_scan_at, now, tz);
    if s.next_run.is_none() {
        s.next_run_reason = "Manual scans only".to_string();
    }
    s
}

/// The body of `POST /api/v1/admin/schedules/check`.
#[derive(serde::Deserialize)]
struct CheckRequest {
    #[serde(default)]
    schedule: String,
    /// Whether `manual` is a valid answer.
    #[serde(default)]
    allow_manual: bool,
}

/// What a valid schedule means.
#[derive(Debug, Serialize)]
struct CheckBody {
    /// The schedule as moss would store it.
    schedule: String,
    /// `interval`, `cron` or `manual`.
    kind: &'static str,
    /// The server time zone the times are in.
    time_zone: String,
    /// The next runs after now; empty for a manual schedule.
    next_runs: Vec<Timestamp>,
}

/// How many upcoming runs a check lists.
const CHECK_RUNS: usize = 3;

/// The response.
#[derive(Debug, Serialize)]
struct Body {
    items: Vec<Schedule>,
}

/// Serves the endpoint.
pub struct Handler {
    registry: Arc<Registry>,
    libraries: Arc<dyn LibraryLister>,
}

impl Handler {
    /// A handler over the server timers and the libraries.
    pub fn new(registry: Arc<Registry>, libraries: Arc<dyn LibraryLister>) -> Handler {
        Handler {
            registry,
            libraries,
        }
    }

    /// Registers the endpoint on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        api::routes(mux, Arc::new(self))
            .add("GET /api/v1/admin/schedules", Level::Admin, get)
            .add("POST /api/v1/admin/schedules/check", Level::Admin, check)
            .add("POST /api/v1/admin/schedules/{id}/run", Level::Admin, run);
    }

    /// "Run now": a server timer by id, or a library's scan (`scan.<library id>`).
    pub async fn run_now(&self, id: &str, user: &str) -> Result<Started, RunError> {
        let Some(library) = id.strip_prefix("scan.") else {
            return self.registry.run_now(id, user).await;
        };
        let libraries = self
            .libraries
            .list_libraries()
            .await
            .map_err(RunError::failed)?;
        if !libraries.iter().any(|lib| lib.id == library) {
            return Err(RunError::Unknown);
        }
        self.registry.scan_now(library, user).await
    }

    /// Every schedule: the server timers by id, then each library's scan by name.
    pub async fn items(&self) -> moss_catalog::Result<Vec<Schedule>> {
        let now = self.registry.now();
        let mut items = self.registry.snapshot();
        let mut libraries = self.libraries.list_libraries().await?;
        libraries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        items.extend(
            libraries
                .iter()
                .map(|lib| scan_schedule(lib, now, self.registry.zone())),
        );
        Ok(items)
    }
}

async fn get(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let items = h.items().await.map_err(Failure::internal)?;
    Ok(api::write_json(StatusCode::OK, &Body { items }))
}

/// One job a "Run now" started.
#[derive(Debug, Serialize)]
struct StartedJob {
    job_id: String,
    /// The job was already active and now runs first.
    promoted: bool,
}

/// The answer of "Run now".
#[derive(Debug, Serialize)]
struct RunBody {
    jobs: Vec<StartedJob>,
}

/// Starts a schedule's job at `requested`, or raises the active one.
async fn run(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    match h.run_now(&id, &user.id).await {
        Ok(started) => Ok(api::write_json(
            StatusCode::ACCEPTED,
            &RunBody {
                jobs: started
                    .into_iter()
                    .map(|(job, promoted)| StartedJob {
                        job_id: job.id,
                        promoted,
                    })
                    .collect(),
            },
        )),
        Err(RunError::Unknown) => {
            Err(api::not_found("schedule", &id, "no schedule has this id").into())
        }
        Err(RunError::NotRunnable) => {
            Err(api::conflict(api::ErrorCode::NotRunnable, "this schedule starts no job").into())
        }
        Err(RunError::Off(code, message)) => Err(api::conflict(code, message).into()),
        Err(RunError::Failed(e)) => Err(Failure::internal(RunFailed(e))),
    }
}

/// A "Run now" whose job could not start.
#[derive(Debug, thiserror::Error)]
#[error("schedules: run now: {0}")]
struct RunFailed(String);

/// Checks a schedule text and lists its next runs, without storing anything.
async fn check(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    use moss_platform::schedule::Schedule as Plan;
    let body: CheckRequest = api::decode_json(request).await?;
    let plan = Plan::parse(&body.schedule, body.allow_manual)
        .map_err(|message| api::bad_request(api::ErrorCode::InvalidSchedule, message))?;
    let zone = h.registry.zone();
    let kind = match plan {
        Plan::Manual => "manual",
        Plan::Every(_) => "interval",
        Plan::Cron(_) => "cron",
    };
    Ok(api::write_json(
        StatusCode::OK,
        &CheckBody {
            schedule: plan.text(),
            kind,
            time_zone: zone.name().to_string(),
            next_runs: plan.next_runs(h.registry.now(), zone, CHECK_RUNS),
        },
    ))
}

#[cfg(test)]
mod tests;
