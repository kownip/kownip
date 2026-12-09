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
            .expect("start");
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
        .expect("timed");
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
        .expect("timed");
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
        .expect("timed");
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
