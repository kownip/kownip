//! `GET /api/v1/admin/schedules`: when recurring work last ran and next runs.
//!
//! The runners are plain timers (the changes feed, the title sweep, the history
//! prune, the scan timer). Each server timer records its passes in a
//! [`Registry`]; a library's scan time is worked out from the library row when
//! the route is read, with the same rule the scan timer uses. A time that cannot
//! be known is `null` with a reason, never a guess.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::catalog::Library;
use crate::platform::api;
use crate::scan::LibraryLister;
use crate::server::{add, Level};
use crate::timestamp::Timestamp;

/// One recurring runner, as the route lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Schedule {
    /// A stable id: `metadata.changes`, `metadata.sweep`, `tasks.prune`, `scan.<library id>`.
    pub id: String,
    /// A short name for people.
    pub label: String,
    /// `server` or `library`.
    pub scope: &'static str,
    /// The library a `library` schedule belongs to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub library_id: String,
    /// The schedule as text: an interval such as `6h0m0s`, a cron schedule such
    /// as `0 3 * * *`, or `manual`.
    pub schedule: String,
    /// Seconds between passes; null when there is no fixed gap (a cron
    /// schedule, manual scans).
    pub cadence_s: Option<i64>,
    /// When it last ran; null when it has not.
    pub last_run: Option<Timestamp>,
    /// When it runs next; null when that is not known, with `next_run_reason`.
    pub next_run: Option<Timestamp>,
    /// Why `next_run` is null.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next_run_reason: String,
    /// Whether a pass starts a job or task (it then shows on the Jobs page).
    pub runs_as_task: bool,
    /// How the last pass went, for a runner that reports it (the `.strm`
    /// export); absent for the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<RunStatus>,
    /// The state of a server that listens rather than runs passes (the NFS
    /// export, `export.nfs`); absent for the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listener: Option<ListenerStatus>,
    /// The state of the library mount (`export.mount`); absent for the
    /// others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount: Option<MountStatus>,
}

/// The state of the library mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MountStatus {
    /// `off`, `mounting`, `mounted`, `error` or `unsupported`.
    pub state: MountState,
    /// The folder it is mounted at, or would be; null when no folder is set
    /// or the export is off.
    pub path: Option<String>,
    /// When it entered this state.
    pub since: Timestamp,
    /// Why it is in `error` or `unsupported`; null in the other states.
    pub error: Option<String>,
    /// Something to know about the working mount, such as that only the
    /// user moss runs as can read it; null when there is nothing, and in
    /// the states other than `mounted`.
    pub note: Option<String>,
    /// The last error since moss started, also after a recovery; null when
    /// there was none.
    pub last_error: Option<String>,
    /// When the last error happened.
    pub last_error_at: Option<Timestamp>,
}

/// What the library mount is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MountState {
    /// No folder is set, or the export is off: nothing is mounted.
    Off,
    /// The first mount is being made.
    Mounting,
    /// Mounted, and the last health check passed.
    Mounted,
    /// Not mounted, or not answering; it is retried with backoff.
    Error,
    /// This platform, or this build, cannot mount.
    Unsupported,
}

/// The state of a listening server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ListenerStatus {
    /// Whether it accepts connections now.
    pub listening: bool,
    /// The port it listens on, or would when turned on.
    pub port: u16,
    /// Why it is not listening although it is turned on (the port is
    /// taken, the listener failed); null otherwise.
    pub error: Option<String>,
}

/// How a runner's last pass went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RunStatus {
    /// `ok`, `error` (the pass could not run, or some files failed) or `off`
    /// (the runner is turned off; the pass did nothing).
    pub state: &'static str,
    /// What happened, in words.
    pub message: String,
    /// The files the pass wrote.
    pub files_written: u64,
    /// The files the pass removed.
    pub files_removed: u64,
    /// The files the pass could not write or remove.
    pub errors: u64,
}

/// The server timers' records.
pub struct Registry {
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    entries: Mutex<BTreeMap<String, Schedule>>,
    zone: Arc<crate::schedule::ServerZone>,
}

impl Registry {
    /// Uses `zone` for cron times.
    pub fn with_zone(mut self, zone: Arc<crate::schedule::ServerZone>) -> Registry {
        self.zone = zone;
        self
    }

    /// The server time zone.
    pub fn zone(&self) -> chrono_tz::Tz {
        self.zone.get()
    }

    /// A registry on the real clock.
    pub fn new() -> Registry {
        Registry::with_clock(Arc::new(Timestamp::now))
    }

    /// A registry on `now`, for tests.
    pub fn with_clock(now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Registry {
        Registry {
            now,
            entries: Mutex::new(BTreeMap::new()),
            zone: Arc::new(crate::schedule::ServerZone::default()),
        }
    }

    /// Adds a server timer on `schedule`. Until it reports, `next_run` is null.
    pub fn register(
        &self,
        id: &str,
        label: &str,
        schedule: &crate::schedule::Schedule,
        runs_as_task: bool,
    ) {
        let entry = Schedule {
            id: id.to_string(),
            label: label.to_string(),
            scope: "server",
            library_id: String::new(),
            schedule: schedule.text(),
            cadence_s: cadence_of(schedule),
            last_run: None,
            next_run: None,
            next_run_reason: "Has not run yet".to_string(),
            runs_as_task,
            status: None,
            listener: None,
            mount: None,
        };
        self.entries
            .lock()
            .expect("schedules")
            .insert(id.to_string(), entry);
    }

    /// Records that the timer `id` is due to run first at `at`.
    pub fn planned(&self, id: &str, at: Timestamp) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.next_run = Some(at);
            e.next_run_reason.clear();
        }
    }

    /// Records a pass of `id` now.
    pub fn ran(&self, id: &str) {
        let now = (self.now)();
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.last_run = Some(now);
        }
    }

    /// Changes the schedule of `id`. The next run stays unknown until the timer plans it.
    pub fn set_schedule(&self, id: &str, schedule: &crate::schedule::Schedule) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.schedule = schedule.text();
            e.cadence_s = cadence_of(schedule);
            e.next_run = None;
            e.next_run_reason = "Not planned yet".to_string();
        }
    }

    /// Records how the last pass of `id` went.
    pub fn set_status(&self, id: &str, status: RunStatus) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.status = Some(status);
        }
    }

    /// Records the state of the listening server `id`.
    pub fn set_listener(&self, id: &str, listener: ListenerStatus) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.listener = Some(listener);
        }
    }

    /// Records the state of the library mount `id`.
    pub fn set_mount(&self, id: &str, mount: MountStatus) {
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.mount = Some(mount);
        }
    }

    /// The server timers, by id.
    pub fn snapshot(&self) -> Vec<Schedule> {
        self.entries
            .lock()
            .expect("schedules")
            .values()
            .cloned()
            .collect()
    }

    /// The clock the registry reads.
    pub fn now(&self) -> Timestamp {
        (self.now)()
    }
}

impl Default for Registry {
    fn default() -> Registry {
        Registry::new()
    }
}

fn cadence_of(schedule: &crate::schedule::Schedule) -> Option<i64> {
    match schedule.every_seconds() {
        0 => None,
        n => Some(n),
    }
}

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
    s.next_run = crate::schedule::library_next_run(&schedule, &lib.id, lib.last_scan_at, now, tz);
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
        let handler = Arc::new(self);
        let checker = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/schedules",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&handler);
                async move { h.get(request).await }
            },
        );
        add(
            mux,
            "POST /api/v1/admin/schedules/check",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&checker);
                async move { h.check(request).await }
            },
        );
    }

    /// Checks a schedule text and lists its next runs, without storing anything.
    async fn check(&self, request: Request) -> Response {
        use crate::schedule::Schedule as Plan;
        let body: CheckRequest = match api::decode_json(request).await {
            Ok(body) => body,
            Err(e) => return api::write_error(e),
        };
        let plan = match Plan::parse(&body.schedule, body.allow_manual) {
            Ok(plan) => plan,
            Err(message) => {
                return api::write_error(
                    api::bad_request(api::ErrorCode::InvalidSchedule, message).into(),
                )
            }
        };
        let zone = self.registry.zone();
        let kind = match plan {
            Plan::Manual => "manual",
            Plan::Every(_) => "interval",
            Plan::Cron(_) => "cron",
        };
        api::write_json(
            StatusCode::OK,
            &CheckBody {
                schedule: plan.text(),
                kind,
                time_zone: zone.name().to_string(),
                next_runs: plan.next_runs(self.registry.now(), zone, CHECK_RUNS),
            },
        )
    }

    /// Every schedule: the server timers by id, then each library's scan by name.
    pub async fn items(&self) -> crate::catalog::Result<Vec<Schedule>> {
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

    async fn get(&self, _request: Request) -> Response {
        match self.items().await {
            Ok(items) => api::write_json(StatusCode::OK, &Body { items }),
            Err(e) => api::write_error(api::Failure::internal(e)),
        }
    }
}

#[cfg(test)]
mod tests;
