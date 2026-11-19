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
use crate::timestamp::{Duration, Timestamp, SECOND};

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
    /// Seconds between passes; null when there is no fixed gap (manual scans).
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
}

/// The server timers' records.
pub struct Registry {
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    entries: Mutex<BTreeMap<String, Schedule>>,
}

impl Registry {
    /// A registry on the real clock.
    pub fn new() -> Registry {
        Registry::with_clock(Arc::new(Timestamp::now))
    }

    /// A registry on `now`, for tests.
    pub fn with_clock(now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Registry {
        Registry {
            now,
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    /// Adds a server timer that runs every `cadence`. Until it reports, `next_run`
    /// is null.
    pub fn register(&self, id: &str, label: &str, cadence: Duration, runs_as_task: bool) {
        let entry = Schedule {
            id: id.to_string(),
            label: label.to_string(),
            scope: "server",
            library_id: String::new(),
            cadence_s: Some(cadence.0 / SECOND.0),
            last_run: None,
            next_run: None,
            next_run_reason: "Has not run yet".to_string(),
            runs_as_task,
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

    /// Records a pass of `id` now; the next one is a cadence later.
    pub fn ran(&self, id: &str) {
        let now = (self.now)();
        if let Some(e) = self.entries.lock().expect("schedules").get_mut(id) {
            e.last_run = Some(now);
            e.next_run = Some(now.add(Duration(e.cadence_s.unwrap_or(0) * SECOND.0)));
            e.next_run_reason.clear();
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

/// The schedule of one library's timed scan, by the scan timer's rule: manual
/// (`scan_interval_s` of 0) has no next run; a library never scanned, or past
/// its interval, is due now (the timer checks every 30 seconds).
pub fn scan_schedule(lib: &Library, now: Timestamp) -> Schedule {
    let mut s = Schedule {
        id: format!("scan.{}", lib.id),
        label: format!("Scan {}", lib.name),
        scope: "library",
        library_id: lib.id.clone(),
        cadence_s: None,
        last_run: if lib.last_scan_at.is_zero() {
            None
        } else {
            Some(lib.last_scan_at)
        },
        next_run: None,
        next_run_reason: String::new(),
        runs_as_task: true,
    };
    if lib.scan_interval_s <= 0 {
        s.next_run_reason = "Manual scans only".to_string();
        return s;
    }
    s.cadence_s = Some(lib.scan_interval_s);
    s.next_run = Some(if lib.last_scan_at.is_zero() {
        now
    } else {
        let due = lib
            .last_scan_at
            .add(Duration(lib.scan_interval_s * SECOND.0));
        if due.0 < now.0 {
            now
        } else {
            due
        }
    });
    s
}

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
        add(
            mux,
            "GET /api/v1/admin/schedules",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&handler);
                async move { h.get(request).await }
            },
        );
    }

    /// Every schedule: the server timers by id, then each library's scan by name.
    pub async fn items(&self) -> crate::catalog::Result<Vec<Schedule>> {
        let now = self.registry.now();
        let mut items = self.registry.snapshot();
        let mut libraries = self.libraries.list_libraries().await?;
        libraries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        items.extend(libraries.iter().map(|lib| scan_schedule(lib, now)));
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
