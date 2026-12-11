//! Timed jobs ([`Scheduler::start_timed`]): what history a run leaves, and
//! that upkeep needs no worker slot (optimizations M-X1).

use super::*;

/// What the `tick` kind does at its next run.
#[derive(Clone)]
enum Outcome {
    Nothing,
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
