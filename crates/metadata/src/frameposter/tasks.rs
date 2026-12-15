//! Frame posters as scheduler tasks.
//!
//! One `frame_posters` job per library (key: the library id) holds:
//!
//! - `frame_posters.plan` (key: library id) drops the frame images that
//!   provider art has replaced ([`moss_catalog::Store::drop_superseded_frames`])
//!   and enqueues a make for each title with no poster
//!   ([`moss_catalog::Store::frame_wants`]), except a title whose metadata
//!   lookup is still to run (that lookup hands it over when it ends) and a
//!   title whose make failed before (it stays without a poster until the job
//!   history is pruned, then it is tried again).
//! - `frame_posters.make` (key: `movie:<id>` or `series:<id>`) reads the
//!   title's file ([`super::sample`]), picks a frame ([`super::pick`]), writes
//!   the poster and backdrop ([`super::render`]) and stores them as frame
//!   images. It holds the `disk` lane. A title that has a poster by the time
//!   it runs is left alone.
//!
//! Plans start for every library at start-up and then daily, and after
//! every finished scan for each library whose metadata job is not running.
//! A library's metadata job hands each title to [`Tasks::after_title`] when
//! its lookup ends, so a title that matched gets its provider art and no
//! frame, and one that did not gets a frame right after.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::pick::{self, Fit};
use super::sample::{self, Plan};
use crate::segments::detect::extract::Decode;
use moss_catalog::frame_art::{FrameImage, FrameWant};
use moss_jobs::tasks::{
    self, JobSpec, Kind, NewTask, Priority, Runtime, Scheduler, Task, TaskFailure,
};
use moss_jobs::timer::{First, Timer, When};
use moss_platform::timestamp::{Duration, HOUR, MINUTE};

/// The library's frame-poster job; its key is the library id.
pub const JOB_KIND: &str = "frame_posters";
/// Plans a library; its key is the library id.
pub const KIND_PLAN: &str = "frame_posters.plan";
/// Makes one title's poster; its key is `<owner kind>:<id>`.
pub const KIND_MAKE: &str = "frame_posters.make";
/// A make that runs longer is stopped (two short ffmpeg passes; a slow
/// network mount reads each keyframe slowly).
pub const MAKE_TIMEOUT: Duration = Duration(10 * MINUTE.0);
/// Candidate frames per file.
pub const CANDIDATES: usize = 40;

/// What frame posters need to run.
#[derive(Clone, Debug)]
pub struct Config {
    /// The ffmpeg binary.
    pub ffmpeg: PathBuf,
    /// Software or hardware decode.
    pub decode: Decode,
    /// The data directory; images go under `images/<owner id>/`.
    pub data_dir: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
struct MakePayload {
    owner_kind: String,
    owner_id: String,
}

fn make_key(owner_kind: &str, owner_id: &str) -> String {
    format!("{owner_kind}:{owner_id}")
}

fn make_task(owner_kind: &str, owner_id: &str) -> NewTask {
    let payload = MakePayload {
        owner_kind: owner_kind.to_string(),
        owner_id: owner_id.to_string(),
    };
    NewTask {
        payload: serde_json::to_value(&payload).ok(),
        ..NewTask::new(KIND_MAKE, &make_key(owner_kind, owner_id))
    }
}

fn job_spec(library_id: &str, priority: Priority) -> JobSpec {
    JobSpec {
        kind: JOB_KIND.to_string(),
        key: library_id.to_string(),
        subject: None,
        priority,
        created_by: String::new(),
        params: None,
    }
}

/// Runs frame posters on the task scheduler. [`register`] returns it.
pub struct Tasks {
    store: Arc<moss_catalog::Store>,
    sched: Arc<Scheduler>,
    cfg: Config,
}

impl std::fmt::Debug for Tasks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("frameposter::Tasks").finish_non_exhaustive()
    }
}

/// Adds the frame-poster kinds to `scheduler`. Call it before the scheduler
/// runs.
pub fn register(
    scheduler: &Arc<Scheduler>,
    store: Arc<moss_catalog::Store>,
    cfg: Config,
) -> tasks::Result<Arc<Tasks>> {
    let t = Arc::new(Tasks {
        store,
        sched: Arc::clone(scheduler),
        cfg,
    });
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        preemptible: true,
        ..Kind::new(KIND_PLAN, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_plan(task, rt).await })
        })
    })?;
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        lanes: vec![tasks::LANE_DISK.to_string()],
        preemptible: true,
        // One attempt: a file ffmpeg cannot read now fails the same way
        // seconds later. The scheduler's idle retries (days apart) try again.
        max_attempts: 1,
        timeout: MAKE_TIMEOUT,
        ..Kind::new(KIND_MAKE, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_make(task, rt).await })
        })
    })?;
    Ok(t)
}

fn failure(context: &str) -> impl Fn(moss_catalog::Error) -> TaskFailure + '_ {
    move |e| TaskFailure::plain(format!("{context}: {e}"))
}

impl Tasks {
    /// Starts (or joins) the frame-poster job of a library with a plan task.
    pub async fn start_library(
        &self,
        library_id: &str,
        priority: Priority,
    ) -> tasks::Result<(tasks::Job, bool)> {
        self.sched
            .start_job(
                &job_spec(library_id, priority),
                vec![NewTask::new(KIND_PLAN, library_id)],
            )
            .await
    }

    /// Plans every library whose metadata job is not running (a running one
    /// hands its titles over as it goes).
    pub async fn start_all(&self, priority: Priority) -> Result<usize, String> {
        let libs = self
            .store
            .list_libraries()
            .await
            .map_err(|e| format!("frame posters: {e}"))?;
        let mut started = 0;
        for lib in &libs {
            let busy = self
                .sched
                .store()
                .active_job(crate::JOB_KIND, &lib.id)
                .await
                .map_err(|e| format!("frame posters: {e}"))?
                .is_some();
            if busy {
                continue;
            }
            self.start_library(&lib.id, priority)
                .await
                .map_err(|e| format!("frame posters: start {}: {e}", lib.id))?;
            started += 1;
        }
        Ok(started)
    }

    /// The metadata job's hand-off: when a title's lookup ends inside a job,
    /// a title still without a poster gets a make task in its library's
    /// frame-poster job.
    pub async fn after_title(&self, rt: &Runtime, owner_kind: &str, owner_id: &str) {
        let want = match self.store.frame_want(owner_kind, owner_id).await {
            Ok(Some(want)) => want,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(owner_kind, owner_id, error = %e, "frame posters: hand-off");
                return;
            }
        };
        if let Err(e) = rt
            .enqueue_into(
                job_spec(&want.library_id, Priority::Background),
                vec![make_task(&want.owner_kind, &want.owner_id)],
            )
            .await
        {
            tracing::warn!(owner_kind, owner_id, error = %e, "frame posters: hand-off");
        }
    }

    /// Plans every library at once and then daily, and after each finished
    /// scan (`scanned`). Runs on `background` until it is cancelled.
    pub fn start_timed(
        self: Arc<Self>,
        scanned: Arc<tokio::sync::Notify>,
        background: &moss_platform::background::Background,
    ) {
        let timed = Arc::clone(&self);
        Timer::new(
            "frame_posters.plan",
            When::Every(Duration(24 * HOUR.0).std()),
        )
        .first(First::Now)
        .spawn(background, None, move |_| {
            let tasks = Arc::clone(&timed);
            async move {
                if let Err(e) = tasks.start_all(Priority::Background).await {
                    tracing::warn!(error = %e, "frame posters: plan pass");
                }
            }
        });
        let cancel = background.token();
        background.spawn("frame_posters.after_scan", async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = scanned.notified() => {}
                }
                if let Err(e) = self.start_all(Priority::Background).await {
                    tracing::warn!(error = %e, "frame posters: scan hand-off");
                }
            }
        });
    }

    async fn run_plan(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let library_id = task.key.as_str();
        let dropped = self
            .store
            .drop_superseded_frames(library_id)
            .await
            .map_err(failure("frame posters: drop superseded"))?;
        self.remove_files(&dropped);
        let wants = self
            .store
            .frame_wants(library_id)
            .await
            .map_err(failure("frame posters: wants"))?;
        let failed: std::collections::HashSet<String> = self
            .sched
            .store()
            .failed_tasks(KIND_MAKE, 0)
            .await
            .map_err(|e| TaskFailure::plain(format!("frame posters: failed tasks: {e}")))?
            .into_iter()
            .map(|t| t.key)
            .collect();
        let mut next = Vec::new();
        for w in &wants {
            // A failed make is the scheduler's to retry (idle retries, days
            // apart, or by hand from the Jobs page), not the plan's.
            if failed.contains(&make_key(&w.owner_kind, &w.owner_id)) {
                continue;
            }
            let lookup = match w.owner_kind.as_str() {
                moss_catalog::OWNER_SERIES => crate::KIND_SERIES,
                _ => crate::KIND_MOVIE,
            };
            let pending = self
                .sched
                .store()
                .live_task(lookup, &w.owner_id)
                .await
                .map_err(|e| TaskFailure::plain(format!("frame posters: live task: {e}")))?;
            if !pending {
                next.push(make_task(&w.owner_kind, &w.owner_id));
            }
        }
        if !next.is_empty() {
            rt.enqueue(next)
                .await
                .map_err(|e| TaskFailure::plain(e.to_string()))?;
        }
        Ok(())
    }

    async fn run_make(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let payload: MakePayload = task
            .payload
            .clone()
            .and_then(|p| serde_json::from_value(p).ok())
            .ok_or_else(|| TaskFailure::fatal("frame posters: bad payload"))?;
        let Some(want) = self
            .store
            .frame_want(&payload.owner_kind, &payload.owner_id)
            .await
            .map_err(failure("frame posters: want"))?
        else {
            return Ok(());
        };
        let images = self.make(&want, &rt.cancel_token()).await?;
        let old = self
            .store
            .replace_frame_images(&want.owner_kind, &want.owner_id, &images)
            .await
            .map_err(|e| {
                self.remove_files(
                    &images
                        .iter()
                        .map(|i| i.file_path.clone())
                        .collect::<Vec<_>>(),
                );
                TaskFailure::plain(format!("frame posters: store: {e}"))
            })?;
        self.remove_files(&old);
        Ok(())
    }

    /// Reads, picks and renders one title's frame images.
    async fn make(
        &self,
        want: &FrameWant,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<FrameImage>, TaskFailure> {
        let path = Path::new(&want.path);
        let ffmpeg_failure = |e: crate::segments::detect::extract::Error| {
            TaskFailure::plain(format!("frame posters: {}: {e}", want.path))
        };
        let times = pick::candidate_times(want.duration_ms, CANDIDATES, &[]);
        let cands = sample::sample(
            &self.cfg.ffmpeg,
            path,
            &times,
            &self.cfg.decode,
            None,
            cancel,
        )
        .await
        .map_err(ffmpeg_failure)?;
        let p = pick::pick(&cands);
        let (Some(win), Some(fit)) = (p.winner, p.fit) else {
            // Every frame is black or blown out: nothing to show. Not retried.
            return Err(TaskFailure::fatal(format!(
                "frame posters: {}: no usable frame",
                want.path
            )));
        };
        let suffix = &moss_catalog::new_id()[..8];
        let rel = |kind: &str| format!("images/{}/frame-{kind}-{suffix}.jpg", want.owner_id);
        let (poster_rel, backdrop_rel) = (
            rel(moss_catalog::IMAGE_POSTER),
            rel(moss_catalog::IMAGE_BACKDROP),
        );
        let (poster, backdrop) = (
            self.cfg.data_dir.join(&poster_rel),
            self.cfg.data_dir.join(&backdrop_rel),
        );
        if let Some(dir) = poster.parent() {
            std::fs::create_dir_all(dir).map_err(|e| {
                TaskFailure::plain(format!("frame posters: {}: {e}", dir.display()))
            })?;
        }
        let plan = Plan {
            at_ms: cands[win].at_ms,
            width: cands[win].width,
            height: cands[win].height,
            area: p.area,
            fit,
            poster: &poster,
            backdrop: &backdrop,
        };
        if let Err(e) =
            sample::render(&self.cfg.ffmpeg, path, &plan, &self.cfg.decode, cancel).await
        {
            self.remove_files(&[poster_rel, backdrop_rel]);
            return Err(ffmpeg_failure(e));
        }
        let size = |p: &Path| {
            std::fs::metadata(p)
                .ok()
                .and_then(|m| i64::try_from(m.len()).ok())
        };
        tracing::debug!(
            owner = %want.owner_id,
            at_ms = cands[win].at_ms,
            crop = matches!(fit, Fit::Crop(_)),
            "frame posters: made"
        );
        Ok(vec![
            FrameImage {
                kind: moss_catalog::IMAGE_POSTER.to_string(),
                size_bytes: size(&poster),
                file_path: poster_rel,
            },
            FrameImage {
                kind: moss_catalog::IMAGE_BACKDROP.to_string(),
                size_bytes: size(&backdrop),
                file_path: backdrop_rel,
            },
        ])
    }

    /// Deletes image files (and their cached sizes) under the data directory.
    fn remove_files(&self, rels: &[String]) {
        let data_dir = self.cfg.data_dir.to_string_lossy();
        for rel in rels {
            let Some(path) = crate::images::safe_rel(&data_dir, rel) else {
                tracing::warn!(
                    path = rel,
                    "frame posters: image path escapes data directory"
                );
                continue;
            };
            moss_catalog::image_sizes::remove_variants(&data_dir, rel);
            if let Err(e) = std::fs::remove_file(&path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(path = %path.display(), error = %e, "frame posters: remove image");
                }
            }
        }
    }
}
