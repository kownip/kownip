//! The Go tests of `internal/platform/tasks`: the store contract (one module
//! per Go test file would be more structure than the assertions need, so the
//! store's tests live here) plus the lanes.

use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::tasks::*;
use moss_platform::db::{dbtest, Db};
use moss_platform::timestamp::Timestamp;

/// A store on a fresh database, with an injectable clock, as Go's `newFixture`.
struct Fixture {
    db: Db,
    store: Arc<Store>,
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

            _guard: guard,
        }
    }

    async fn job(&self, nj: NewJob, seed: Vec<NewTask>) -> Job {
        let (job, _, conflict) = self.store.insert_job(&nj, &seed).await.expect("insert job");
        assert!(conflict.is_none(), "insert job conflicted");
        job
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

// --- the log batch writer and the enqueue races (port of
// `store_logs_batch_cancel_test.go` and `store_enqueue_race_test.go`) --------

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

// --- the kinds of work and the finished tasks of the queue view -----------

/// A lane with a size and no row in [`LANE_WORK`] would have no name on the
/// Activity page.
#[test]
fn every_sized_lane_has_a_kind_of_work() {
    for lane in LaneSizes::default().resolve(8).into_keys() {
        assert!(
            lane == LANE_WORKERS || Work::of_lane(&lane).is_some(),
            "{lane}: add it to LANE_WORK"
        );
    }
    let names: std::collections::BTreeSet<&str> = Work::ALL.iter().map(|w| w.name()).collect();
    assert_eq!(names.len(), Work::ALL.len(), "two kinds share a name");
}

#[test]
fn a_task_belongs_to_the_kind_of_its_most_specific_lane() {
    let of =
        |lanes: &[&str]| Work::of_lanes(&lanes.iter().map(|l| l.to_string()).collect::<Vec<_>>());
    assert_eq!(of(&[LANE_WORKERS, LANE_DISK]), Work::Files);
    assert_eq!(of(&[LANE_WORKERS, LANE_DISK, LANE_SEGMENTS]), Work::Intros);
    assert_eq!(of(&[LANE_WORKERS, LANE_TMDB_DETAILS]), Work::Details);
    assert_eq!(of(&["kind:tasks.prune"]), Work::Other);
}

#[tokio::test]
async fn finished_tasks_are_counted_by_hour_and_job_kind() {
    const HOUR: i64 = 3_600_000;
    let f = Fixture::new().await;
    let now = f.store.now().0;
    let hour = now - now % HOUR;
    let ended =
        |key: &str, kind: &str, created: i64, finished: Option<i64>, done: i64, failed: i64| {
            let (db, key, kind) = (f.db.clone(), key.to_string(), kind.to_string());
            async move {
                db.query(
                    "INSERT INTO jobs (id, kind, key, priority, state, tasks_total, tasks_done, \
                 tasks_failed, created_at, finished_at) VALUES (?, ?, ?, 2, ?, ?, ?, ?, ?, ?)",
                )
                .bind(key.as_str())
                .bind(kind.as_str())
                .bind(key.as_str())
                .bind(if finished.is_some() {
                    "completed"
                } else {
                    "running"
                })
                .bind(done + failed)
                .bind(done)
                .bind(failed)
                .bind(created)
                .bind(finished)
                .execute(&db)
                .await
                .expect("insert job");
            }
        };
    ended("a", "scan", hour, Some(now), 10, 1).await;
    ended("b", "scan", hour - 5 * HOUR, Some(hour), 5, 0).await;
    ended("c", "metadata", hour - HOUR, Some(hour - 1), 3, 0).await;
    // The first hour of the 24 counts whole, the hour before it does not.
    ended("d", "scan", hour - 24 * HOUR, Some(hour - 23 * HOUR), 7, 2).await;
    ended(
        "e",
        "scan",
        hour - 24 * HOUR,
        Some(hour - 23 * HOUR - 1),
        90,
        0,
    )
    .await;
    // A job that still runs has no hour.
    ended("f", "scan", hour, None, 40, 0).await;

    let got = f.store.finished_tasks(24).await.expect("finished tasks");
    let row = |at: i64, kind: &str, done: i64, failed: i64| FinishedTasks {
        hour: Timestamp(at),
        job_kind: kind.to_string(),
        done,
        failed,
    };
    assert_eq!(
        got,
        [
            row(hour - 23 * HOUR, "scan", 7, 2),
            row(hour - HOUR, "metadata", 3, 0),
            row(hour, "scan", 15, 1),
        ]
    );
}
