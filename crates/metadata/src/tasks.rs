//! Metadata as scheduler tasks: the `metadata.movie`, `metadata.series`,
//! their `_details`, `metadata.title_art` and `metadata.changes` kinds, the scan's hand-off, and the timed feed refresh.
//! Port of `internal/catalog/metadata/tasks.go`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{ChangesProvider, Error, Outcome, Result, Service};
use moss_catalog::Library;
use moss_jobs::tasks::{
    self, Clock, JobSpec, Kind, NewTask, Priority, Runtime, Scheduler, Task, TaskFailure,
};
use moss_platform::schedule::{Schedule, ServerZone};
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MINUTE, SECOND};

/// Called with the time of the next planned pass.
type PlanHook = Arc<dyn Fn(Timestamp) + Send + Sync>;

/// The library's metadata job; its key is the library id.
pub const JOB_KIND: &str = "metadata";
/// One movie's metadata and artwork; its key is the movie id. In a job it
/// queues the movie's [`KIND_MOVIE_DETAILS`]; on its own it does that work too.
pub const KIND_MOVIE: &str = "metadata.movie";
/// One series' metadata and artwork; its key is the series id. In a job it
/// queues the series' [`KIND_SERIES_DETAILS`]; on its own it does that work too.
pub const KIND_SERIES: &str = "metadata.series";
/// One movie's credits; its key is the movie id.
pub const KIND_MOVIE_DETAILS: &str = "metadata.movie_details";
/// One series' credits, seasons and episodes; its key is the series id.
pub const KIND_SERIES_DETAILS: &str = "metadata.series_details";
/// The poster, backdrop and logo of a requested title, stored on its
/// metadata row; its key is the `titles_metadata` id.
pub const KIND_TITLE_ART: &str = "metadata.title_art";
/// Reads a provider's changes feed; its key is the provider name.
pub const KIND_CHANGES: &str = "metadata.changes";
/// The job key prefix of the timed refresh.
pub const CHANGES_KEY: &str = "changes:";
/// The `provider_sync` scope of the feed.
pub const SYNC_SCOPE: &str = "changes";
/// A title task's timeout (provisional).
pub const TASK_TIMEOUT: Duration = Duration(2 * MINUTE.0);
/// Children enqueued per call.
pub const CHANGES_PAGE: usize = 500;
/// How often `run_timed` starts a refresh.
pub const DEFAULT_TICK: Duration = Duration(24 * HOUR.0);

/// The retry policy of the metadata kinds: 3 attempts, the first retry 5
/// minutes after the first failure and the second an hour after the second.
pub fn metadata_backoff() -> Arc<dyn Fn(i64) -> Duration + Send + Sync> {
    Arc::new(tasks::steps(&[Duration(5 * MINUTE.0), HOUR]))
}

/// What [`register`] needs besides the service.
#[derive(Clone, Default)]
pub struct Deps {
    /// The providers with a changes feed, for the timed refresh.
    pub feeds: Vec<Arc<dyn ChangesProvider>>,
    /// The time source; `None` means the real one. Use the scheduler's clock so
    /// tests drive both.
    pub clock: Option<Arc<dyn Clock>>,
    /// The server time zone; `None` means UTC.
    pub zone: Option<Arc<ServerZone>>,
}

/// Runs metadata on the task scheduler. [`register`] returns it.
pub struct Tasks {
    pub(super) svc: Arc<Service>,
    pub(super) sched: Arc<Scheduler>,
    pub(super) feeds: Vec<Arc<dyn ChangesProvider>>,
    pub(super) clock: Arc<dyn Clock>,
    /// Whether the timed refresh's first pass already ran. The app runs it
    /// before it starts serving, and `run_timed` then skips its own first pass
    /// instead of starting a second job for a feed whose job already finished.
    pub(super) first_pass: std::sync::atomic::AtomicBool,
    /// Called after each timed pass (the schedule view records it).
    pass_hook: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// When timed passes run: the administrator's setting.
    changes_schedule: std::sync::Mutex<Schedule>,
    /// The server time zone, which cron schedules run in.
    zone: Arc<ServerZone>,
    /// Wakes `run_timed` to plan again, when the schedule or the zone changes.
    replan: tokio::sync::Notify,
    /// Called with the time of the next timed pass each time it is planned.
    plan_hook: std::sync::Mutex<Option<PlanHook>>,
    /// Frame posters, when they are on: each title's lookup hands the title
    /// over when it ends ([`super::frameposter::tasks::Tasks::after_title`]).
    frame_posters: std::sync::OnceLock<Arc<super::frameposter::tasks::Tasks>>,
}

impl std::fmt::Debug for Tasks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("metadata::Tasks").finish_non_exhaustive()
    }
}

/// Adds the metadata kinds to `scheduler` and returns the handle the app and
/// the scan use to start jobs.
pub fn register(scheduler: &Arc<Scheduler>, svc: Arc<Service>, deps: Deps) -> Arc<Tasks> {
    let clock = deps.clock.unwrap_or_else(|| Arc::new(tasks::RealClock));
    let tasks = Arc::new(Tasks {
        svc: Arc::clone(&svc),
        sched: Arc::clone(scheduler),
        feeds: deps.feeds,
        clock,
        first_pass: std::sync::atomic::AtomicBool::new(false),
        pass_hook: std::sync::Mutex::new(None),
        changes_schedule: std::sync::Mutex::new(Schedule::Every(DEFAULT_TICK)),
        zone: deps.zone.unwrap_or_default(),
        replan: tokio::sync::Notify::new(),
        plan_hook: std::sync::Mutex::new(None),
        frame_posters: std::sync::OnceLock::new(),
    });
    for (name, series) in [(KIND_MOVIE, false), (KIND_SERIES, true)] {
        let service = Arc::clone(&svc);
        let me = Arc::clone(&tasks);
        let kind = Kind {
            lanes: vec![tasks::LANE_TMDB.to_string()],
            timeout: TASK_TIMEOUT,
            backoff: Some(metadata_backoff()),
            ..Kind::new(name, move |task, rt| {
                let service = Arc::clone(&service);
                let me = Arc::clone(&me);
                Box::pin(async move {
                    let cancel = rt.cancel_token();
                    // A library job shows every title first and leaves the
                    // details, which take long, to a task of their own. A
                    // title refreshed by itself gets both at once.
                    let split = !task.job_id.is_empty();
                    // Go marks the whole refresh as task traffic and passes the
                    // task's context to the provider.
                    let ((outcome, error), details) = super::with_cancel(
                        cancel.clone(),
                        super::task_traffic(async {
                            match (split, series) {
                                (true, true) => {
                                    let (o, d) = service.identify_series(&task.key, &cancel).await;
                                    (o, d.map(|d| NewTask::new(KIND_SERIES_DETAILS, &d.id)))
                                }
                                (true, false) => {
                                    let (o, d) = service.identify_movie(&task.key, &cancel).await;
                                    (o, d.map(|d| NewTask::new(KIND_MOVIE_DETAILS, &d.id)))
                                }
                                (false, true) => {
                                    (service.refresh_series(&task.key, &cancel).await, None)
                                }
                                (false, false) => {
                                    (service.refresh_movie(&task.key, &cancel).await, None)
                                }
                            }
                        }),
                    )
                    .await;
                    if let Some(e) = error {
                        return title_error(e, &rt);
                    }
                    if let Some(details) = details {
                        rt.enqueue(vec![details])
                            .await
                            .map_err(|e| TaskFailure::plain(e.to_string()))?;
                    }
                    if let Some(outcome) = outcome {
                        add_counts(&rt, outcome).await;
                    }
                    // The lookup stored the title's art, if it has any: one
                    // without a poster gets a frame of its video.
                    if let Some(frames) = me.frame_posters.get() {
                        let owner = if series {
                            moss_catalog::OWNER_SERIES
                        } else {
                            moss_catalog::OWNER_MOVIE
                        };
                        frames.after_title(&rt, owner, &task.key).await;
                    }
                    Ok(())
                })
            })
        };
        let _ = scheduler.register(kind);
    }
    for (name, series) in [(KIND_MOVIE_DETAILS, false), (KIND_SERIES_DETAILS, true)] {
        let service = Arc::clone(&svc);
        let _ = scheduler.register(Kind {
            lanes: vec![tasks::LANE_TMDB_DETAILS.to_string()],
            after: vec![KIND_MOVIE.to_string(), KIND_SERIES.to_string()],
            timeout: TASK_TIMEOUT,
            backoff: Some(metadata_backoff()),
            ..Kind::new(name, move |task, rt| {
                let service = Arc::clone(&service);
                Box::pin(async move {
                    let cancel = rt.cancel_token();
                    let stored = super::with_cancel(
                        cancel.clone(),
                        super::task_traffic(async {
                            if series {
                                service.refresh_series_details(&task.key, &cancel).await
                            } else {
                                service.refresh_movie_details(&task.key, &cancel).await
                            }
                        }),
                    )
                    .await;
                    stored.or_else(|e| title_error(e, &rt))
                })
            })
        });
    }
    // One attempt: a title whose art cannot be fetched shows none, and the
    // next request of it (or the library refresh, once it is added) tries
    // again.
    let service = Arc::clone(&svc);
    let _ = scheduler.register(Kind {
        lanes: vec![tasks::LANE_TMDB.to_string()],
        timeout: TASK_TIMEOUT,
        max_attempts: 1,
        ..Kind::new(KIND_TITLE_ART, move |task, rt| {
            let service = Arc::clone(&service);
            Box::pin(async move {
                let cancel = rt.cancel_token();
                let stored = super::with_cancel(
                    cancel.clone(),
                    super::task_traffic(service.store_title_art(&task.key, &cancel)),
                )
                .await;
                stored.map_err(|e| {
                    tracing::warn!(title = %task.key, error = %e,
                        "metadata: cannot store the requested title's art");
                    TaskFailure::plain(e.to_string())
                })
            })
        })
    });
    let changes = Arc::clone(&tasks);
    let changes_kind = Kind {
        lanes: vec![tasks::LANE_TMDB.to_string()],
        timeout: TASK_TIMEOUT,
        backoff: Some(metadata_backoff()),
        ..Kind::new(KIND_CHANGES, move |task, rt| {
            let changes = Arc::clone(&changes);
            Box::pin(async move { changes.changes(task, rt).await })
        })
    };
    let _ = scheduler.register(changes_kind);
    tasks
}

/// The metadata job result: how the finished tasks ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Titles that matched.
    pub matched: i64,
    /// Titles no provider matched.
    pub unmatched: i64,
    /// Titles left alone.
    pub skipped: i64,
    /// Titles the feed named that moss holds; only the timed refresh sets it.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub changed: i64,
}

fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}

async fn add_counts(rt: &Runtime, outcome: Outcome) {
    rt.set_result(|previous| {
        let mut counts = match previous {
            Some(value) => serde_json::from_str::<Counts>(value.get()).unwrap_or_default(),
            None => Counts::default(),
        };
        match outcome {
            Outcome::Matched => counts.matched += 1,
            Outcome::Unmatched => counts.unmatched += 1,
            Outcome::Skipped => counts.skipped += 1,
        }
        tasks::to_raw(&counts)
    })
    .await;
}

/// How a title's task ends after `error`.
fn title_error(error: Error, rt: &Runtime) -> std::result::Result<(), TaskFailure> {
    // A title that no longer exists is done. After a cancel, the worker reads
    // the cancel cause.
    if error.is_not_found() && !rt.cancel_token().is_cancelled() {
        return Ok(());
    }
    Err(classify(error, rt))
}

/// Maps a service error to the scheduler's outcomes: a provider outage pauses
/// the lane, anything else retries. A vanished title is handled by the caller
/// (Go's `classify` returns nil for it).
fn classify(error: Error, rt: &Runtime) -> TaskFailure {
    if rt.cancel_token().is_cancelled() {
        return TaskFailure::plain(error.to_string());
    }
    if error.is_unavailable() {
        return TaskFailure::unavailable(error.to_string());
    }
    TaskFailure::plain(error.to_string())
}

/// Names a title by owner kind and id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleRef {
    /// [`moss_catalog::OWNER_MOVIE`] or [`moss_catalog::OWNER_SERIES`].
    pub kind: String,
    /// The movie's or series' id.
    pub id: String,
}

impl TitleRef {
    /// The task that refreshes this title.
    fn task(&self) -> Result<NewTask> {
        match self.kind.as_str() {
            moss_catalog::OWNER_MOVIE => Ok(NewTask::new(KIND_MOVIE, &self.id)),
            moss_catalog::OWNER_SERIES => Ok(NewTask::new(KIND_SERIES, &self.id)),
            other => Err(Error::message(format!(
                "metadata: unknown owner kind {other:?}"
            ))),
        }
    }
}

fn new_tasks(refs: &[TitleRef]) -> Result<Vec<NewTask>> {
    refs.iter().map(TitleRef::task).collect()
}

/// What a scan's hand-off needs from a task runtime: starting or joining the
/// library's metadata job. Go's `HandOff` took the `tasks.Runtime` interface.
#[async_trait::async_trait]
pub trait JobEnqueuer: Send + Sync {
    /// Starts or joins `spec`'s job with `tasks` (Go's `Runtime.EnqueueInto`).
    async fn enqueue_into(&self, spec: JobSpec, tasks: Vec<NewTask>) -> tasks::Result<()>;
}

#[async_trait::async_trait]
impl JobEnqueuer for Runtime {
    async fn enqueue_into(&self, spec: JobSpec, tasks: Vec<NewTask>) -> tasks::Result<()> {
        Runtime::enqueue_into(self, spec, tasks).await
    }
}

/// How a scan passes titles to metadata: one task per title into the library's
/// metadata job (started, or joined and raised to `priority`), unless the
/// library's automatic-lookup switch is off.
pub async fn hand_off(
    rt: &dyn JobEnqueuer,
    lib: &Library,
    priority: Priority,
    titles: Vec<TitleRef>,
) -> Result<usize> {
    if !lib.auto_metadata || titles.is_empty() {
        return Ok(0);
    }
    let tasks = new_tasks(&titles)?;
    rt.enqueue_into(
        JobSpec {
            kind: JOB_KIND.to_string(),
            key: lib.id.clone(),
            subject: None,
            priority,
            created_by: String::new(),
            params: None,
        },
        tasks,
    )
    .await
    .map_err(|e| Error::Catalog(moss_catalog::Error::Message(format!("metadata: {e}"))))?;
    Ok(titles.len())
}

impl Tasks {
    /// Hands each title to `frames` when its lookup ends. Call it once, at
    /// start-up.
    pub fn set_frame_posters(&self, frames: Arc<super::frameposter::tasks::Tasks>) {
        let _ = self.frame_posters.set(frames);
    }

    /// Starts the library's metadata job with one task per title that is not a
    /// manual match, or joins and raises the active one.
    pub async fn start_library(
        &self,
        library_id: &str,
        priority: Priority,
        created_by: &str,
    ) -> Result<(tasks::Job, bool)> {
        let lib = self
            .svc
            .store
            .get_library(library_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: get library"))?;
        let mut refs = Vec::new();
        if lib.kind == moss_catalog::KIND_SHOWS {
            let series = self
                .svc
                .store
                .list_series(library_id)
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: list series"))?;
            for show in series {
                if show.match_status != moss_catalog::MATCH_MANUAL {
                    refs.push(TitleRef {
                        kind: moss_catalog::OWNER_SERIES.to_string(),
                        id: show.id,
                    });
                }
            }
        } else {
            let movies = self
                .svc
                .store
                .list_movies(library_id)
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: list movies"))?;
            for movie in movies {
                if movie.match_status != moss_catalog::MATCH_MANUAL {
                    refs.push(TitleRef {
                        kind: moss_catalog::OWNER_MOVIE.to_string(),
                        id: movie.id,
                    });
                }
            }
        }
        let seed = new_tasks(&refs)?;
        self.sched
            .start_job(
                &JobSpec {
                    kind: JOB_KIND.to_string(),
                    key: library_id.to_string(),
                    subject: None,
                    priority,
                    created_by: created_by.to_string(),
                    params: None,
                },
                seed,
            )
            .await
            .map_err(tasks_error)
    }

    /// The newest metadata job of a library.
    pub async fn latest_library(&self, library_id: &str) -> Result<Option<tasks::Job>> {
        self.sched
            .store()
            .latest_job(JOB_KIND, library_id)
            .await
            .map_err(tasks_error)
    }

    /// The per-title refresh: one standalone task at
    /// [`Priority::Requested`].
    pub async fn refresh_title(&self, reference: &TitleRef) -> Result<()> {
        let task = reference.task()?;
        self.sched
            .enqueue(Priority::Requested, vec![task])
            .await
            .map_err(tasks_error)
    }

    /// Refreshes series `id` in this task, as an administrator's change
    /// needs it done before the answer (a new episode order moves the
    /// rows). A refresh that did not match the series is not an error.
    pub async fn refresh_series_now(&self, id: &str) -> Result<()> {
        let cancel = tokio_util::sync::CancellationToken::new();
        let (_, error) =
            super::with_cancel(cancel.clone(), self.svc.refresh_series(id, &cancel)).await;
        error.map_or(Ok(()), Err)
    }

    /// Queues the download of the poster, backdrop and logo of the title row
    /// `metadata_id` (see [`Service::store_title_art`]). A pending task for
    /// the same title absorbs the call.
    pub async fn queue_title_art(&self, metadata_id: &str) -> Result<()> {
        self.sched
            .enqueue(
                Priority::Requested,
                vec![NewTask::new(KIND_TITLE_ART, metadata_id)],
            )
            .await
            .map_err(tasks_error)
    }

    /// Starts the timed refresh for one provider's feed.
    pub async fn start_changes(
        &self,
        provider: &str,
        priority: Priority,
    ) -> Result<(tasks::Job, bool)> {
        self.sched
            .start_job(
                &JobSpec {
                    kind: JOB_KIND.to_string(),
                    key: format!("{CHANGES_KEY}{provider}"),
                    subject: None,
                    priority,
                    created_by: String::new(),
                    params: None,
                },
                vec![NewTask::new(KIND_CHANGES, provider)],
            )
            .await
            .map_err(tasks_error)
    }

    /// Starts the changes job of every feed at `priority`, or raises the
    /// active ones.
    pub async fn start_changes_all(&self, priority: Priority) -> Result<Vec<(tasks::Job, bool)>> {
        let mut started = Vec::new();
        for feed in &self.feeds {
            started.push(self.start_changes(feed.name(), priority).await?);
        }
        Ok(started)
    }

    /// Starts the timed refresh's first pass now, if it is due.
    ///
    /// Go's `RunTimed` runs its first pass in the goroutine `app.New` starts,
    /// which is scheduled while `app.New` is still building the server, so the
    /// job exists before the first request. A task spawned mid-construction can
    /// still be pending when the listener accepts, and the replay's first
    /// metrics scrape then misses the job's metrics; the app therefore calls
    /// this before it returns. The spawned loop's own first pass then only
    /// promotes the job it finds (dedup by kind and key).
    ///
    /// An interval schedule starts a pass only when it is overdue, so a restart
    /// soon after a pass adds no job. A cron schedule never starts one here:
    /// a time moss slept through is skipped.
    pub async fn start_changes_now(&self) {
        self.start_if_overdue().await;
        self.first_pass
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    async fn start_if_overdue(&self) {
        let Schedule::Every(every) = self.changes_schedule() else {
            return;
        };
        let now = self.clock.now();
        let mut started = false;
        for feed in &self.feeds {
            let last = self
                .svc
                .store
                .provider_sync_at(feed.name(), SYNC_SCOPE)
                .await
                .ok()
                .flatten();
            let overdue = match last {
                None => true,
                Some(last) => last.add(every).0 <= now.0,
            };
            if overdue {
                let _ = self.start_changes(feed.name(), Priority::Normal).await;
                started = true;
            }
        }
        if started {
            self.passed();
        }
    }

    async fn start_all(&self) {
        for feed in &self.feeds {
            let _ = self.start_changes(feed.name(), Priority::Normal).await;
        }
        self.passed();
    }

    /// Calls `hook` after every timed pass of the changes feeds.
    pub fn set_pass_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.pass_hook.lock().expect("metadata: pass hook") = Some(hook);
    }

    /// Calls `hook` with the time of the next timed pass, each time it is planned.
    pub fn set_plan_hook(&self, hook: Arc<dyn Fn(Timestamp) + Send + Sync>) {
        *self.plan_hook.lock().expect("metadata: plan hook") = Some(hook);
    }

    fn passed(&self) {
        let hook = self.pass_hook.lock().expect("metadata: pass hook").clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// When timed passes run.
    pub fn changes_schedule(&self) -> Schedule {
        self.changes_schedule
            .lock()
            .expect("metadata: changes schedule")
            .clone()
    }

    /// Sets when timed passes run. The wait in progress restarts on the new
    /// schedule and starts no pass.
    pub fn set_changes_schedule(&self, schedule: Schedule) {
        *self
            .changes_schedule
            .lock()
            .expect("metadata: changes schedule") = schedule;
        self.replan.notify_one();
    }

    /// Plans the next pass again, after the server time zone changed.
    pub fn zone_changed(&self) {
        self.replan.notify_one();
    }

    /// When the next timed pass runs. An interval counts from the last pass,
    /// which survives a restart; a cron schedule waits for its next time.
    async fn next_pass(&self) -> Timestamp {
        let now = self.clock.now();
        let schedule = self.changes_schedule();
        if let (Schedule::Every(every), Some(feed)) = (&schedule, self.feeds.first()) {
            let last = self
                .svc
                .store
                .provider_sync_at(feed.name(), SYNC_SCOPE)
                .await
                .ok()
                .flatten();
            if let Some(last) = last {
                let due = last.add(*every);
                // Never sooner than a second from now: an overdue pass has just run.
                return Timestamp(due.0.max(now.add(SECOND).0));
            }
        }
        schedule
            .next_after(now, self.zone.get())
            .unwrap_or_else(|| now.add(DEFAULT_TICK))
    }

    /// Starts the timed refresh of every feed on the changes schedule, until
    /// `cancel` ends. The first pass runs if an interval is overdue.
    pub async fn run_timed(self: &Arc<Self>, cancel: CancellationToken) {
        // The first pass started already when the app ran it before serving;
        // starting another would queue a second job for the same feed, because
        // the first one may have finished by now. Later passes always run.
        let first_done = self
            .first_pass
            .swap(true, std::sync::atomic::Ordering::SeqCst);
        if !first_done {
            self.start_if_overdue().await;
        }
        loop {
            let at = self.next_pass().await;
            let hook = self.plan_hook.lock().expect("metadata: plan hook").clone();
            if let Some(hook) = hook {
                hook(at);
            }
            let (sender, mut receiver) = tokio::sync::mpsc::channel::<()>(1);
            let stop = self.clock.at(
                at,
                Box::new(move || {
                    let _ = sender.try_send(());
                }),
            );
            tokio::select! {
                _ = cancel.cancelled() => {
                    stop.stop();
                    return;
                }
                _ = receiver.recv() => self.start_all().await,
                _ = self.replan.notified() => {
                    // A new schedule or zone: plan again, without a pass.
                    stop.stop();
                }
            }
        }
    }

    fn feed(&self, name: &str) -> Option<&Arc<dyn ChangesProvider>> {
        self.feeds.iter().find(|feed| feed.name() == name)
    }

    /// The handler of `metadata.changes`.
    async fn changes(&self, task: Task, rt: Runtime) -> std::result::Result<(), TaskFailure> {
        let Some(feed) = self.feed(&task.key) else {
            return Err(TaskFailure::permanent(format!(
                "metadata: no changes feed for provider {:?}",
                task.key
            )));
        };
        let feed = Arc::clone(feed);
        let store = self.svc.store.clone();
        let now = self.clock.now();
        let last = store
            .provider_sync_at(feed.name(), SYNC_SCOPE)
            .await
            .map_err(|e| TaskFailure::plain(e.to_string()))?;
        let Some(last) = last else {
            // First run: nothing to compare with, only note the time.
            return store
                .set_provider_sync_at(feed.name(), SYNC_SCOPE, now)
                .await
                .map_err(|e| TaskFailure::plain(e.to_string()));
        };
        let mut since = last;
        let window = feed.changes_window();
        let elapsed = Duration((now.0 - last.0) * 1_000_000);
        if elapsed.0 > window.0 {
            rt.warn(&format!(
                "last {} refresh was {} ago, beyond the provider's {} change window; \
                 changes may have been missed, run a full refresh of the libraries to catch up",
                feed.name(),
                Duration(elapsed.0 / HOUR.0 * HOUR.0),
                window
            ))
            .await;
            since = now.sub(window);
        }

        let mut refs: Vec<TitleRef> = Vec::new();
        let fetches: [(&str, bool); 2] = [
            (moss_catalog::OWNER_MOVIE, false),
            (moss_catalog::OWNER_SERIES, true),
        ];
        for (owner_kind, series) in fetches {
            let ids = super::task_traffic(async {
                if series {
                    feed.series_changes(since, now).await
                } else {
                    feed.movie_changes(since, now).await
                }
            })
            .await;
            let ids = match ids {
                Ok(ids) => ids,
                Err(e) if e.is_not_configured() => return Ok(()),
                Err(e) => {
                    if rt.cancel_token().is_cancelled() {
                        return Err(TaskFailure::plain(e.to_string()));
                    }
                    return Err(classify(e, &rt));
                }
            };
            for id in ids {
                match store
                    .find_by_external_id(owner_kind, feed.name(), &id)
                    .await
                {
                    Ok(owner) => refs.push(TitleRef {
                        kind: owner_kind.to_string(),
                        id: owner,
                    }),
                    Err(moss_catalog::Error::NotFound) => continue,
                    Err(e) => return Err(TaskFailure::plain(e.to_string())),
                }
            }
        }
        let total = refs.len() as i64;
        while !refs.is_empty() {
            let take = refs.len().min(CHANGES_PAGE);
            let batch: Vec<TitleRef> = refs.drain(..take).collect();
            let tasks = new_tasks(&batch).map_err(|e| TaskFailure::plain(e.to_string()))?;
            rt.enqueue(tasks)
                .await
                .map_err(|e| TaskFailure::plain(e.to_string()))?;
        }
        rt.set_result(|previous| {
            let mut counts = match previous {
                Some(value) => serde_json::from_str::<Counts>(value.get()).unwrap_or_default(),
                None => Counts::default(),
            };
            counts.changed += total;
            tasks::to_raw(&counts)
        })
        .await;
        store
            .set_provider_sync_at(feed.name(), SYNC_SCOPE, now)
            .await
            .map_err(|e| TaskFailure::plain(e.to_string()))
    }
}

fn tasks_error(error: tasks::Error) -> Error {
    Error::Catalog(moss_catalog::Error::Message(format!("metadata: {error}")))
}
