//! A job's stored log: one page, or a stream that ends when the job does, with
//! Go's exact event framing and heartbeat. Port of
//! `internal/admin/jobsapi/logs.go`.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::Request;
use axum::response::Response;
use futures_util::Stream;
use http::{header, HeaderValue, StatusCode};
use serde::Serialize;

use crate::platform::api::{self, Failure};
use crate::platform::tasks::{self, LogLine};
use crate::timestamp::Timestamp;

use super::{internal, path_param, query_of, Handler};

/// The default page size of a stored log.
pub const DEFAULT_LOG_LIMIT: i64 = 100;
/// The largest page a stored log serves.
pub const MAX_LOG_LIMIT: i64 = 500;
/// How often a quiet stream writes a comment line.
pub const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(15);
/// How often a job log stream looks for newly stored lines.
pub const DEFAULT_POLL: Duration = Duration::from_millis(500);

/// One stored job log line.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LogJson {
    /// The job-local sequence number.
    pub seq: i64,
    /// When it was written.
    #[serde(rename = "time")]
    pub at: Timestamp,
    /// Its level.
    pub level: String,
    /// The message.
    pub message: String,
    /// Warn and error lines carry the task's id, kind, key and attempt.
    #[serde(skip_serializing_if = "Option::is_none", rename = "fields")]
    pub attrs: Option<serde_json::Value>,
}

/// Renders one stored line.
pub fn log_json(line: &LogLine) -> LogJson {
    LogJson {
        seq: line.seq,
        at: line.at,
        level: line.level.clone(),
        message: line.message.clone(),
        attrs: line.attrs.clone(),
    }
}

/// One live log line with where it came from.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LiveLogJson {
    /// The stored-line fields.
    #[serde(flatten)]
    pub line: LogJson,
    /// The job; omitted for a standalone task.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    /// The task; omitted when unknown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    /// The kind.
    pub kind: String,
    /// The dedup key.
    pub key: String,
}

/// Renders one live line.
pub fn live_json(event: &tasks::LogEvent) -> LiveLogJson {
    LiveLogJson {
        line: log_json(&event.line),
        job_id: event.job_id.clone(),
        task_id: event.task_id.clone(),
        kind: event.kind.clone(),
        key: event.key.clone(),
    }
}

/// The polled answer: lines after the requested seq, the seq to pass next, and
/// how many lines between were trimmed before they were read.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LogPage {
    /// The lines.
    pub items: Vec<LogJson>,
    /// The sequence to pass next.
    pub next: i64,
    /// Lines trimmed before they could be read.
    pub dropped: i64,
}

impl Handler {
    async fn page(&self, id: &str, after: i64, limit: i64) -> Result<LogPage, Failure> {
        let lines = self
            .scheduler()
            .store()
            .job_logs(id, after, limit)
            .await
            .map_err(internal)?;
        let mut page = LogPage {
            items: Vec::with_capacity(lines.len()),
            next: after,
            dropped: 0,
        };
        for (index, line) in lines.iter().enumerate() {
            if index == 0 && line.seq > after + 1 {
                page.dropped = line.seq - after - 1;
            }
            page.items.push(log_json(line));
            page.next = line.seq;
        }
        Ok(page)
    }

    /// Serves a job's stored log: one page, or with `Accept:
    /// text/event-stream` a stream that ends when the job does.
    pub(super) async fn logs(&self, request: Request) -> Response {
        api::finish(self.logs_inner(request).await)
    }

    async fn logs_inner(&self, request: Request) -> Result<Response, Failure> {
        // Parse the query ourselves so a malformed one is a 400.
        let mut after = 0i64;
        let mut limit = DEFAULT_LOG_LIMIT;
        let mut bad: Option<Failure> = None;
        match query_of(&request) {
            Err(failure) => bad = Some(failure),
            Ok(query) => match parse_after(query.get("after").unwrap_or("")) {
                Err(failure) => bad = Some(failure),
                Ok(value) => {
                    after = value;
                    match parse_log_limit(query.get("limit").unwrap_or("")) {
                        Ok(value) => limit = value,
                        Err(failure) => bad = Some(failure),
                    }
                }
            },
        }
        let job_id = path_param(&request, "id");
        let job = self.load_job_by_id(&job_id).await?;
        if let Some(failure) = bad {
            return Err(failure);
        }
        if !wants_stream(&request) {
            let page = self.page(&job.id, after, limit).await?;
            return Ok(api::write_json(StatusCode::OK, &page));
        }
        if let Some(raw) = request
            .headers()
            .get("last-event-id")
            .and_then(|v| v.to_str().ok())
        {
            if !raw.is_empty() {
                after = parse_after(raw).map_err(|_| {
                    Failure::Api(
                        api::Invalid::new(
                            "Last-Event-ID",
                            api::Expected::Integer,
                            api::Got::of_integer(raw),
                        )
                        .min(0)
                        .error(
                            api::ErrorCode::InvalidLastEventId,
                            "Last-Event-ID must be a non-negative integer",
                        ),
                    )
                })?;
            }
        }
        Ok(self.stream_logs(job.id.clone(), after).await)
    }

    async fn stream_logs(&self, id: String, after: i64) -> Response {
        let sched = std::sync::Arc::clone(self.scheduler());
        let heartbeat = self.heartbeat;
        let poll = self.poll;
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(16);
        tokio::spawn(async move {
            let mut after = after;
            let mut first = true;
            // Go's `time.NewTicker` first fires after one whole interval, so a
            // quiet stream writes no comment before then; `tokio::time::interval`
            // would fire immediately (the extra keepalive of parity #79).
            let mut beat =
                tokio::time::interval_at(tokio::time::Instant::now() + heartbeat, heartbeat);
            beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + poll, poll);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                // Read the state first: lines written before the job ended are
                // stored before it is terminal, so one drain after seeing it is
                // complete.
                let job = match sched.store().get_job(&id).await {
                    Ok(job) => job,
                    Err(_) => return, // pruned; nothing left to follow
                };
                let lines = match sched.store().job_logs(&id, after, 0).await {
                    Ok(lines) => lines,
                    Err(_) => return,
                };
                if first {
                    if let Some(line) = lines.first() {
                        if line.seq > after + 1 {
                            let mut bytes = Vec::new();
                            write_event(
                                &mut bytes,
                                "",
                                "dropped",
                                &serde_json::json!({"dropped": line.seq - after - 1}),
                            );
                            if tx.send(Ok(Bytes::from(bytes))).await.is_err() {
                                return;
                            }
                        }
                    }
                }
                first = false;
                for line in &lines {
                    let mut bytes = Vec::new();
                    write_event(&mut bytes, &line.seq.to_string(), "log", &log_json(line));
                    if tx.send(Ok(Bytes::from(bytes))).await.is_err() {
                        return;
                    }
                    after = line.seq;
                }
                if !job.state.active() {
                    let mut bytes = Vec::new();
                    write_event(
                        &mut bytes,
                        "",
                        "end",
                        &serde_json::json!({"state": job.state.as_str()}),
                    );
                    let _ = tx.send(Ok(Bytes::from(bytes))).await;
                    return;
                }
                tokio::select! {
                    _ = tick.tick() => {}
                    _ = beat.tick() => {
                        let mut bytes = Vec::new();
                        write_comment(&mut bytes, "keepalive");
                        if tx.send(Ok(Bytes::from(bytes))).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            let item = rx.recv().await?;
            Some((item, rx))
        });
        sse_response(stream)
    }
}

/// Whether the request accepts `text/event-stream`.
pub fn wants_stream(request: &Request) -> bool {
    let Some(accept) = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    for part in accept.split(',') {
        let media = part.split(';').next().unwrap_or("").trim();
        if media.eq_ignore_ascii_case("text/event-stream") {
            return true;
        }
    }
    false
}

/// Builds the SSE response over `stream`.
pub fn sse_response<S>(stream: S) -> Response
where
    S: Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
{
    let mut response = Response::new(axum::body::Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// Writes one server-sent event: Go's `id:` line (when there is one), then
/// `event:`, then `data:`, then a blank line.
pub fn write_event(body: &mut Vec<u8>, id: &str, event: &str, data: &impl Serialize) {
    if !id.is_empty() {
        body.extend_from_slice(b"id: ");
        body.extend_from_slice(id.as_bytes());
        body.push(b'\n');
    }
    body.extend_from_slice(b"event: ");
    body.extend_from_slice(event.as_bytes());
    body.extend_from_slice(b"\ndata: ");
    match serde_json::to_vec(data) {
        Ok(json) => body.extend_from_slice(&json),
        Err(_) => body.extend_from_slice(b"null"),
    }
    body.extend_from_slice(b"\n\n");
}

/// Writes one SSE comment line, Go's `": <text>\n\n"`.
pub fn write_comment(body: &mut Vec<u8>, text: &str) {
    body.extend_from_slice(b": ");
    body.extend_from_slice(text.as_bytes());
    body.extend_from_slice(b"\n\n");
}

fn parse_after(raw: &str) -> Result<i64, Failure> {
    if raw.is_empty() {
        return Ok(0);
    }
    match raw.parse::<i64>() {
        Ok(n) if n >= 0 => Ok(n),
        _ => Err(
            api::Invalid::new("after", api::Expected::Integer, api::Got::of_integer(raw))
                .min(0)
                .error(
                    api::ErrorCode::InvalidAfter,
                    "after must be a non-negative integer",
                )
                .into(),
        ),
    }
}

fn parse_log_limit(raw: &str) -> Result<i64, Failure> {
    if raw.is_empty() {
        return Ok(DEFAULT_LOG_LIMIT);
    }
    match raw.parse::<i64>() {
        Ok(n) if (1..=MAX_LOG_LIMIT).contains(&n) => Ok(n),
        _ => Err(
            api::Invalid::new("limit", api::Expected::Integer, api::Got::of_integer(raw))
                .range(1, MAX_LOG_LIMIT)
                .error(
                    api::ErrorCode::InvalidLimit,
                    format!("limit must be between 1 and {MAX_LOG_LIMIT}"),
                )
                .into(),
        ),
    }
}
