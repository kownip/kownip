//! The Go tests of `internal/platform/tasks`: the store contract (one module
//! per Go test file would be more structure than the assertions need, so the
//! store's tests live here) plus the lanes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::tasks::*;
use moss_platform::db::{dbtest, Db};
use moss_platform::timestamp::{Duration, Timestamp, HOUR, MINUTE, SECOND};

/// Asserts that an operation failed with `kind`.
macro_rules! assert_err {
    ($expr:expr, $kind:literal) => {
        match $expr {
            Ok(_) => panic!("{} succeeded, want {}", stringify!($expr), $kind),
            Err(error) => assert_eq!(error.kind(), $kind, "{}", stringify!($expr)),
        }
    };
}

/// A store on a fresh database, with an injectable clock, as Go's `newFixture`.
struct Fixture {
    db: Db,
    store: Arc<Store>,
    now: Arc<Mutex<Timestamp>>,
    _guard: dbtest::TestDb,
}

impl Fixture {
    async fn new() -> Fixture {
        let guard = dbtest::open_test_db().await;
        let db = guard.db().clone();
        let store = Arc::new(Store::new(db.clone()));
        let shared = Arc::new(Mutex::new(Timestamp(1_700_000_000_000)));
        let read = Arc::clone(&shared);
        store.set_clock(Arc::new(move || *read.lock().expect("clock")));
        Fixture {
            db,
            store,
            now: shared,
            _guard: guard,
        }
    }

    fn advance(&self, d: Duration) {
        let mut now = self.now.lock().expect("clock");
        *now = Timestamp(now.0 + d.0 / 1_000_000);
    }

    fn now(&self) -> Timestamp {
        *self.now.lock().expect("clock")
    }

    /// Asserts the counter invariants for every job: `tasks_total` is
    /// `tasks_done` plus the stored task rows, `tasks_failed` the failed rows.
    async fn check_counters(&self) {
        let rows = self
            .db
            .query(
                "SELECT j.id, j.tasks_total, j.tasks_done, j.tasks_failed, \
                 (SELECT COUNT(*) FROM tasks WHERE job_id = j.id), \
                 (SELECT COUNT(*) FROM tasks WHERE job_id = j.id AND state = 'failed') FROM jobs j",
            )
            .fetch_all(&self.db)
            .await
            .expect("counters");
        for row in &rows {
            let id: String = row.get_index(0).expect("id");
            let total: i64 = row.get_index(1).expect("total");
            let done: i64 = row.get_index(2).expect("done");
            let failed: i64 = row.get_index(3).expect("failed");
            let stored: i64 = row.get_index(4).expect("stored");
            let stored_failed: i64 = row.get_index(5).expect("stored failed");
            assert_eq!(total, done + stored, "job {id}: total != done + stored");
            assert_eq!(failed, stored_failed, "job {id}: failed != stored failed");
        }
    }

    async fn job(&self, nj: NewJob, seed: Vec<NewTask>) -> Job {
        let (job, _, conflict) = self.store.insert_job(&nj, &seed).await.expect("insert job");
        assert!(conflict.is_none(), "insert job conflicted");
        job
    }

    async fn get_job(&self, id: &str) -> Job {
        self.store.get_job(id).await.expect("get job")
    }

    async fn pending(&self) -> BTreeMap<String, PendingTask> {
        let list = self.store.list_pending().await.expect("pending");
        list.into_iter()
            .map(|p| (format!("{}/{}", p.kind, p.key), p))
            .collect()
    }

    async fn claim(&self, id: &str) -> Task {
        self.store
            .claim(id)
            .await
            .expect("claim")
            .expect("claim changed a task")
    }

    async fn task_by_key(&self, kind: &str, key: &str) -> Task {
        let row = self
            .db
            .query("SELECT id FROM tasks WHERE kind = ? AND key = ? ORDER BY created_at DESC")
            .bind(kind)
            .bind(key)
            .fetch_optional(&self.db)
            .await
            .expect("task row")
            .expect("task row");
        let id: String = row.get_index(0).expect("id");
        self.store.get_task(&id).await.expect("task")
    }

    /// Reads a task row's state and priority straight from the table,
    /// tolerating the row's absence (a succeeded task is deleted).
    async fn snapshot_task(&self, kind: &str, key: &str) -> (String, i64) {
        let row = self
            .db
            .query("SELECT state, priority FROM tasks WHERE kind = ? AND key = ?")
            .bind(kind)
            .bind(key)
            .fetch_optional(&self.db)
            .await
            .expect("snapshot");
        match row {
            None => (String::new(), -1),
            Some(row) => (
                row.get_index(0).expect("state"),
                row.get_index(1).expect("priority"),
            ),
        }
    }
}

fn probe(key: &str) -> NewTask {
    NewTask {
        kind: "probe".to_string(),
        key: key.to_string(),
        payload: Some(json!({"file": key})),
        ..NewTask::default()
    }
}

fn scan(key: &str, priority: Priority) -> NewJob {
    NewJob {
        kind: "scan".to_string(),
        key: key.to_string(),
        priority,
        ..NewJob::default()
    }
}

#[tokio::test]
async fn a_job_keeps_its_subject_when_a_start_joins_it() {
    let f = Fixture::new().await;
    let named = |subject: Option<&str>| NewJob {
        subject: subject.map(str::to_string),
        ..scan("lib1", Priority::Normal)
    };
    // Started without a subject: the next start fills it.
    let (job, _, _) = f
        .store
        .insert_job(&named(None), &[probe("a")])
        .await
        .expect("insert");
    assert_eq!(job.subject, None);
    let (joined, _, conflict) = f
        .store
        .insert_job(&named(Some("Show · Season 1")), &[probe("b")])
        .await
        .expect("insert");
    assert_eq!(conflict.as_ref().map(Error::kind), Some("job_active"));
    assert_eq!(joined.id, job.id);
    assert_eq!(
        f.get_job(&job.id).await.subject.as_deref(),
        Some("Show · Season 1")
    );
    // A later start with another subject does not replace it.
    f.store
        .insert_job(&named(Some("Other")), &[probe("c")])
        .await
        .expect("insert");
    let stored = f.get_job(&job.id).await;
    assert_eq!(stored.subject.as_deref(), Some("Show · Season 1"));
    assert_eq!(
        f.store.list_jobs(&[]).await.expect("list")[0]
            .subject
            .as_deref(),
        Some("Show · Season 1")
    );
}

#[tokio::test]
async fn insert_job_seeds_tasks_and_counts() {
    let f = Fixture::new().await;
    let (job, res, conflict) = f
        .store
        .insert_job(
            &NewJob {
                kind: "scan".to_string(),
                key: "lib1".to_string(),
                subject: None,
                priority: Priority::Normal,
                created_by: "u1".to_string(),
                params: Some(json!({"force": true})),
            },
            &[probe("a"), probe("b"), probe("a")],
        )
        .await
        .expect("insert");
    assert!(conflict.is_none());
    assert_eq!(
        (res.added, res.covered, res.pending.len()),
        (2, 1, 2),
        "result = {res:?}"
    );
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.tasks_total, 2);
    assert_eq!(job.created_by, "u1");
    assert_eq!(job.params, Some(json!({"force": true})));
    assert!(job.started_at.is_zero() && job.finished_at.is_zero());
    for pending in f.pending().await.values() {
        assert_eq!(pending.job_id, job.id);
        assert_eq!(pending.priority, Priority::Normal);
    }

    // A second active job with the same kind and key is refused and returned.
    let (again, _, conflict) = f
        .store
        .insert_job(&scan("lib1", Priority::Requested), &[probe("c")])
        .await
        .expect("insert");
    assert_eq!(conflict.as_ref().map(Error::kind), Some("job_active"));
    assert_eq!(again.id, job.id);
    assert!(
        !f.pending().await.contains_key("probe/c"),
        "refused insert left a task behind"
    );
    let active = f
        .store
        .active_job("scan", "lib1")
        .await
        .expect("active job")
        .expect("active job");
    assert_eq!(active.id, job.id);
    f.check_counters().await;
}

#[tokio::test]
async fn partial_unique_indexes() {
    let f = Fixture::new().await;
    let insert_job = |id: &str, state: &str| {
        let db = f.db.clone();
        let id = id.to_string();
        let state = state.to_string();
        async move {
            db.query(
                "INSERT INTO jobs (id, kind, key, priority, state, created_at) VALUES (?, 'scan', 'k', 2, ?, 1)",
            )
            .bind(id)
            .bind(state)
            .execute(&db)
            .await
        }
    };
    let insert_task = |id: &str, state: &str| {
        let db = f.db.clone();
        let id = id.to_string();
        let state = state.to_string();
        async move {
            db.query(
                "INSERT INTO tasks (id, kind, key, payload, priority, state, run_after, created_at) \
                 VALUES (?, 'probe', 'k', '{}', 2, ?, 1, 1)",
            )
            .bind(id)
            .bind(state)
            .execute(&db)
            .await
        }
    };

    // Finished jobs and failed or canceled tasks do not hold the key.
    for (i, state) in ["completed", "failed", "canceled", "completed"]
        .into_iter()
        .enumerate()
    {
        insert_job(&format!("done{i}"), state)
            .await
            .expect("finished job");
    }
    insert_job("a1", "paused").await.expect("paused job");
    for state in ["queued", "running", "paused"] {
        assert!(
            insert_job(&format!("dup-{state}"), state).await.is_err(),
            "a second {state} job was accepted"
        );
    }

    for (i, state) in ["failed", "canceled", "failed"].into_iter().enumerate() {
        insert_task(&format!("t{i}"), state)
            .await
            .expect("finished task");
    }
    insert_task("live", "running").await.expect("live task");
    for state in ["pending", "running"] {
        assert!(
            insert_task(&format!("dup-{state}"), state).await.is_err(),
            "a second live task ({state}) was accepted"
        );
    }
}

#[tokio::test]
async fn enqueue_dedup_moves_up_never_down() {
    let f = Fixture::new().await;
    let timed = f
        .job(
            scan("lib1", Priority::Normal),
            vec![probe("a"), probe("b"), probe("c")],
        )
        .await;
    let admin = f.job(scan("lib2", Priority::Requested), Vec::new()).await;

    // The admin job finds a, b and a new file d; b is running.
    let b = f.pending().await["probe/b"].id.clone();
    f.claim(&b).await;
    let res = f
        .store
        .enqueue(&admin.id, &[probe("a"), probe("b"), probe("d")])
        .await
        .expect("enqueue");
    assert_eq!(
        (res.added, res.moved, res.covered, res.pending.len()),
        (1, 1, 1, 2),
        "result = {res:?}"
    );
    let pending = f.pending().await;
    assert_eq!(pending["probe/a"].job_id, admin.id);
    assert_eq!(pending["probe/a"].priority, Priority::Requested);
    let running_b = f.task_by_key("probe", "b").await;
    assert_eq!(running_b.job_id, timed.id);
    assert_eq!(running_b.state, TaskState::Running);
    assert_eq!(f.get_job(&timed.id).await.tasks_total, 2);
    assert_eq!(f.get_job(&admin.id).await.tasks_total, 2);

    // A lower-level job finding a task in the admin job leaves it there.
    let low = f.job(scan("lib3", Priority::Background), Vec::new()).await;
    let res = f
        .store
        .enqueue(&low.id, &[probe("a"), probe("c")])
        .await
        .expect("enqueue");
    assert_eq!((res.moved, res.covered), (0, 2), "result = {res:?}");
    let pending = f.pending().await;
    assert_eq!(pending["probe/a"].job_id, admin.id);
    assert_eq!(pending["probe/a"].priority, Priority::Requested);
    assert_eq!(f.get_job(&low.id).await.tasks_total, 0);

    // A standalone task at a higher level raises a job's task but leaves it there.
    let res = f
        .store
        .enqueue_standalone(Priority::Requested, &[probe("c")])
        .await
        .expect("standalone");
    assert_eq!(res.moved, 1);
    let pending = f.pending().await;
    assert_eq!(pending["probe/c"].job_id, timed.id);
    assert_eq!(pending["probe/c"].priority, Priority::Requested);
    assert_eq!(f.get_job(&timed.id).await.tasks_total, 2);
    f.check_counters().await;
}

#[tokio::test]
async fn enqueue_standalone_into_job_moves_without_old_job() {
    let f = Fixture::new().await;
    f.store
        .enqueue_standalone(Priority::Background, &[probe("a")])
        .await
        .expect("standalone");
    let job = f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    let res = f
        .store
        .enqueue(&job.id, &[probe("a")])
        .await
        .expect("enqueue");
    assert_eq!(res.moved, 1);
    let pending = f.pending().await;
    assert_eq!(pending["probe/a"].job_id, job.id);
    assert_eq!(pending["probe/a"].priority, Priority::Normal);
    assert_eq!(f.get_job(&job.id).await.tasks_total, 1);
    f.check_counters().await;
}

#[tokio::test]
async fn enqueue_skip_if_failed() {
    let f = Fixture::new().await;
    f.job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    let a = f.pending().await["probe/a"].id.clone();
    f.claim(&a).await;
    f.store
        .fail(
            &f.task_by_key("probe", "a").await.id,
            &FailSpec {
                error: "bad file".to_string(),
                retry_at: Timestamp::ZERO,
            },
        )
        .await
        .expect("fail");

    let mut skip = probe("a");
    skip.skip_if_failed = true;
    let other = f.job(scan("lib2", Priority::Normal), Vec::new()).await;
    let res = f
        .store
        .enqueue(&other.id, &[skip, probe("b")])
        .await
        .expect("enqueue");
    assert_eq!((res.skipped, res.added), (1, 1), "result = {res:?}");
    // Without the flag the failed row does not block a new task.
    let res = f
        .store
        .enqueue_standalone(Priority::Normal, &[probe("a")])
        .await
        .expect("standalone");
    assert_eq!(res.added, 1);
    f.check_counters().await;
}

#[tokio::test]
async fn enqueue_into_finished_job() {
    let f = Fixture::new().await;
    let job = f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    f.store.cancel_job(&job.id).await.expect("cancel");
    assert_err!(
        f.store.enqueue(&job.id, &[probe("a")]).await,
        "job_inactive"
    );
    assert_err!(f.store.enqueue("missing", &[probe("a")]).await, "not_found");
}

#[tokio::test]
async fn claim_and_succeed() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a"), probe("b")])
        .await;
    let pending = f.pending().await;
    let (a, b) = (pending["probe/a"].id.clone(), pending["probe/b"].id.clone());

    f.advance(SECOND);
    let claimed = f.claim(&a).await;
    assert_eq!(claimed.state, TaskState::Running);
    assert_eq!(claimed.payload, Some(json!({"file": "a"})));
    assert!(!claimed.started_at.is_zero());
    assert!(
        f.store.claim(&a).await.expect("claim").is_none(),
        "second claim changed the task"
    );
    let started = f.get_job(&job.id).await;
    assert_eq!(started.state, JobState::Running);
    assert_eq!(started.started_at, f.now());

    f.store.succeed(&a).await.expect("succeed");
    assert_err!(f.store.get_task(&a).await, "not_found");
    let running = f.get_job(&job.id).await;
    assert_eq!((running.tasks_done, running.state), (1, JobState::Running));
    assert_err!(f.store.succeed(&a).await, "not_found");
    assert_err!(f.store.succeed(&b).await, "not_running");

    f.advance(SECOND);
    f.claim(&b).await;
    f.store.succeed(&b).await.expect("succeed");
    let done = f.get_job(&job.id).await;
    assert_eq!(done.state, JobState::Completed);
    assert_eq!((done.tasks_done, done.tasks_total), (2, 2));
    assert_eq!(done.finished_at, f.now());
    assert!(f
        .store
        .active_job("scan", "lib1")
        .await
        .expect("active")
        .is_none());
    f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    f.check_counters().await;
}

#[tokio::test]
async fn claim_refused_for_paused_and_ended_jobs() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a"), probe("b")])
        .await;
    let a = f.pending().await["probe/a"].id.clone();

    let paused = f.store.pause_job(&job.id).await.expect("pause");
    assert_eq!(paused.state, JobState::Paused);
    assert!(f.store.claim(&a).await.expect("claim").is_none());
    let again = f.store.pause_job(&job.id).await.expect("pause");
    assert_eq!(again.state, JobState::Paused);
    // Never started, so resume goes back to queued.
    let resumed = f.store.resume_job(&job.id).await.expect("resume");
    assert_eq!(resumed.state, JobState::Queued);
    f.claim(&a).await;
    f.store.pause_job(&job.id).await.expect("pause");
    let resumed = f.store.resume_job(&job.id).await.expect("resume");
    assert_eq!(resumed.state, JobState::Running);

    f.store.cancel_job(&job.id).await.expect("cancel");
    assert_err!(f.store.pause_job(&job.id).await, "job_inactive");
    let b = f
        .pending()
        .await
        .get("probe/b")
        .map(|pending| pending.id.clone())
        .unwrap_or_default();
    assert!(f.store.claim(&b).await.expect("claim").is_none());
}

#[tokio::test]
async fn retry_and_fail() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    let id = f.pending().await["probe/a"].id.clone();

    f.claim(&id).await;
    let run_after = Timestamp(f.now().0 + MINUTE.0 / 1_000_000);
    f.store
        .retry(&id, "timeout", run_after)
        .await
        .expect("retry");
    let task = f.store.get_task(&id).await.expect("task");
    assert_eq!(task.state, TaskState::Pending);
    assert_eq!((task.attempts, task.last_error.as_str()), (1, "timeout"));
    assert_eq!(task.run_after, run_after);
    assert!(task.started_at.is_zero());
    assert_eq!(f.pending().await["probe/a"].run_after, run_after);

    f.advance(MINUTE);
    f.claim(&id).await;
    let retry_at = Timestamp(f.now().0 + HOUR.0 / 1_000_000);
    f.store
        .fail(
            &id,
            &FailSpec {
                error: "bad header".to_string(),
                retry_at,
            },
        )
        .await
        .expect("fail");
    let task = f.store.get_task(&id).await.expect("task");
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!((task.attempts, task.last_error.as_str()), (2, "bad header"));
    assert_eq!(task.retry_at, retry_at);
    assert_eq!(task.finished_at, f.now());
    let failed_job = f.get_job(&job.id).await;
    assert_eq!(failed_job.state, JobState::Completed);
    assert_eq!(
        (
            failed_job.tasks_failed,
            failed_job.tasks_total,
            failed_job.tasks_done
        ),
        (1, 1, 0)
    );
    assert_eq!(
        f.store
            .job_tasks(&job.id, TaskState::Failed, 10)
            .await
            .expect("job tasks")
            .len(),
        1
    );

    // Not due yet; due an hour later.
    assert!(f.store.due_retries(0).await.expect("due").is_empty());
    assert_eq!(
        f.store.next_retry().await.expect("next retry"),
        Some(retry_at)
    );
    f.advance(HOUR);
    let due = f.store.due_retries(0).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, id);

    // The idle retry keeps attempts, counts the retry, and uncounts the failure.
    assert!(f
        .store
        .retry_failed(&id, Priority::Idle, true)
        .await
        .expect("retry failed"));
    let task = f.store.get_task(&id).await.expect("task");
    assert_eq!(task.state, TaskState::Pending);
    assert_eq!(task.priority, Priority::Idle);
    assert_eq!((task.attempts, task.idle_retries), (2, 1));
    assert!(task.retry_at.is_zero());
    assert_eq!(f.get_job(&job.id).await.tasks_failed, 0);
    assert_err!(
        f.store.retry_failed(&id, Priority::Idle, true).await,
        "not_failed"
    );

    // It succeeds this time: the job counts it as done, and stays completed.
    f.claim(&id).await;
    f.store.succeed(&id).await.expect("succeed");
    let done = f.get_job(&job.id).await;
    assert_eq!((done.tasks_done, done.state), (1, JobState::Completed));
    f.check_counters().await;
}

#[tokio::test]
async fn manual_retry_resets_and_superseded_retry() {
    let f = Fixture::new().await;
    f.job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    let id = f.pending().await["probe/a"].id.clone();
    f.claim(&id).await;
    f.store
        .fail(
            &id,
            &FailSpec {
                error: "x".to_string(),
                retry_at: Timestamp(f.now().0 + HOUR.0 / 1_000_000),
            },
        )
        .await
        .expect("fail");

    // A new task for the same key appears (a kind without skip_if_failed).
    f.advance(SECOND);
    f.store
        .enqueue_standalone(Priority::Normal, &[probe("a")])
        .await
        .expect("standalone");
    assert!(
        !f.store
            .retry_failed(&id, Priority::Requested, false)
            .await
            .expect("retry"),
        "retry with a live twin requeued"
    );
    let superseded = f.store.get_task(&id).await.expect("task");
    assert_eq!(superseded.state, TaskState::Failed);
    assert!(superseded.retry_at.is_zero());
    f.check_counters().await;

    // Without the twin, an admin retry resets attempts and runs at the level.
    let twin = f.task_by_key("probe", "a").await;
    assert_ne!(twin.id, id, "expected a separate twin task");
    f.claim(&twin.id).await;
    f.store.cancel_task(&twin.id).await.expect("cancel");
    assert!(f
        .store
        .retry_failed(&id, Priority::Requested, false)
        .await
        .expect("manual retry"));
    let task = f.store.get_task(&id).await.expect("task");
    assert_eq!(task.state, TaskState::Pending);
    assert_eq!(task.priority, Priority::Requested);
    assert_eq!((task.attempts, task.idle_retries), (0, 0));
    f.check_counters().await;
}

#[tokio::test]
async fn fail_fatal() {
    let f = Fixture::new().await;
    let job = f
        .job(
            scan("lib1", Priority::Normal),
            vec![probe("a"), probe("b"), probe("c")],
        )
        .await;
    let pending = f.pending().await;
    let (a, b) = (pending["probe/a"].id.clone(), pending["probe/b"].id.clone());
    f.claim(&a).await;
    f.claim(&b).await;

    let cancellation = f.store.fail_fatal(&a, "root missing").await.expect("fatal");
    assert_eq!(cancellation.canceled, 1);
    assert_eq!(cancellation.running, vec![b.clone()]);
    let failed = f.get_job(&job.id).await;
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(failed.error, "root missing");
    assert_eq!(failed.tasks_failed, 1);
    assert!(!failed.finished_at.is_zero());
    assert_eq!(f.task_by_key("probe", "c").await.state, TaskState::Canceled);

    // The running sibling is interrupted: it ends canceled, the job stays failed.
    f.store.cancel_task(&b).await.expect("cancel");
    assert_eq!(f.get_job(&job.id).await.state, JobState::Failed);
    f.check_counters().await;
}

#[tokio::test]
async fn requeue_preemption_bumps_once() {
    let f = Fixture::new().await;
    f.job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    let id = f.pending().await["probe/a"].id.clone();

    f.claim(&id).await;
    f.store
        .requeue(
            &id,
            &RequeueOptions {
                preempted: true,
                ..RequeueOptions::default()
            },
        )
        .await
        .expect("requeue");
    let task = f.store.get_task(&id).await.expect("task");
    assert_eq!(task.state, TaskState::Pending);
    assert_eq!(task.priority, Priority::Requested);
    assert!(task.boost && task.bumped);
    assert_eq!(task.attempts, 0);

    // Priority is capped, and a second preemption does not raise it again.
    f.job(
        NewJob {
            kind: "metadata".to_string(),
            key: "lib1".to_string(),
            priority: Priority::Background,
            ..NewJob::default()
        },
        vec![NewTask::new("m", "x")],
    )
    .await;
    let mid = f.pending().await["m/x"].id.clone();
    f.claim(&mid).await;
    for _ in 0..2 {
        f.store
            .requeue(
                &mid,
                &RequeueOptions {
                    preempted: true,
                    ..RequeueOptions::default()
                },
            )
            .await
            .expect("requeue");
        f.claim(&mid).await;
    }
    assert_eq!(
        f.store.get_task(&mid).await.expect("task").priority,
        Priority::Normal
    );

    // Plain requeue (pause, shutdown, unavailable) changes nothing but the
    // state and delay.
    let later = Timestamp(f.now().0 + 5 * MINUTE.0 / 1_000_000);
    f.store
        .requeue(
            &mid,
            &RequeueOptions {
                run_after: later,
                ..RequeueOptions::default()
            },
        )
        .await
        .expect("requeue");
    let task = f.store.get_task(&mid).await.expect("task");
    assert_eq!(task.state, TaskState::Pending);
    assert_eq!(task.attempts, 0);
    assert_eq!(task.run_after, later);
    assert_err!(
        f.store.requeue(&mid, &RequeueOptions::default()).await,
        "not_running"
    );
}

#[tokio::test]
async fn requeue_of_canceled_job_cancels_task() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    let id = f.pending().await["probe/a"].id.clone();
    f.claim(&id).await;

    let cancellation = f.store.cancel_job(&job.id).await.expect("cancel");
    assert_eq!(cancellation.running, vec![id.clone()]);
    f.store
        .requeue(&id, &RequeueOptions::default())
        .await
        .expect("requeue");
    assert_eq!(
        f.store.get_task(&id).await.expect("task").state,
        TaskState::Canceled
    );
    assert!(!f.pending().await.contains_key("probe/a"));
    f.check_counters().await;
}

#[tokio::test]
async fn cancel_job() {
    let f = Fixture::new().await;
    let job = f
        .job(
            scan("lib1", Priority::Normal),
            vec![probe("a"), probe("b"), probe("c")],
        )
        .await;
    let pending = f.pending().await;
    let (a, b) = (pending["probe/a"].id.clone(), pending["probe/b"].id.clone());
    f.claim(&a).await;
    f.store
        .fail(
            &a,
            &FailSpec {
                error: "x".to_string(),
                retry_at: Timestamp(f.now().0 + HOUR.0 / 1_000_000),
            },
        )
        .await
        .expect("fail");
    f.claim(&b).await;

    let cancellation = f.store.cancel_job(&job.id).await.expect("cancel");
    assert_eq!(cancellation.canceled, 1);
    assert_eq!(cancellation.running, vec![b.clone()]);
    let canceled = f.get_job(&job.id).await;
    assert_eq!(canceled.state, JobState::Canceled);
    assert!(!canceled.finished_at.is_zero());
    assert_eq!(canceled.tasks_total, 3);
    let failed = f.store.get_task(&a).await.expect("failed task");
    assert_eq!(failed.state, TaskState::Failed);
    assert!(failed.retry_at.is_zero());
    assert_err!(f.store.cancel_job(&job.id).await, "job_inactive");
    assert_err!(
        f.store.retry_failed(&a, Priority::Requested, false).await,
        "job_inactive"
    );

    // Canceling a running task of a canceled job leaves the job canceled.
    f.store.cancel_task(&b).await.expect("cancel task");
    assert_eq!(f.get_job(&job.id).await.state, JobState::Canceled);
    // The key is free again.
    f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    f.check_counters().await;
}

#[tokio::test]
async fn cancel_last_pending_task_completes_job() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    f.store
        .cancel_task(&f.pending().await["probe/a"].id.clone())
        .await
        .expect("cancel task");
    assert_eq!(f.get_job(&job.id).await.state, JobState::Completed);
    f.check_counters().await;
}

#[tokio::test]
async fn promote_job_only_raises() {
    let f = Fixture::new().await;
    let job = f
        .job(
            scan("lib1", Priority::Background),
            vec![probe("a"), probe("b")],
        )
        .await;
    let b = f.pending().await["probe/b"].id.clone();
    f.claim(&b).await;

    assert!(f
        .store
        .promote_job(&job.id, Priority::Normal)
        .await
        .expect("promote"));
    assert_eq!(f.get_job(&job.id).await.priority, Priority::Normal);
    assert_eq!(f.pending().await["probe/a"].priority, Priority::Normal);
    assert_eq!(
        f.store.get_task(&b).await.expect("task").priority,
        Priority::Background
    );
    assert!(!f
        .store
        .promote_job(&job.id, Priority::Background)
        .await
        .expect("lower"));
    assert_eq!(f.get_job(&job.id).await.priority, Priority::Normal);
    f.check_counters().await;
}

#[tokio::test]
async fn promote_job_concurrent_max_wins() {
    let levels = [
        Priority::Idle,
        Priority::Background,
        Priority::Normal,
        Priority::Requested,
    ];
    for first in levels {
        let f = Fixture::new().await;
        let job = f
            .job(
                scan("lib1", Priority::Background),
                vec![probe("a"), probe("b"), probe("c")],
            )
            .await;
        let c = f.pending().await["probe/c"].id.clone();
        f.claim(&c).await;

        let mut order = vec![first];
        for level in levels {
            if level != first {
                order.push(level);
            }
        }
        let mut handles = Vec::new();
        for level in &order {
            let store = Arc::clone(&f.store);
            let id = job.id.clone();
            let level = *level;
            handles.push(tokio::spawn(
                async move { store.promote_job(&id, level).await },
            ));
        }
        for handle in handles {
            let result = handle.await.expect("task");
            assert!(result.is_ok(), "promote failed: {result:?}");
        }

        assert_eq!(f.get_job(&job.id).await.priority, Priority::Requested);
        for (key, pending) in f.pending().await {
            assert_eq!(pending.job_id, job.id, "pending {key}");
            assert_eq!(pending.priority, Priority::Requested, "pending {key}");
        }
        let running = f.task_by_key("probe", "c").await;
        assert_eq!(running.state, TaskState::Running);
        assert_eq!(running.job_id, job.id);
        assert_eq!(running.priority, Priority::Background);

        // A late request at the lowest level changes nothing again.
        assert!(!f
            .store
            .promote_job(&job.id, Priority::Idle)
            .await
            .expect("low"));
        assert_eq!(f.get_job(&job.id).await.priority, Priority::Requested);
        let a = f.pending().await["probe/a"].id.clone();
        assert_eq!(
            f.store.get_task(&a).await.expect("task").priority,
            Priority::Requested
        );
        f.check_counters().await;
    }
}

#[tokio::test]
async fn promote_job_absent_and_inactive() {
    let f = Fixture::new().await;
    assert_err!(
        f.store.promote_job("missing", Priority::Requested).await,
        "not_found"
    );

    // Completed.
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Background), vec![probe("a")])
        .await;
    let a = f.pending().await["probe/a"].id.clone();
    f.claim(&a).await;
    f.store
        .succeed(&f.task_by_key("probe", "a").await.id)
        .await
        .expect("succeed");
    let before = f.get_job(&job.id).await;
    let row = f.snapshot_task("probe", "a").await;
    assert_err!(
        f.store.promote_job(&job.id, Priority::Requested).await,
        "job_inactive"
    );
    let after = f.get_job(&job.id).await;
    assert_eq!(
        (after.state, after.priority),
        (before.state, before.priority)
    );
    assert_eq!(f.snapshot_task("probe", "a").await, row);

    // Canceled.
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Background), vec![probe("a")])
        .await;
    f.store.cancel_job(&job.id).await.expect("cancel");
    let before = f.get_job(&job.id).await;
    let row = f.snapshot_task("probe", "a").await;
    assert_err!(
        f.store.promote_job(&job.id, Priority::Requested).await,
        "job_inactive"
    );
    let after = f.get_job(&job.id).await;
    assert_eq!(
        (after.state, after.priority),
        (before.state, before.priority)
    );
    assert_eq!(f.snapshot_task("probe", "a").await, row);
}

#[tokio::test]
async fn promote_job_paused_job_is_still_active() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Background), vec![probe("a")])
        .await;
    let paused = f.store.pause_job(&job.id).await.expect("pause");
    assert_eq!(paused.state, JobState::Paused);
    assert!(f
        .store
        .promote_job(&job.id, Priority::Requested)
        .await
        .expect("promote"));
    let promoted = f.get_job(&job.id).await;
    assert_eq!(promoted.state, JobState::Paused);
    assert_eq!(promoted.priority, Priority::Requested);
    assert_eq!(f.pending().await["probe/a"].priority, Priority::Requested);
    assert!(!f
        .store
        .promote_job(&job.id, Priority::Normal)
        .await
        .expect("lower"));
    assert_eq!(f.get_job(&job.id).await.priority, Priority::Requested);
}

#[tokio::test]
async fn recover() {
    let f = Fixture::new().await;
    let live = f
        .job(scan("lib1", Priority::Normal), vec![probe("a"), probe("b")])
        .await;
    let paused = f
        .job(scan("lib2", Priority::Normal), vec![probe("c")])
        .await;
    let paused_fresh = f
        .job(scan("lib3", Priority::Normal), vec![probe("d")])
        .await;
    let dead = f
        .job(scan("lib4", Priority::Normal), vec![probe("e")])
        .await;

    let a = f.pending().await["probe/a"].id.clone();
    f.claim(&a).await;
    let c = f.pending().await["probe/c"].id.clone();
    f.claim(&c).await;
    f.store.pause_job(&paused.id).await.expect("pause");
    f.store.pause_job(&paused_fresh.id).await.expect("pause");
    let e = f.pending().await["probe/e"].id.clone();
    f.claim(&e).await;
    f.store.cancel_job(&dead.id).await.expect("cancel");
    // A retry in flight: attempts survive recovery.
    f.store.retry(&a, "boom", f.now()).await.expect("retry");
    f.claim(&a).await;

    let recovered = f.store.recover().await.expect("recover");
    assert_eq!(
        (recovered.requeued, recovered.canceled, recovered.resumed),
        (2, 1, 2),
        "recovery = {recovered:?}"
    );
    let task_a = f.store.get_task(&a).await.expect("task");
    assert_eq!(task_a.state, TaskState::Pending);
    assert_eq!(task_a.attempts, 1);
    assert!(task_a.started_at.is_zero());
    assert_eq!(
        f.store.get_task(&e).await.expect("task").state,
        TaskState::Canceled
    );
    assert_eq!(f.get_job(&live.id).await.state, JobState::Running);
    assert_eq!(f.get_job(&paused.id).await.state, JobState::Running);
    assert_eq!(f.get_job(&paused_fresh.id).await.state, JobState::Queued);
    assert_eq!(f.pending().await.len(), 4);
    f.check_counters().await;
}

/// A finished job of `key` with a failed task and one stored log line, an
/// hour later on the fixture clock.
async fn finished_job(f: &Fixture, key: &str) -> Job {
    let (job, _, _) = f
        .store
        .insert_job(&scan(key, Priority::Normal), &[probe(key)])
        .await
        .expect("job");
    let row =
        f.db.query("SELECT id FROM tasks WHERE kind = 'probe' AND key = ?")
            .bind(key)
            .fetch_one(&f.db)
            .await
            .expect("task row");
    let id: String = row.get_index(0).expect("id");
    f.store.claim(&id).await.expect("claim").expect("claimed");
    f.store
        .fail(
            &id,
            &FailSpec {
                error: "x".to_string(),
                retry_at: Timestamp::ZERO,
            },
        )
        .await
        .expect("fail");
    f.store
        .append_logs(
            &job.id,
            &[LogLine {
                level: "info".to_string(),
                message: key.to_string(),
                ..LogLine::default()
            }],
            0,
        )
        .await
        .expect("logs");
    f.advance(HOUR);
    f.get_job(&job.id).await
}

#[tokio::test]
async fn prune() {
    let f = Fixture::new().await;
    let mut old = Vec::new();
    for key in ["j1", "j2"] {
        old.push(finished_job(&f, key).await);
    }
    f.advance(Duration(48 * HOUR.0));
    let mut mid = Vec::new();
    for key in ["j3", "j4", "j5"] {
        mid.push(finished_job(&f, key).await);
    }
    let active = f
        .job(scan("live", Priority::Normal), vec![probe("live")])
        .await;

    // Keep the newest 3 finished jobs: j1 and j2 go, with their tasks and logs.
    let pruned = f
        .store
        .prune(PrunePolicy {
            keep_jobs: 3,
            ..PrunePolicy::default()
        })
        .await
        .expect("prune");
    assert_eq!(
        (pruned.jobs, pruned.tasks, pruned.logs),
        (2, 2, 2),
        "prune by count = {pruned:?}"
    );
    for job in &old {
        assert_err!(f.store.get_job(&job.id).await, "not_found");
    }
    for job in &mid {
        assert!(
            f.store.get_job(&job.id).await.is_ok(),
            "job {} pruned",
            job.key
        );
    }

    // Age: everything finished more than 30 minutes ago, active jobs excepted.
    f.advance(Duration(24 * HOUR.0));
    let pruned = f
        .store
        .prune(PrunePolicy {
            max_age: Duration(30 * MINUTE.0),
            ..PrunePolicy::default()
        })
        .await
        .expect("prune");
    assert_eq!(
        (pruned.jobs, pruned.tasks, pruned.logs),
        (3, 3, 3),
        "prune by age = {pruned:?}"
    );
    assert!(
        f.store.get_job(&active.id).await.is_ok(),
        "active job pruned"
    );
    assert!(f.pending().await.contains_key("probe/live"));
    f.check_counters().await;
}

#[tokio::test]
async fn prune_standalone_tasks_and_old_logs() {
    let f = Fixture::new().await;
    f.store
        .enqueue_standalone(Priority::Requested, &[probe("a"), probe("b")])
        .await
        .expect("standalone");
    let pending = f.pending().await;
    let (a, b) = (pending["probe/a"].id.clone(), pending["probe/b"].id.clone());
    f.claim(&a).await;
    f.store
        .fail(
            &a,
            &FailSpec {
                error: "x".to_string(),
                retry_at: Timestamp::ZERO,
            },
        )
        .await
        .expect("fail");
    f.claim(&b).await;
    f.store
        .fail(
            &b,
            &FailSpec {
                error: "x".to_string(),
                retry_at: Timestamp(f.now().0 + 7 * 24 * HOUR.0 / 1_000_000),
            },
        )
        .await
        .expect("fail");
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("c")])
        .await;
    f.store
        .append_logs(
            &job.id,
            &[LogLine {
                message: "old".to_string(),
                ..LogLine::default()
            }],
            0,
        )
        .await
        .expect("logs");
    f.advance(Duration(2 * HOUR.0));
    f.store
        .append_logs(
            &job.id,
            &[LogLine {
                message: "new".to_string(),
                ..LogLine::default()
            }],
            0,
        )
        .await
        .expect("logs");

    let pruned = f
        .store
        .prune(PrunePolicy {
            max_age: HOUR,
            log_max_age: HOUR,
            ..PrunePolicy::default()
        })
        .await
        .expect("prune");
    assert_eq!(
        (pruned.jobs, pruned.tasks, pruned.logs),
        (0, 1, 1),
        "prune = {pruned:?}"
    );
    assert_err!(f.store.get_task(&a).await, "not_found");
    assert!(f.store.get_task(&b).await.is_ok());
    let lines = f.store.job_logs(&job.id, 0, 0).await.expect("logs");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].message, "new");
    f.check_counters().await;
}

#[tokio::test]
async fn job_logs() {
    let f = Fixture::new().await;
    let job = f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    let line = |i: i64| LogLine {
        level: "info".to_string(),
        message: format!("m{i}"),
        attrs: Some(json!({"n": i})),
        ..LogLine::default()
    };
    f.store
        .append_logs(&job.id, &[line(1), line(2), line(3)], 4)
        .await
        .expect("logs");
    f.store
        .append_logs(&job.id, &[line(4), line(5), line(6)], 4)
        .await
        .expect("logs");
    let lines = f.store.job_logs(&job.id, 0, 0).await.expect("logs");
    assert_eq!(lines.len(), 4);
    assert_eq!((lines[0].seq, lines[3].seq), (3, 6));
    assert_eq!(lines[0].message, "m3");
    assert_eq!(lines[3].attrs, Some(json!({"n": 6})));
    let after = f.store.job_logs(&job.id, 4, 1).await.expect("logs");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].seq, 5);
    assert!(
        f.store.append_logs("missing", &[line(1)], 0).await.is_err(),
        "log for a missing job was accepted"
    );
}

#[tokio::test]
async fn update_job_and_checkpoint() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    f.store
        .update_job(
            &job.id,
            &JobData {
                progress: Some(to_raw(&json!({"walked": 10}))),
                ..JobData::default()
            },
        )
        .await
        .expect("update");
    f.store
        .update_job(
            &job.id,
            &JobData {
                result: Some(to_raw(&json!({"added": 3}))),
                warnings: Some(json!(["gap"])),
                ..JobData::default()
            },
        )
        .await
        .expect("update");
    let updated = f.get_job(&job.id).await;
    assert_eq!(updated.progress, Some(to_raw(&json!({"walked": 10}))));
    assert_eq!(updated.result, Some(to_raw(&json!({"added": 3}))));
    assert_eq!(updated.warnings, Some(json!(["gap"])));
    assert_err!(
        f.store
            .update_job(
                "missing",
                &JobData {
                    result: Some(to_raw(&json!({}))),
                    ..JobData::default()
                }
            )
            .await,
        "not_found"
    );

    let id = f.pending().await["probe/a"].id.clone();
    assert_err!(
        f.store
            .save_checkpoint(&id, Some(&json!({"dir": "x"})))
            .await,
        "not_running"
    );
    f.claim(&id).await;
    f.store
        .save_checkpoint(&id, Some(&json!({"dir": "x"})))
        .await
        .expect("checkpoint");
    f.store
        .requeue(&id, &RequeueOptions::default())
        .await
        .expect("requeue");
    assert_eq!(f.claim(&id).await.checkpoint, Some(json!({"dir": "x"})));
}

#[tokio::test]
async fn priority_names() {
    for priority in [
        Priority::Idle,
        Priority::Background,
        Priority::Normal,
        Priority::Requested,
    ] {
        assert_eq!(Priority::parse(priority.as_str()), Some(priority));
    }
    assert_eq!(Priority::parse("urgent"), None);
    assert_eq!(Priority::Normal.bump(), Priority::Requested);
    assert_eq!(Priority::Idle.bump(), Priority::Background);
}

#[tokio::test]
async fn latest_job_returns_the_newest_of_a_kind_and_key() {
    let f = Fixture::new().await;
    let older = f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    f.store.cancel_job(&older.id).await.expect("cancel");
    f.advance(SECOND);
    let newer = f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    let latest = f
        .store
        .latest_job("scan", "lib1")
        .await
        .expect("latest")
        .expect("latest");
    assert_eq!(latest.id, newer.id);
    assert!(f
        .store
        .latest_job("scan", "missing")
        .await
        .expect("latest")
        .is_none());
}

#[tokio::test]
async fn insert_job_concurrent_same_key_one_winner() {
    let f = Fixture::new().await;
    let mut handles = Vec::new();
    for _ in 0..8 {
        let store = Arc::clone(&f.store);
        handles.push(tokio::spawn(async move {
            store
                .insert_job(&scan("lib1", Priority::Normal), &[probe("a")])
                .await
        }));
    }
    let mut created = Vec::new();
    let mut conflicts = 0;
    for handle in handles {
        let (job, _, conflict) = handle.await.expect("task").expect("insert");
        match conflict {
            Some(Error::JobActive) => conflicts += 1,
            Some(other) => panic!("unexpected error {other}"),
            None => created.push(job.id),
        }
    }
    assert_eq!(created.len(), 1, "winners: {created:?}");
    assert_eq!(conflicts, 7);
    let jobs = f.store.list_jobs(&[]).await.expect("jobs");
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].tasks_total, 1);
    f.check_counters().await;
}

#[tokio::test]
async fn insert_job_concurrent_different_keys_independent() {
    let f = Fixture::new().await;
    let mut handles = Vec::new();
    for i in 0..8 {
        let store = Arc::clone(&f.store);
        handles.push(tokio::spawn(async move {
            store
                .insert_job(
                    &scan(&format!("lib{i}"), Priority::Normal),
                    &[probe(&format!("a{i}"))],
                )
                .await
        }));
    }
    let mut created = 0;
    for handle in handles {
        let (_, _, conflict) = handle.await.expect("task").expect("insert");
        assert!(conflict.is_none());
        created += 1;
    }
    assert_eq!(created, 8);
    let jobs = f.store.list_jobs(&[]).await.expect("jobs");
    assert_eq!(jobs.len(), 8);
    for job in &jobs {
        assert_eq!(job.tasks_total, 1);
    }
    f.check_counters().await;
}

#[tokio::test]
async fn enqueue_standalone_and_enqueue_concurrent_same_key() {
    let f = Fixture::new().await;
    let job = f.job(scan("lib1", Priority::Normal), Vec::new()).await;
    let mut handles = Vec::new();
    for _ in 0..8 {
        let store = Arc::clone(&f.store);
        let id = job.id.clone();
        handles.push(tokio::spawn(async move {
            store.enqueue(&id, &[probe("a")]).await
        }));
    }
    let mut added = 0;
    let mut covered = 0;
    for handle in handles {
        let res = handle.await.expect("task").expect("enqueue");
        added += res.added;
        covered += res.covered + res.moved;
    }
    assert_eq!(added, 1);
    assert_eq!(covered, 7);
    assert_eq!(f.get_job(&job.id).await.tasks_total, 1);
    assert_eq!(f.pending().await.len(), 1);
    f.check_counters().await;
}

#[test]
fn lane_sizes_resolve() {
    // Workers max(4, procs), disk 4, cpu max(1, procs/2), tmdb 1, prefetch and prefetch_now 1.
    let sizes = LaneSizes::default().resolve(8);
    assert_eq!(sizes[LANE_WORKERS], 8);
    assert_eq!(sizes[LANE_DISK], 4);
    assert_eq!(sizes[LANE_CPU], 4);
    assert_eq!(sizes[LANE_TMDB], 1);
    assert_eq!(sizes[LANE_TMDB_DETAILS], 1);
    assert_eq!(sizes[LANE_PREFETCH], 1);
    assert_eq!(sizes[LANE_PREFETCH_NOW], 1);

    let small = LaneSizes::default().resolve(2);
    assert_eq!(small[LANE_WORKERS], 4);
    assert_eq!(small[LANE_CPU], 1);

    let configured = LaneSizes {
        workers: 2,
        disk: 1,
        cpu: 3,
        tmdb: 5,
    }
    .resolve(8);
    assert_eq!(
        (
            configured[LANE_WORKERS],
            configured[LANE_DISK],
            configured[LANE_CPU],
            configured[LANE_TMDB],
            configured[LANE_TMDB_DETAILS]
        ),
        (2, 1, 3, 5, 5)
    );
}

/// The static governor must pass the configured size through; the scheduler's
/// use of a governor is `dispatch_tests::governor_sets_capacity`.
#[test]
fn static_governor_passes_capacity_through() {
    struct Half;
    impl Governor for Half {
        fn capacity(&self, _lane: &str, configured: i64) -> i64 {
            configured / 2
        }
    }
    assert_eq!(Half.capacity(LANE_DISK, 8), 4);
    assert_eq!(StaticGovernor.capacity(LANE_DISK, 8), 8);
}

// --- the log batch writer and the enqueue races (port of
// `store_logs_batch_cancel_test.go` and `store_enqueue_race_test.go`) --------

/// One stored log line with a distinct timestamp, level, message and attrs, so
/// a round trip can be checked field by field.
fn log_line_at(i: i64, at: Timestamp) -> LogLine {
    let level = if i % 3 == 0 { "warn" } else { "info" };
    LogLine {
        level: level.to_string(),
        message: format!("line-{i:04}"),
        attrs: Some(json!({"i": i})),
        ..LogLine {
            at,
            ..LogLine::default()
        }
    }
}

/// Appends `n` lines numbered `first..first+n-1`, one millisecond apart.
async fn append_log_lines(f: &Fixture, job_id: &str, first: i64, n: i64, keep: i64) {
    let lines: Vec<LogLine> = (0..n)
        .map(|i| log_line_at(first + i, Timestamp(f.now().0 + (first + i))))
        .collect();
    f.store
        .append_logs(job_id, &lines, keep)
        .await
        .unwrap_or_else(|e| panic!("append {n} lines from {first}: {e}"));
}

/// Checks that the stored log is exactly the contiguous seq range
/// `first..=last`, with every field of each line intact.
async fn expect_log_window(f: &Fixture, job_id: &str, first: i64, last: i64) {
    let lines = f.store.job_logs(job_id, 0, 0).await.expect("read logs");
    let want = last - first + 1;
    assert_eq!(
        lines.len() as i64,
        want,
        "stored {} lines, want {want} (seq {first}..{last})",
        lines.len()
    );
    for (index, got) in lines.iter().enumerate() {
        let n = first + index as i64;
        assert_eq!(got.seq, n, "line {index}: seq = {}, want {n}", got.seq);
        let want_line = log_line_at(got.seq, Timestamp(f.now().0 + got.seq));
        assert_eq!(
            got.at.0, want_line.at.0,
            "seq {}: at = {}, want {}",
            got.seq, got.at.0, want_line.at.0
        );
        assert_eq!(
            (got.level.as_str(), got.message.as_str()),
            (want_line.level.as_str(), want_line.message.as_str()),
            "seq {}: level/message = {:?}/{:?}, want {:?}/{:?}",
            got.seq,
            got.level,
            got.message,
            want_line.level,
            want_line.message
        );
        assert_eq!(
            got.attrs, want_line.attrs,
            "seq {}: attrs = {:?}, want {:?}",
            got.seq, got.attrs, want_line.attrs
        );
    }
}

/// Counts the pending and running tasks attached to a job.
async fn count_live_tasks_for_job(f: &Fixture, job_id: &str) -> i64 {
    let row = f
        .db
        .query("SELECT COUNT(*) FROM tasks WHERE job_id = ? AND state IN ('pending', 'running')")
        .bind(job_id)
        .fetch_one(&f.db)
        .await
        .expect("count live tasks");
    row.get_index(0).expect("count")
}

/// Counts live tasks whose job already finished. Any value but zero is a leak.
async fn count_live_tasks_on_finished_jobs(f: &Fixture) -> i64 {
    let row =
        f.db.query(
            "SELECT COUNT(*) FROM tasks t JOIN jobs j ON t.job_id = j.id \
             WHERE t.state IN ('pending', 'running') \
             AND j.state NOT IN ('queued', 'running', 'paused')",
        )
        .fetch_one(&f.db)
        .await
        .expect("count leaked tasks");
    row.get_index(0).expect("count")
}

#[tokio::test]
async fn append_logs_batches_over_hundred_lines() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("logs-batch", Priority::Normal), Vec::new())
        .await;

    let n = 250; // 100 + 100 + 50: three INSERT batches
    append_log_lines(&f, &job.id, 1, n, 0).await;
    expect_log_window(&f, &job.id, 1, n).await;

    // Reading after the first batch boundary continues at seq 101.
    let got = f.store.job_logs(&job.id, 100, 100).await.expect("page");
    assert_eq!(got.len(), 100);
    assert_eq!(
        (got[0].seq, got[got.len() - 1].seq),
        (101, 200),
        "after 100, limit 100: {} lines, first seq {}, last seq {}; want 100 lines 101..200",
        got.len(),
        got[0].seq,
        got[got.len() - 1].seq
    );
    let tail = f.store.job_logs(&job.id, n, 0).await.expect("tail");
    assert_eq!(
        tail.len(),
        0,
        "after last seq = {} lines, want none",
        tail.len()
    );
}

#[tokio::test]
async fn append_logs_retention_across_batch_boundaries() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("logs-retain", Priority::Normal), Vec::new())
        .await;

    // 150 lines in one call, keeping 120: the trim cut (seq 31) falls inside
    // the first 100-line INSERT batch.
    append_log_lines(&f, &job.id, 1, 150, 120).await;
    expect_log_window(&f, &job.id, 31, 150).await;

    // A second append continues the sequence and trims again: 111..230.
    append_log_lines(&f, &job.id, 151, 80, 120).await;
    expect_log_window(&f, &job.id, 111, 230).await;

    // A third, >100-line append with a larger cap: 181..380.
    append_log_lines(&f, &job.id, 231, 150, 200).await;
    expect_log_window(&f, &job.id, 181, 380).await;

    // The next sequence is still one past the highest ever written, even though
    // earlier lines were trimmed away.
    append_log_lines(&f, &job.id, 381, 1, 200).await;
    expect_log_window(&f, &job.id, 182, 381).await;
}

#[tokio::test]
async fn append_logs_rollback_on_invalid_job() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("logs-valid", Priority::Normal), Vec::new())
        .await;
    append_log_lines(&f, &job.id, 1, 3, 0).await;

    let lines: Vec<LogLine> = (0..250).map(|i| log_line_at(i, f.now())).collect();
    assert!(
        f.store.append_logs("missing-job", &lines, 0).await.is_err(),
        "append to a missing job was accepted"
    );

    // Nothing was committed for the missing job, even from the first (partial)
    // INSERT batch.
    let row =
        f.db.query("SELECT COUNT(*) FROM job_logs WHERE job_id = ?")
            .bind("missing-job")
            .fetch_one(&f.db)
            .await
            .expect("count missing job logs");
    let leaked: i64 = row.get_index(0).expect("count");
    assert_eq!(
        leaked, 0,
        "{leaked} log lines committed for the missing job"
    );

    // The valid job is untouched and its sequence continues from 4.
    expect_log_window(&f, &job.id, 1, 3).await;
    append_log_lines(&f, &job.id, 4, 2, 0).await;
    expect_log_window(&f, &job.id, 1, 5).await;

    // Sequences are per job: another job starts at 1 regardless of the failed
    // append and the first job's progress.
    let other = f
        .job(scan("logs-other", Priority::Normal), Vec::new())
        .await;
    append_log_lines(&f, &other.id, 1, 1, 0).await;
    expect_log_window(&f, &other.id, 1, 1).await;
}

#[tokio::test]
async fn enqueue_concurrent_with_last_task_completion() {
    // The window is one transaction wide, so both orders are exercised and the
    // invariants are asserted either way.
    for extra in [1usize, 2] {
        let f = Fixture::new().await;
        let mut enqueue_won = 0;
        let mut completion_won = 0;

        for round in 0..16 {
            let task_key = format!("last-{extra}-{round}");
            let job = f
                .job(
                    scan(&format!("race-lib-{extra}-{round}"), Priority::Normal),
                    vec![probe(&task_key)],
                )
                .await;
            let seed = f.pending().await[&format!("probe/{task_key}")].id.clone();
            f.claim(&seed).await;

            let mut results: Vec<(Option<EnqueueResult>, Option<Error>)> = Vec::new();
            // A barrier releases every caller at once; the runtime's poll order
            // decides the winner, and the invariants hold either way.
            let start = Arc::new(tokio::sync::Barrier::new(extra + 1));
            let mut handles = Vec::new();
            let succeed = {
                let store = Arc::clone(&f.store);
                let start = Arc::clone(&start);
                tokio::spawn(async move {
                    start.wait().await;
                    store.succeed(&seed).await
                })
            };
            for i in 0..extra {
                let store = Arc::clone(&f.store);
                let start = Arc::clone(&start);
                let job_id = job.id.clone();
                // Distinct keys, so each enqueue either wins or loses on the
                // job's state alone; no two enqueues dedup each other.
                let key = format!("{task_key}-extra-{i}");
                handles.push(tokio::spawn(async move {
                    start.wait().await;
                    store.enqueue(&job_id, &[probe(&key)]).await
                }));
            }
            let succeeded = succeed.await.expect("succeed task");
            assert!(succeeded.is_ok(), "round {round}: succeed: {succeeded:?}");
            for handle in handles {
                results.push(match handle.await.expect("enqueue task") {
                    Ok(result) => (Some(result), None),
                    Err(error) => (None, Some(error)),
                });
            }

            let mut won = 0;
            for (index, (result, error)) in results.iter().enumerate() {
                match error {
                    None => {
                        won += 1;
                        let result = result.as_ref().expect("result");
                        assert_eq!(
                            result.added, 1,
                            "round {round} enqueue {index}: result {result:?}, want one added task"
                        );
                    }
                    Some(Error::JobInactive) => {
                        let result = result.clone().unwrap_or_default();
                        assert_eq!(
                            (result.added, result.pending.len()),
                            (0, 0),
                            "round {round} enqueue {index}: losing call changed tasks: {result:?}"
                        );
                    }
                    Some(other) => {
                        panic!("round {round} enqueue {index}: {other}, want nil or job_inactive")
                    }
                }
            }

            let job_now = f.get_job(&job.id).await;
            let live = count_live_tasks_for_job(&f, &job.id).await;
            assert_eq!(
                live, won as i64,
                "round {round}: {live} live tasks attached to the job, want {won}"
            );
            assert_eq!(
                (job_now.tasks_total, job_now.tasks_done),
                (1 + won as i64, 1),
                "round {round}: job counters total {} done {}, want {} and 1",
                job_now.tasks_total,
                job_now.tasks_done,
                1 + won
            );
            if won > 0 {
                enqueue_won += 1;
                assert!(
                    job_now.state.active(),
                    "round {round}: job is {:?} after an enqueue won, want active",
                    job_now.state
                );
                assert!(
                    job_now.finished_at.is_zero(),
                    "round {round}: active job has a finish time"
                );
                continue;
            }

            completion_won += 1;
            assert_eq!(
                job_now.state,
                JobState::Completed,
                "round {round}: job is {:?} after completion won, want completed",
                job_now.state
            );
            assert!(
                !job_now.finished_at.is_zero(),
                "round {round}: completed job has no finish time"
            );
        }

        assert_eq!(
            enqueue_won + completion_won,
            16,
            "enqueue won {enqueue_won} of 16 rounds, completion won {completion_won}"
        );
        let leaked = count_live_tasks_on_finished_jobs(&f).await;
        assert_eq!(
            leaked, 0,
            "{leaked} live tasks are attached to finished jobs"
        );
    }
}

#[tokio::test]
async fn enqueue_concurrent_with_cancel_job() {
    let f = Fixture::new().await;
    let mut enqueue_won = 0;
    let mut cancel_won = 0;

    for round in 0..16 {
        let seed_key = format!("cancel-seed-{round}");
        let enq_key = format!("cancel-extra-{round}");
        let job = f
            .job(
                scan(&format!("cancel-job-{round}"), Priority::Normal),
                vec![probe(&seed_key)],
            )
            .await;

        // A barrier releases both callers at once; which transaction reaches the
        // store first alternates with the runtime's poll order.
        let start = Arc::new(tokio::sync::Barrier::new(2));
        let enqueue = {
            let store = Arc::clone(&f.store);
            let start = Arc::clone(&start);
            let job_id = job.id.clone();
            let key = enq_key.clone();
            tokio::spawn(async move {
                start.wait().await;
                store.enqueue(&job_id, &[probe(&key)]).await
            })
        };
        let cancel = {
            let store = Arc::clone(&f.store);
            let start = Arc::clone(&start);
            let job_id = job.id.clone();
            tokio::spawn(async move {
                start.wait().await;
                store.cancel_job(&job_id).await
            })
        };
        let enqueued = enqueue.await.expect("enqueue task");
        let cancellation = cancel.await.expect("cancel task").expect("cancel");

        assert_eq!(
            cancellation.running.len(),
            0,
            "round {round}: cancel reported running tasks {:?}, want none",
            cancellation.running
        );

        let won = enqueued.is_ok();
        match &enqueued {
            Ok(result) => {
                enqueue_won += 1;
                assert_eq!(
                    (result.added, result.pending.len()),
                    (1, 1),
                    "round {round}: enqueue result {result:?}, want one added task"
                );
            }
            Err(Error::JobInactive) => cancel_won += 1,
            Err(other) => panic!("round {round}: enqueue: {other}, want nil or job_inactive"),
        }
        if enqueued.is_err() {
            // The losing call must not have inserted anything.
            assert!(
                f.pending().await.is_empty(),
                "round {round}: the losing enqueue left a pending task"
            );
        }

        // The job is canceled in either order, with no live work left.
        let job_now = f.get_job(&job.id).await;
        assert_eq!(
            job_now.state,
            JobState::Canceled,
            "round {round}: job state = {:?}, want canceled",
            job_now.state
        );
        assert!(
            !job_now.finished_at.is_zero(),
            "round {round}: canceled job has no finish time"
        );
        let live = count_live_tasks_for_job(&f, &job.id).await;
        assert_eq!(
            live, 0,
            "round {round}: {live} pending or running tasks left in the canceled job"
        );

        // Counters describe the seed plus the extra task exactly when the
        // enqueue won.
        let want_tasks = if won { 2 } else { 1 };
        let row =
            f.db.query("SELECT COUNT(*) FROM tasks WHERE job_id = ?")
                .bind(&job.id)
                .fetch_one(&f.db)
                .await
                .expect("count stored tasks");
        let stored: i64 = row.get_index(0).expect("count");
        assert_eq!(
            stored, want_tasks,
            "round {round}: {stored} stored tasks, want {want_tasks}"
        );
        assert_eq!(
            (
                job_now.tasks_total,
                job_now.tasks_done,
                job_now.tasks_failed
            ),
            (want_tasks, 0, 0),
            "round {round}: job counters total {} done {} failed {}, want {want_tasks}/0/0",
            job_now.tasks_total,
            job_now.tasks_done,
            job_now.tasks_failed
        );
        assert_eq!(
            cancellation.canceled, want_tasks,
            "round {round}: cancel reported {} canceled tasks, want {want_tasks}",
            cancellation.canceled
        );

        // The extra task exists only if the enqueue won, and then it is
        // canceled rather than pending.
        let row =
            f.db.query("SELECT state FROM tasks WHERE kind = 'probe' AND key = ?")
                .bind(&enq_key)
                .fetch_optional(&f.db)
                .await
                .expect("extra task row");
        if won {
            let state: String = row
                .expect("the winning task row is missing")
                .get_index(0)
                .expect("state");
            assert_eq!(
                TaskState::parse(&state),
                Some(TaskState::Canceled),
                "round {round}: winning task state = {state:?}, want canceled"
            );
        } else {
            assert!(
                row.is_none(),
                "round {round}: losing enqueue left a task row behind"
            );
        }
    }

    assert_eq!(
        enqueue_won + cancel_won,
        16,
        "enqueue won {enqueue_won} of 16 rounds, cancel won {cancel_won}"
    );
    let leaked = count_live_tasks_on_finished_jobs(&f).await;
    assert_eq!(
        leaked, 0,
        "{leaked} live tasks are attached to finished jobs"
    );
    assert!(
        f.pending().await.is_empty(),
        "{} tasks are still pending after every job was canceled",
        f.pending().await.len()
    );
}

#[tokio::test]
async fn failed_tasks_lists_a_kinds_failures_newest_first() {
    let f = Fixture::new().await;
    let job = f
        .job(
            NewJob {
                kind: "j".to_string(),
                key: "k".to_string(),
                priority: Priority::Normal,
                ..NewJob::default()
            },
            vec![probe("a"), probe("b"), NewTask::new("other", "c")],
        )
        .await;
    for key in ["a", "b", "c"] {
        let kind = if key == "c" { "other" } else { "probe" };
        let id = f.task_by_key(kind, key).await.id;
        f.claim(&id).await;
        f.store
            .fail(
                &id,
                &FailSpec {
                    error: format!("bad {key}"),
                    retry_at: Timestamp::ZERO,
                },
            )
            .await
            .expect("fail");
        f.advance(SECOND);
    }
    let got = f
        .store
        .failed_tasks("probe", 0)
        .await
        .expect("failed tasks");
    assert_eq!(
        got.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(),
        vec!["b", "a"],
        "failed probes = {:?}, want b then a",
        got.iter().map(|t| t.key.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(got[0].job_id, job.id);
    assert_eq!(
        f.store
            .failed_tasks("probe", 1)
            .await
            .expect("limited")
            .len(),
        1
    );
}

/// A job created during a request remembers the request id, so a report for
/// the request finds its job; one created outside a request has none.
#[tokio::test]
async fn insert_job_records_the_request_id() {
    use moss_platform::api::requestid::{scope, RequestId};
    let f = Fixture::new().await;
    let ids = RequestId {
        id: "req-42".to_string(),
        client: None,
        addr: None,
    };
    let inside = scope(ids, f.job(scan("lib1", Priority::Normal), vec![probe("a")])).await;
    let outside = f
        .job(scan("lib2", Priority::Normal), vec![probe("b")])
        .await;
    let read = |id: String| {
        let db = f.db.clone();
        async move {
            let row = db
                .query("SELECT request_id FROM jobs WHERE id = ?")
                .bind(id)
                .fetch_one(&db)
                .await
                .expect("job row");
            row.get_index::<Option<String>>(0).expect("request_id")
        }
    };
    assert_eq!(read(inside.id).await.as_deref(), Some("req-42"));
    assert_eq!(read(outside.id).await, None);
}

/// The live log stream gets scrubbed lines too, not only the stored log.
#[test]
fn live_log_stream_scrubs_secrets() {
    let hub = Arc::new(super::logs::LogHub::new(10));
    let (mut rx, _cancel) = hub.subscribe_cancellable(LogFilter::default());
    hub.publish(
        LogEvent {
            line: LogLine {
                message: "GET /3/movie?api_key=s3cr3t".to_string(),
                attrs: Some(json!({"token": "s3cr3t"})),
                ..LogLine::default()
            },
            task_id: "t1".to_string(),
            ..LogEvent::default()
        },
        false,
    );
    let event = rx.try_recv().expect("live line");
    assert!(
        !event.line.message.contains("s3cr3t"),
        "{}",
        event.line.message
    );
    let attrs = event.line.attrs.expect("attrs").to_string();
    assert!(!attrs.contains("s3cr3t"), "{attrs}");
}

/// Job log lines go through the log scrubber before they are stored.
#[tokio::test]
async fn append_logs_scrubs_secrets() {
    let f = Fixture::new().await;
    let job = f
        .job(scan("lib1", Priority::Normal), vec![probe("a")])
        .await;
    f.store
        .append_logs(
            &job.id,
            &[LogLine {
                message: "tmdb: GET /3/movie?api_key=s3cr3t failed".to_string(),
                attrs: Some(json!({"token": "s3cr3t", "url": "/video/s3cr3t/x.m3u8"})),
                ..LogLine::default()
            }],
            0,
        )
        .await
        .expect("logs");
    let row =
        f.db.query("SELECT message, attrs FROM job_logs WHERE job_id = ?")
            .bind(job.id.clone())
            .fetch_one(&f.db)
            .await
            .expect("log row");
    let message: String = row.get_index(0).expect("message");
    let attrs: String = row.get_index(1).expect("attrs");
    assert!(!message.contains("s3cr3t"), "{message}");
    assert!(!attrs.contains("s3cr3t"), "{attrs}");
    assert!(message.contains("api_key="), "{message}");
}

/// The jobs each batch on the bus named, in order, with nothing left over.
fn announced(
    rx: &mut tokio::sync::broadcast::Receiver<moss_platform::changes::Batch>,
) -> Vec<Vec<String>> {
    use moss_platform::changes::{Audience, Kind};
    let mut out = Vec::new();
    while let Ok(batch) = rx.try_recv() {
        out.push(
            batch
                .iter()
                .map(|c| {
                    assert_eq!((c.kind, &c.audience), (Kind::Job, &Audience::Admins));
                    c.id.clone()
                })
                .collect(),
        );
    }
    out
}

#[tokio::test]
async fn every_change_to_a_job_or_its_tasks_announces_the_job() {
    let f = Fixture::new().await;
    let mut rx = f.db.changes().subscribe();
    let job = f
        .job(
            scan("lib1", Priority::Normal),
            vec![probe("a"), probe("b"), probe("c")],
        )
        .await;
    let id = job.id.clone();
    let once = || vec![vec![id.clone()]];
    assert_eq!(announced(&mut rx), once(), "made");
    let pending = f.pending().await;
    let (a, b, c) = (
        pending["probe/a"].id.clone(),
        pending["probe/b"].id.clone(),
        pending["probe/c"].id.clone(),
    );

    f.claim(&a).await;
    assert_eq!(announced(&mut rx), once(), "a task claimed");
    f.store.succeed(&a).await.expect("succeed");
    assert_eq!(announced(&mut rx), once(), "a task done");
    f.claim(&b).await;
    announced(&mut rx);
    f.store
        .requeue(&b, &RequeueOptions::default())
        .await
        .expect("requeue");
    assert_eq!(announced(&mut rx), once(), "a task back in the queue");
    f.claim(&b).await;
    announced(&mut rx);
    let fail = FailSpec {
        error: "boom".to_string(),
        retry_at: f.now().add(HOUR),
    };
    f.store.fail(&b, &fail).await.expect("fail");
    assert_eq!(announced(&mut rx), once(), "a task failed");
    f.store.stop_retry(&b).await.expect("stop retry");
    assert_eq!(announced(&mut rx), once(), "a retry stopped");
    f.store
        .update_job(
            &id,
            &JobData {
                progress: RawJson::from_string(r#"{"done":1}"#.to_string()),
                ..JobData::default()
            },
        )
        .await
        .expect("progress");
    assert_eq!(announced(&mut rx), once(), "progress");
    f.store.pause_job(&id).await.expect("pause");
    assert_eq!(announced(&mut rx), once(), "paused");
    f.store.pause_job(&id).await.expect("pause again");
    assert_eq!(
        announced(&mut rx),
        Vec::<Vec<String>>::new(),
        "a no-op is silent"
    );
    f.store.resume_job(&id).await.expect("resume");
    assert_eq!(announced(&mut rx), once(), "resumed");
    assert!(f
        .store
        .promote_job(&id, Priority::Requested)
        .await
        .expect("promote"));
    assert_eq!(announced(&mut rx), once(), "promoted");
    f.store.cancel_task(&c).await.expect("cancel task");
    assert_eq!(announced(&mut rx), once(), "a task canceled");
    f.store
        .cancel_job(&id)
        .await
        .expect_err("the job ended with its last task");
    assert_eq!(
        announced(&mut rx),
        Vec::<Vec<String>>::new(),
        "a refused change is silent"
    );
    f.store.delete_job(&id).await.expect("delete");
    assert_eq!(announced(&mut rx), once(), "deleted");
}

#[tokio::test]
async fn a_canceled_job_and_a_pruned_job_are_announced() {
    let f = Fixture::new().await;
    let live = f
        .job(scan("live", Priority::Normal), vec![probe("a")])
        .await;
    let mut rx = f.db.changes().subscribe();
    f.store.cancel_job(&live.id).await.expect("cancel");
    assert_eq!(announced(&mut rx), vec![vec![live.id.clone()]]);
    f.advance(HOUR);
    f.store
        .prune(PrunePolicy {
            max_age: MINUTE,
            ..PrunePolicy::default()
        })
        .await
        .expect("prune");
    assert_eq!(announced(&mut rx), vec![vec![live.id.clone()]]);
}

#[tokio::test]
async fn a_standalone_task_announces_nothing() {
    let f = Fixture::new().await;
    let mut rx = f.db.changes().subscribe();
    f.store
        .enqueue_standalone(Priority::Normal, &[probe("solo")])
        .await
        .expect("enqueue");
    let id = f.pending().await["probe/solo"].id.clone();
    f.claim(&id).await;
    f.store.succeed(&id).await.expect("succeed");
    assert_eq!(announced(&mut rx), Vec::<Vec<String>>::new());
}
