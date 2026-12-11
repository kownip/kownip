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
