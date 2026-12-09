//! Jobs, tasks, the queue, schedules and the search index job.

use serde_json::{json, Value};

use super::world::World;
use super::{delete, get, post, Report};
use crate::platform::tasks::{LogEvent, LogLine, NewJob, NewTask, Priority};
use crate::timestamp::Timestamp;

/// The JSON of the first event in `answer`.
fn event(answer: &super::Answer) -> Value {
    let text = String::from_utf8_lossy(&answer.bytes);
    let data = text.lines().find_map(|line| line.strip_prefix("data: "));
    serde_json::from_str(data.unwrap_or_else(|| panic!("no event in {text}"))).expect("event")
}

async fn held(w: &World, key: &str, priority: Priority) -> String {
    let (job, _, _) =
        w.g.env
            .app
            .tasks
            .store()
            .insert_job(
                &NewJob {
                    kind: "scan".to_string(),
                    key: key.to_string(),
                    priority,
                    subject: Some(format!("held {key}")),
                    created_by: "gate".to_string(),
                    ..NewJob::default()
                },
                &[NewTask {
                    kind: "test.hold".to_string(),
                    key: key.to_string(),
                    payload: Some(json!({})),
                    ..NewTask::default()
                }],
            )
            .await
            .expect("insert job");
    job.id
}

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let paused = held(&w, "paused", Priority::Normal).await;
    let canceled = held(&w, "canceled", Priority::Background).await;
    let queued = held(&w, "queued", Priority::Idle).await;
    g.send(post("/api/v1/jobs/{id}/pause").p("id", &paused), 202)
        .await;
    g.send(post("/api/v1/jobs/{id}/pause").p("id", &paused), 409)
        .await;
    g.send(post("/api/v1/jobs/{id}/resume").p("id", &paused), 202)
        .await;
    g.send(post("/api/v1/jobs/{id}/resume").p("id", &paused), 409)
        .await;
    g.send(post("/api/v1/jobs/{id}/pause").p("id", &paused), 202)
        .await;
    g.send(post("/api/v1/jobs/{id}/cancel").p("id", &canceled), 202)
        .await;
    g.send(post("/api/v1/jobs/{id}/cancel").p("id", &canceled), 409)
        .await;
    g.send(
        post("/api/v1/jobs/{id}/promote")
            .p("id", &queued)
            .json(json!({"priority": "normal"})),
        200,
    )
    .await;
    g.send(
        post("/api/v1/jobs/{id}/promote")
            .p("id", &queued)
            .json(json!({"priority": "sideways"})),
        400,
    )
    .await;
    g.send(post("/api/v1/jobs/{id}/promote").p("id", &canceled), 409)
        .await;

    for state in [
        "",
        "state=queued",
        "state=paused",
        "state=canceled",
        "state=completed",
    ] {
        g.send(get("/api/v1/jobs").q(state), 200).await;
    }
    g.send(get("/api/v1/jobs").q("state=nonsense"), 400).await;
    g.send(get("/api/v1/jobs/{id}").p("id", &paused), 200).await;
    // A library with a job is left alone.
    let preview = post("/api/v1/admin/libraries/{id}/rename-preview").p("id", &w.spare);
    let plan = g.send(preview, 200).await.s("plan_id");
    let scan = held(&w, &w.spare, Priority::Idle).await;
    g.send(post("/api/v1/jobs/{id}/pause").p("id", &scan), 202)
        .await;
    g.send(delete("/api/v1/libraries/{id}").p("id", &w.spare), 409)
        .await;
    g.send(
        post("/api/v1/admin/libraries/{id}/rename")
            .p("id", &w.spare)
            .json(json!({"plan_id": plan})),
        409,
    )
    .await;
    let tasks = g
        .send(
            get("/api/v1/jobs/{id}/tasks")
                .p("id", &paused)
                .q("state=pending"),
            200,
        )
        .await;
    let task = tasks.json["items"][0]["id"]
        .as_str()
        .expect("a task")
        .to_string();
    g.send(
        get("/api/v1/jobs/{id}/tasks").p("id", &paused).q("limit=0"),
        400,
    )
    .await;
    g.send(get("/api/v1/tasks/{id}").p("id", &task), 200).await;
    let retry = post("/api/v1/tasks/{id}/retry").p("id", &task);
    g.send(retry.clone(), 409).await;
    let db = &g.env.app.db;
    db.query("UPDATE tasks SET state = 'failed' WHERE id = ?")
        .bind(task.clone())
        .execute(db)
        .await
        .expect("a failed task");
    g.send(retry, 202).await;
    g.send(
        get("/api/v1/jobs/{id}/logs")
            .p("id", &paused)
            .q("limit=10&after=0"),
        200,
    )
    .await;
    g.send(
        get("/api/v1/jobs/{id}/logs").p("id", &paused).q("limit=0"),
        400,
    )
    .await;
    // The scan of the world is over, so its stream ends by itself.
    let jobs = g.send(get("/api/v1/jobs").q("state=completed"), 200).await;
    let done = jobs.json["items"][0]["id"]
        .as_str()
        .expect("a finished job")
        .to_string();
    g.send(get("/api/v1/jobs/{id}/logs").p("id", &done), 200)
        .await;
    g.send(
        get("/api/v1/jobs/{id}/logs")
            .p("id", &done)
            .header("accept", "text/event-stream"),
        200,
    )
    .await;
    g.send(get("/api/v1/admin/queue"), 200).await;
    let line = LogEvent {
        line: LogLine {
            seq: 0,
            at: Timestamp::now(),
            level: "info".into(),
            message: "walking".into(),
            attrs: None,
        },
        job_id: paused.clone(),
        task_id: task.clone(),
        kind: "scan.walk".into(),
        key: "films".into(),
    };
    g.env.app.tasks.publish_for_test(line, false).await;
    let live = g
        .send_stream(get("/api/v1/admin/queue/logs/stream").q("level=info"), 200)
        .await;
    g.check_schema("a live log line", "LiveLogEntry", &event(&live));
    g.send(get("/api/v1/admin/queue/logs/stream").q("level=loud"), 400)
        .await;
    g.send(get("/api/v1/admin/schedules"), 200).await;
    for schedule in ["0 3 * * *", "manual"] {
        g.send(
            post("/api/v1/admin/schedules/check")
                .json(json!({"schedule": schedule, "allow_manual": true})),
            200,
        )
        .await;
    }
    g.send(
        post("/api/v1/admin/schedules/check").json(json!({"schedule": "never ever"})),
        400,
    )
    .await;
    g.send(post("/api/v1/admin/search/reindex"), 202).await;
    w.g.report()
}
