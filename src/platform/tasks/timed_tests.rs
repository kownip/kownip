//! Timed jobs ([`Scheduler::start_timed`]): what history a run leaves, and
//! that upkeep needs no worker slot (optimizations M-X1).

use super::*;

/// What the `tick` kind does at its next run.
#[derive(Clone)]
enum Outcome {
    Nothing,
    Debug,
    Note,
    Warn,
    More,
    Fail(&'static str),
}

fn tick_kind(outcome: Arc<Mutex<Outcome>>) -> Kind {
    Kind::new("tick", move |_, rt| {
        let outcome = outcome.lock().expect("outcome").clone();
        boxed(async move {
            match outcome {
                Outcome::Nothing => {}
                Outcome::Debug => rt.log(Level::Debug, "looked", Vec::new()),
                Outcome::Note => rt.log(Level::Info, "did something", Vec::new()),
                Outcome::Warn => rt.warn("odd").await,
                Outcome::More => rt.enqueue(vec![nt("tick", "more")]).await.expect("enqueue"),
                Outcome::Fail(message) => return Err(TaskFailure::plain(message)),
            }
            Ok(())
        })
    })
    .upkeep()
}

struct Ticks {
    h: Harness,
    outcome: Arc<Mutex<Outcome>>,
}

impl Ticks {
    async fn new() -> Ticks {
        let outcome = Arc::new(Mutex::new(Outcome::Nothing));
        let h = Harness::new(LaneSizes::default(), vec![tick_kind(Arc::clone(&outcome))]).await;
        h.run();
        Ticks { h, outcome }
    }

    fn spec(created_by: &str) -> NewJob {
        NewJob {
            kind: "tick".into(),
            key: "tick".into(),
            priority: Priority::Background,
            created_by: created_by.into(),
            ..NewJob::default()
        }
    }

    /// One timed run doing `outcome`, until it is done.
    async fn timed(&self, outcome: Outcome) -> Job {
        *self.outcome.lock().expect("outcome") = outcome;
        let (job, promoted) = self
            .h
            .scheduler
            .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
            .await
            .expect("start")
            .expect("a job");
        assert!(!promoted);
        self.done(&job.id).await;
        job
    }

    async fn done(&self, id: &str) {
        tokio::time::timeout(WAIT, self.h.scheduler.until_job_done(id))
            .await
            .expect("the job ends");
    }

    async fn kept(&self) -> Vec<Job> {
        self.h.store.list_jobs(&[]).await.expect("jobs")
    }
}

#[tokio::test]
async fn a_timed_run_that_found_nothing_leaves_no_job() {
    let t = Ticks::new().await;
    for _ in 0..60 {
        t.timed(Outcome::Nothing).await;
    }
    t.timed(Outcome::Debug).await;
    assert!(t.kept().await.is_empty());
    t.h.stop().await;
}

#[tokio::test]
async fn a_timed_run_that_did_something_is_kept() {
    let t = Ticks::new().await;
    let note = t.timed(Outcome::Note).await;
    let warn = t.timed(Outcome::Warn).await;
    let more = t.timed(Outcome::More).await;
    let ids: Vec<String> = t.kept().await.into_iter().map(|j| j.id).collect();
    for job in [note, warn, more] {
        assert!(ids.contains(&job.id), "{} was deleted", job.id);
    }
    assert_eq!(ids.len(), 3);
    t.h.stop().await;
}

#[tokio::test]
async fn the_same_failure_again_is_not_kept() {
    let t = Ticks::new().await;
    let first = t.timed(Outcome::Fail("client down")).await;
    for _ in 0..5 {
        t.timed(Outcome::Fail("client down")).await;
    }
    let kept = t.kept().await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id, first.id);

    let other = t.timed(Outcome::Fail("disk full")).await;
    t.timed(Outcome::Nothing).await;
    let again = t.timed(Outcome::Fail("disk full")).await;
    let ids: Vec<String> = t.kept().await.into_iter().map(|j| j.id).collect();
    assert_eq!(
        ids.len(),
        3,
        "a new error, and the same error after a success, are kept"
    );
    assert!(ids.contains(&other.id) && ids.contains(&again.id));
    t.h.stop().await;
}

#[tokio::test]
async fn a_run_a_person_started_is_kept() {
    let t = Ticks::new().await;
    let (job, _) =
        t.h.scheduler
            .start_job(&Ticks::spec("admin"), vec![nt("tick", "tick")])
            .await
            .expect("start");
    t.done(&job.id).await;
    assert_eq!(t.kept().await.len(), 1);
    t.h.stop().await;
}

#[tokio::test]
async fn a_person_raising_a_timed_job_keeps_it() {
    let gate = Gate::new();
    let mut walk = owned_kind("tick", gate.handler());
    walk.upkeep = true;
    let h = Harness::new(LaneSizes::default(), vec![walk]).await;
    h.run();
    let (job, _) = h
        .scheduler
        .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
        .await
        .expect("timed")
        .expect("a job");
    gate.expect_start(&["tick"]).await;
    let (raised, promoted) = h
        .scheduler
        .start_job(
            &NewJob {
                priority: Priority::Requested,
                ..Ticks::spec("admin")
            },
            vec![nt("tick", "tick")],
        )
        .await
        .expect("run now");
    assert!(promoted);
    assert_eq!(raised.id, job.id);
    gate.release();
    tokio::time::timeout(WAIT, h.scheduler.until_job_done(&job.id))
        .await
        .expect("the job ends");
    assert_eq!(h.store.list_jobs(&[]).await.expect("jobs").len(), 1);
    h.stop().await;
}

/// The download refresh starts on time while a library scan holds every
/// worker slot.
#[tokio::test]
async fn upkeep_runs_while_every_worker_slot_is_held() {
    let walk = Gate::new();
    let outcome = Arc::new(Mutex::new(Outcome::Note));
    let h = Harness::new(
        LaneSizes {
            workers: 1,
            ..LaneSizes::default()
        },
        vec![owned_kind("walk", walk.handler()), tick_kind(outcome)],
    )
    .await;
    h.run();
    h.start_job(
        "scan",
        "films",
        Priority::Requested,
        vec![nt("walk", "a"), nt("walk", "b")],
    )
    .await;
    let walking = walk.next().await;
    let waiting = if walking == "a" { "b" } else { "a" };
    let (job, _) = h
        .scheduler
        .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
        .await
        .expect("timed")
        .expect("a job");
    tokio::time::timeout(WAIT, h.scheduler.until_job_done(&job.id))
        .await
        .expect("the refresh ran beside the scan");
    let job = h.store.get_job(&job.id).await.expect("kept: it logged");
    assert_eq!(job.state, JobState::Completed);
    let waiting = h.try_task_by_key("walk", waiting).await.expect("waiting");
    assert_eq!(
        waiting.state,
        TaskState::Pending,
        "the scan still waits for its slot"
    );
    walk.release();
    walk.release();
    h.stop().await;
}

#[tokio::test]
async fn a_failed_upkeep_run_is_not_retried() {
    let t = Ticks::new().await;
    let job = t.timed(Outcome::Fail("once")).await;
    let job = t.h.store.get_job(&job.id).await.expect("kept");
    assert!(!job.state.active());
    assert_eq!(job.tasks_failed, 1);
    t.h.stop().await;
}

#[tokio::test]
async fn cancelling_a_waiting_timed_job_ends_the_wait() {
    let walk = Gate::new();
    let outcome = Arc::new(Mutex::new(Outcome::Nothing));
    let mut tick = tick_kind(outcome);
    tick.lanes = vec!["disk".into()];
    let h = Harness::new(
        LaneSizes {
            disk: 1,
            ..LaneSizes::default()
        },
        vec![
            {
                let mut k = owned_kind("walk", walk.handler());
                k.lanes = vec!["disk".into()];
                k
            },
            tick,
        ],
    )
    .await;
    h.run();
    h.start_job("scan", "films", Priority::Requested, vec![nt("walk", "a")])
        .await;
    walk.expect_start(&["a"]).await;
    let (job, _) = h
        .scheduler
        .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
        .await
        .expect("timed")
        .expect("a job");
    let wait = h.scheduler.until_job_done(&job.id);
    h.scheduler.cancel_job(&job.id).await.expect("cancel");
    tokio::time::timeout(WAIT, wait)
        .await
        .expect("the wait ends");
    assert_eq!(
        h.store.get_job(&job.id).await.expect("kept").state,
        JobState::Canceled
    );
    walk.release();
    h.stop().await;
}

/// A `tick` kind whose work check answers `work`; counts its runs.
fn checked_kind(work: Arc<Mutex<std::result::Result<bool, String>>>, ran: Arc<AtomicI64>) -> Kind {
    Kind::new("tick", move |_, rt| {
        let ran = Arc::clone(&ran);
        boxed(async move {
            ran.fetch_add(1, Ordering::SeqCst);
            rt.log(Level::Info, "did something", Vec::new());
            Ok(())
        })
    })
    .upkeep()
    .with_work_check(move |_| {
        let answer = work.lock().expect("work").clone();
        Box::pin(async move { answer })
    })
}

/// On tokio's paused clock, a timer that fires every 15 minutes for two
/// hours with nothing to do never creates a job row: the check runs before
/// the insert, so there is nothing to clean up and no job event. The clock
/// is paused once the database is open, and resumed to read it at the end:
/// sqlx's pool times out a connect on a paused clock (M-X6).
#[tokio::test]
async fn an_idle_timer_never_creates_a_job() {
    use crate::platform::background::Background;
    use crate::platform::timer::{First, Timer, When};

    let work = Arc::new(Mutex::new(Ok(false)));
    let ran = Arc::new(AtomicI64::new(0));
    let h = Harness::new(
        LaneSizes::default(),
        vec![checked_kind(Arc::clone(&work), Arc::clone(&ran))],
    )
    .await;
    h.run();
    let mut changes = h.db.changes().subscribe();
    tokio::time::pause();
    let background = Background::new();
    let passes = Arc::new(AtomicI64::new(0));
    let (scheduler, count) = (Arc::clone(&h.scheduler), Arc::clone(&passes));
    Timer::new("", When::Every(StdDuration::from_secs(15 * 60)))
        .named("tick")
        .first(First::Now)
        .spawn(&background, None, move |_| {
            let (scheduler, count) = (Arc::clone(&scheduler), Arc::clone(&count));
            async move {
                let started = scheduler
                    .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
                    .await
                    .expect("start");
                assert!(started.is_none(), "nothing to do starts no job");
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
    tokio::time::sleep(StdDuration::from_secs(2 * 3600 + 1)).await;
    assert!(background.close(StdDuration::from_secs(1)).await.is_empty());
    tokio::time::resume();
    assert_eq!(
        passes.load(Ordering::SeqCst),
        9,
        "a run at once, then every 15 minutes"
    );
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the task never ran");
    assert!(h.store.list_jobs(&[]).await.expect("jobs").is_empty());
    assert!(
        changes.try_recv().is_err(),
        "no job row was written, so no change was published"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_timed_start_with_work_runs_and_one_whose_check_fails_runs_too() {
    let work = Arc::new(Mutex::new(Ok(true)));
    let ran = Arc::new(AtomicI64::new(0));
    let h = Harness::new(
        LaneSizes::default(),
        vec![checked_kind(Arc::clone(&work), Arc::clone(&ran))],
    )
    .await;
    h.run();
    for answer in [Ok(true), Err("db down".to_string())] {
        *work.lock().expect("work") = answer;
        let (job, _) = h
            .scheduler
            .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
            .await
            .expect("start")
            .expect("a job");
        tokio::time::timeout(WAIT, h.scheduler.until_job_done(&job.id))
            .await
            .expect("the job ends");
    }
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    assert_eq!(
        h.store.list_jobs(&[]).await.expect("jobs").len(),
        2,
        "both logged"
    );
    h.stop().await;
}

/// Only the seed tasks with work are inserted.
#[tokio::test]
async fn a_timed_start_seeds_only_the_tasks_with_work() {
    let ran = Arc::new(AtomicI64::new(0));
    let counted = Arc::clone(&ran);
    let kind = Kind::new("tick", move |_, _| {
        let ran = Arc::clone(&counted);
        boxed(async move {
            ran.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    })
    .upkeep()
    .with_work_check(|task| {
        let work = task.key != "idle";
        Box::pin(async move { Ok(work) })
    });
    let h = Harness::new(LaneSizes::default(), vec![kind]).await;
    let (job, _) = h
        .scheduler
        .start_timed(
            &Ticks::spec(""),
            vec![nt("tick", "idle"), nt("tick", "busy")],
        )
        .await
        .expect("start")
        .expect("a job");
    assert_eq!(job.tasks_total, 1);
    assert!(h.try_task_by_key("tick", "idle").await.is_none());
    assert!(h.try_task_by_key("tick", "busy").await.is_some());
    h.stop().await;
}

/// The race behind `export.strm/run` -> 500 "tasks: job is not active",
/// forced inside one `start_job`: a person's start finds the timed job
/// active, and before it raises the job the job ends having done nothing,
/// so the quiet rule deletes its row. The start must begin again and create
/// one new job at `requested`, not fail on the job that is gone.
#[tokio::test]
async fn a_start_whose_active_job_ends_and_is_deleted_before_the_promote_creates_a_new_job() {
    let gate = Gate::new();
    let mut tick = owned_kind("tick", gate.handler());
    tick.upkeep = true;
    let h = Harness::new(LaneSizes::default(), vec![tick]).await;
    h.run();
    let (timed, _) = h
        .scheduler
        .start_timed(&Ticks::spec(""), vec![nt("tick", "tick")])
        .await
        .expect("timed")
        .expect("a job");
    gate.expect_start(&["tick"]).await;

    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (gate, scheduler, fired) = (
            gate.clone(),
            Arc::downgrade(&h.scheduler),
            Arc::clone(&fired),
        );
        let hook: super::scheduler::AfterJoin = Arc::new(move |id| {
            let (gate, scheduler, fired) = (gate.clone(), scheduler.clone(), Arc::clone(&fired));
            Box::pin(async move {
                if fired.swap(true, Ordering::SeqCst) {
                    return;
                }
                let scheduler = scheduler.upgrade().expect("scheduler");
                gate.release();
                tokio::time::timeout(WAIT, scheduler.until_job_done(&id))
                    .await
                    .expect("the timed job ends");
            })
        });
        *h.scheduler.after_join.lock().expect("hook") = Some(hook);
    }
    let (job, promoted) = h
        .scheduler
        .start_job(
            &NewJob {
                priority: Priority::Requested,
                ..Ticks::spec("admin")
            },
            vec![nt("tick", "tick")],
        )
        .await
        .expect("run now");
    assert!(fired.load(Ordering::SeqCst), "the forced end ran");
    assert!(!promoted);
    assert_ne!(job.id, timed.id);
    assert!(
        matches!(h.store.get_job(&timed.id).await, Err(Error::NotFound)),
        "the quiet timed job is deleted"
    );
    let jobs = h.store.list_jobs(&[]).await.expect("jobs");
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0].id, job.id);
    assert!(jobs[0].state.active());
    assert_eq!(jobs[0].priority, Priority::Requested);
    *h.scheduler.after_join.lock().expect("hook") = None;
    gate.expect_start(&["tick"]).await;
    gate.release();
    h.stop().await;
}
