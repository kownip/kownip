//! Issues: errors a user sent to the admin. The server builds and keeps a
//! scrubbed snapshot of the troubleshooting report, so an issue outlives the
//! stored log. Any signed-in user may send one for their own request; an
//! admin may send one for any request. Admins read, resolve and delete them.

pub mod http;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::admin::diagnostics::{report, Diagnostics, Section, Target};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid};
use crate::platform::db::{Db, Row};
use crate::platform::identity::User;
use crate::platform::logs::read;
use crate::timestamp::{Timestamp, DAY, HOUR};

/// The longest note.
pub const MAX_NOTE_CHARS: usize = 1000;
/// The largest stored report.
pub const MAX_REPORT_BYTES: usize = 256 * 1024;
/// The most issues kept. Over it the oldest resolved ones go; when none is
/// resolved, new ones are refused.
pub const MAX_ISSUES: i64 = 500;
/// Sends per user per [`RATE_WINDOW_MS`].
pub const RATE_LIMIT: usize = 10;
/// The rate limit window.
pub const RATE_WINDOW_MS: i64 = HOUR.0 / 1_000_000;
/// How long a resolved issue is kept.
pub const RESOLVED_MAX_AGE_MS: i64 = 30 * DAY.0 / 1_000_000;
/// The longest value of a `client` field.
const MAX_CLIENT_CHARS: usize = 300;
/// The longest request id.
const MAX_ID: usize = 128;

/// An issue's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Not looked at yet, or reopened.
    Open,
    /// Done.
    Resolved,
}

impl Status {
    /// The stored and wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Resolved => "resolved",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Status> {
        match text {
            "open" => Some(Status::Open),
            "resolved" => Some(Status::Resolved),
            _ => None,
        }
    }
}

/// What the browser says about itself. Shown only; never trusted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    /// The kow build.
    #[serde(default)]
    pub build: Option<String>,
    /// The kow route the error happened on.
    #[serde(default)]
    pub route: Option<String>,
    /// The browser's user agent.
    #[serde(default)]
    pub user_agent: Option<String>,
    /// The error message kow showed.
    #[serde(default)]
    pub message: Option<String>,
}

/// The body of `POST /api/v1/issues`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendBody {
    /// The request that failed: the `X-Request-Id` moss sent.
    pub request_id: String,
    /// What the user wants to add.
    #[serde(default)]
    pub note: Option<String>,
    /// What the browser says about itself.
    #[serde(default)]
    pub client: Option<Client>,
}

/// One stored issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// The id; ids sort by creation time.
    pub id: String,
    /// When it was sent.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
    /// The user who sent it; `None` once that user is deleted.
    pub reporter_id: Option<String>,
    /// The name of that user when they sent it.
    pub reporter_name: String,
    /// The request that failed.
    pub request_id: Option<String>,
    /// The job the request started, if any.
    pub job_id: Option<String>,
    /// The error code of the request, or `unknown`.
    pub code: String,
    /// Open or resolved.
    pub status: Status,
    /// A short title the server made.
    pub title: String,
    /// The user's note.
    pub note: String,
    /// The report snapshot, scrubbed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub report: String,
    /// When it was resolved.
    pub resolved_at: Option<Timestamp>,
    /// Who resolved it.
    pub resolved_by: Option<String>,
}

/// The result of a send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sent {
    /// The issue id.
    pub id: String,
    /// Whether an open issue for the same request was updated instead.
    pub updated: bool,
}

/// The issues table.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

const COLUMNS: &str = "id, created_at, updated_at, reporter_id, reporter_name, request_id, \
                       job_id, code, status, title, note, report, resolved_at, resolved_by";
const LIST_COLUMNS: &str = "id, created_at, updated_at, reporter_id, reporter_name, request_id, \
                            job_id, code, status, title, note, '' AS report, resolved_at, resolved_by";

impl Store {
    /// A store over the main database.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    fn issue(row: &Row) -> Result<Issue, Failure> {
        let get_text = |i: usize| row.get_index::<String>(i).map_err(db_failure);
        let get_opt = |i: usize| row.get_index::<Option<String>>(i).map_err(db_failure);
        let get_time = |i: usize| row.get_index::<i64>(i).map(Timestamp).map_err(db_failure);
        Ok(Issue {
            id: get_text(0)?,
            created_at: get_time(1)?,
            updated_at: get_time(2)?,
            reporter_id: get_opt(3)?,
            reporter_name: get_text(4)?,
            request_id: get_opt(5)?,
            job_id: get_opt(6)?,
            code: get_text(7)?,
            status: Status::parse(&get_text(8)?).unwrap_or(Status::Open),
            title: get_text(9)?,
            note: get_text(10)?,
            report: get_text(11)?,
            resolved_at: row
                .get_index::<Option<i64>>(12)
                .map_err(db_failure)?
                .map(Timestamp),
            resolved_by: get_opt(13)?,
        })
    }

    /// One issue with its report.
    pub async fn get(&self, id: &str) -> Result<Option<Issue>, Failure> {
        let row = self
            .db
            .query(&format!("SELECT {COLUMNS} FROM issues WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.db)
            .await
            .map_err(db_failure)?;
        row.as_ref().map(Store::issue).transpose()
    }

    /// One page, newest first, without the reports. `status` `None` lists all.
    pub async fn list(
        &self,
        status: Option<Status>,
        before: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Issue>, Failure> {
        let mut sql = format!("SELECT {LIST_COLUMNS} FROM issues WHERE 1 = 1");
        if status.is_some() {
            sql.push_str(" AND status = ?");
        }
        if before.is_some() {
            sql.push_str(" AND id < ?");
        }
        sql.push_str(" ORDER BY id DESC LIMIT ?");
        let mut query = self.db.query(&sql);
        if let Some(status) = status {
            query = query.bind(status.as_str());
        }
        if let Some(before) = before {
            query = query.bind(before);
        }
        let rows = query
            .bind(limit)
            .fetch_all(&self.db)
            .await
            .map_err(db_failure)?;
        rows.iter().map(Store::issue).collect()
    }

    /// How many issues have `status`, or all with `None`.
    pub async fn count(&self, status: Option<Status>) -> Result<i64, Failure> {
        let row = match status {
            Some(status) => {
                self.db
                    .query("SELECT COUNT(*) FROM issues WHERE status = ?")
                    .bind(status.as_str())
                    .fetch_one(&self.db)
                    .await
            }
            None => {
                self.db
                    .query("SELECT COUNT(*) FROM issues")
                    .fetch_one(&self.db)
                    .await
            }
        }
        .map_err(db_failure)?;
        row.get_index::<i64>(0).map_err(db_failure)
    }

    /// The open issue `reporter` sent for `request_id`, if any.
    async fn open_for(&self, reporter: &str, request_id: &str) -> Result<Option<Issue>, Failure> {
        let row = self
            .db
            .query(&format!(
                "SELECT {COLUMNS} FROM issues WHERE reporter_id = ? AND request_id = ? \
                 AND status = 'open' ORDER BY id DESC LIMIT 1"
            ))
            .bind(reporter)
            .bind(request_id)
            .fetch_optional(&self.db)
            .await
            .map_err(db_failure)?;
        row.as_ref().map(Store::issue).transpose()
    }

    async fn insert(&self, issue: &Issue) -> Result<(), Failure> {
        self.db
            .query(&format!(
                "INSERT INTO issues ({COLUMNS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
            ))
            .bind(issue.id.as_str())
            .bind(issue.created_at.0)
            .bind(issue.updated_at.0)
            .bind(issue.reporter_id.clone())
            .bind(issue.reporter_name.as_str())
            .bind(issue.request_id.clone())
            .bind(issue.job_id.clone())
            .bind(issue.code.as_str())
            .bind(issue.status.as_str())
            .bind(issue.title.as_str())
            .bind(issue.note.as_str())
            .bind(issue.report.as_str())
            .bind(issue.resolved_at.map(|t| t.0))
            .bind(issue.resolved_by.clone())
            .execute(&self.db)
            .await
            .map_err(db_failure)?;
        Ok(())
    }

    async fn update_report(
        &self,
        id: &str,
        note: &str,
        report: &str,
        job_id: Option<&str>,
        now: Timestamp,
    ) -> Result<(), Failure> {
        self.db
            .query(
                "UPDATE issues SET note = ?, report = ?, job_id = ?, updated_at = ? WHERE id = ?",
            )
            .bind(note)
            .bind(report)
            .bind(job_id.map(str::to_string))
            .bind(now.0)
            .bind(id)
            .execute(&self.db)
            .await
            .map_err(db_failure)?;
        Ok(())
    }

    /// Sets the status. Returns false when there is no such issue.
    pub async fn set_status(
        &self,
        id: &str,
        status: Status,
        by: &str,
        now: Timestamp,
    ) -> Result<bool, Failure> {
        let (resolved_at, resolved_by) = match status {
            Status::Resolved => (Some(now.0), Some(by.to_string())),
            Status::Open => (None, None),
        };
        let n = self
            .db
            .query(
                "UPDATE issues SET status = ?, resolved_at = ?, resolved_by = ?, updated_at = ? \
                 WHERE id = ?",
            )
            .bind(status.as_str())
            .bind(resolved_at)
            .bind(resolved_by)
            .bind(now.0)
            .bind(id)
            .execute(&self.db)
            .await
            .map_err(db_failure)?;
        Ok(n > 0)
    }

    /// Deletes one issue. Returns false when there is no such issue.
    pub async fn delete(&self, id: &str) -> Result<bool, Failure> {
        let n = self
            .db
            .query("DELETE FROM issues WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await
            .map_err(db_failure)?;
        Ok(n > 0)
    }

    /// Deletes the `n` oldest resolved issues.
    async fn delete_oldest_resolved(&self, n: i64) -> Result<u64, Failure> {
        self.db
            .query(
                "DELETE FROM issues WHERE id IN (SELECT id FROM issues WHERE status = 'resolved' \
                 ORDER BY id LIMIT ?)",
            )
            .bind(n)
            .execute(&self.db)
            .await
            .map_err(db_failure)
    }

    /// Deletes issues resolved before `before`. The hourly maintenance runs
    /// it with [`RESOLVED_MAX_AGE_MS`].
    pub async fn purge_resolved(&self, before: Timestamp) -> Result<u64, Failure> {
        self.db
            .query("DELETE FROM issues WHERE status = 'resolved' AND resolved_at < ?")
            .bind(before.0)
            .execute(&self.db)
            .await
            .map_err(db_failure)
    }
}

fn db_failure(error: impl std::fmt::Display) -> Failure {
    Failure::internal(api::Error::new(
        ErrorCode::Internal,
        format!("issues: {error}"),
    ))
}

/// Sends and reads issues.
pub struct Service {
    store: Store,
    diagnostics: Arc<Diagnostics>,
    /// Send times per user, for the rate limit.
    sends: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl Service {
    /// A service over the store and the report builder.
    pub fn new(store: Store, diagnostics: Arc<Diagnostics>) -> Service {
        Service {
            store,
            diagnostics,
            sends: Mutex::new(HashMap::new()),
        }
    }

    /// The store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Counts a send for `user`, or answers how many seconds to wait.
    fn take_send(&self, user: &str, now_ms: i64) -> Result<(), i64> {
        let mut sends = self.sends.lock().unwrap_or_else(|e| e.into_inner());
        let times = sends.entry(user.to_string()).or_default();
        while times.front().is_some_and(|t| *t <= now_ms - RATE_WINDOW_MS) {
            times.pop_front();
        }
        if times.len() >= RATE_LIMIT {
            let oldest = times.front().copied().unwrap_or(now_ms);
            let wait_ms = oldest + RATE_WINDOW_MS - now_ms;
            return Err((wait_ms + 999).max(1000) / 1000);
        }
        times.push_back(now_ms);
        Ok(())
    }

    /// Sends an issue for `body.request_id` as `user`.
    pub async fn send(&self, user: &User, body: SendBody) -> Result<Sent, Failure> {
        let request_id = body.request_id.trim().to_string();
        let plain = request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
        if request_id.is_empty() {
            return Err(Invalid::new("request_id", Expected::String, Got::Missing)
                .error(ErrorCode::InvalidId, "request_id is required")
                .into());
        }
        if request_id.len() > MAX_ID || !plain {
            return Err(Invalid::new("request_id", Expected::String, Got::Invalid)
                .max(MAX_ID)
                .error(ErrorCode::InvalidId, "request_id is not a valid id")
                .into());
        }
        let note = body.note.unwrap_or_default().trim().to_string();
        if note.chars().count() > MAX_NOTE_CHARS {
            return Err(Invalid::new("note", Expected::String, Got::TooLong)
                .max(MAX_NOTE_CHARS)
                .error(ErrorCode::InvalidNote, "note is too long")
                .into());
        }
        let client = body.client.unwrap_or_default();
        for (field, value) in [
            ("client.build", &client.build),
            ("client.route", &client.route),
            ("client.user_agent", &client.user_agent),
            ("client.message", &client.message),
        ] {
            if value
                .as_deref()
                .is_some_and(|v| v.chars().count() > MAX_CLIENT_CHARS)
            {
                return Err(Invalid::new(field, Expected::String, Got::TooLong)
                    .max(MAX_CLIENT_CHARS)
                    .error(ErrorCode::InvalidClient, format!("{field} is too long"))
                    .into());
            }
        }

        let now = Timestamp::now();
        if let Err(wait) = self.take_send(&user.id, now.0) {
            return Err(api::error(
                ErrorCode::RateLimited,
                "too many issues sent; wait before sending another",
            )
            .with_retry_after(wait)
            .into());
        }

        self.check_owner(user, &request_id).await?;

        let rows = self
            .diagnostics
            .query(read::Filter {
                request_id: Some(request_id.clone()),
                oldest_first: true,
                limit: report::MAX_ROWS,
                ..read::Filter::default()
            })
            .await?;
        let line = report::request_line(&rows);
        let code = line
            .as_ref()
            .and_then(|l| l.code.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let title = title_of(line.as_ref(), &code, client.message.as_deref());

        let existing = self.store.open_for(&user.id, &request_id).await?;
        let note = match &existing {
            Some(issue) if !issue.note.is_empty() && !note.is_empty() => {
                format!("{}\n\n{}", issue.note, note)
            }
            Some(issue) if note.is_empty() => issue.note.clone(),
            _ => note,
        };
        let note: String = note.chars().take(MAX_NOTE_CHARS * 4).collect();

        let mut built = self
            .diagnostics
            .report(&Target {
                request_id: Some(request_id.clone()),
                job_id: None,
            })
            .await?;
        built
            .sections
            .insert(0, sender_section(user, &note, &client, now));
        let text = built.text_within(MAX_REPORT_BYTES);

        if let Some(issue) = existing {
            self.store
                .update_report(&issue.id, &note, &text, built.job_id.as_deref(), now)
                .await?;
            return Ok(Sent {
                id: issue.id,
                updated: true,
            });
        }

        // Make room: drop the oldest resolved issues, or refuse.
        let total = self.store.count(None).await?;
        if total >= MAX_ISSUES {
            self.store
                .delete_oldest_resolved(total - MAX_ISSUES + 1)
                .await?;
            if self.store.count(None).await? >= MAX_ISSUES {
                return Err(api::error(
                    ErrorCode::IssuesFull,
                    "the issue list is full; an admin must resolve or delete issues first",
                )
                .into());
            }
        }

        let issue = Issue {
            id: api::requestid::new_id(),
            created_at: now,
            updated_at: now,
            reporter_id: Some(user.id.clone()),
            reporter_name: display_name(user),
            request_id: Some(request_id),
            job_id: built.job_id.clone(),
            code,
            status: Status::Open,
            title,
            note,
            report: text,
            resolved_at: None,
            resolved_by: None,
        };
        self.store.insert(&issue).await?;
        Ok(Sent {
            id: issue.id,
            updated: false,
        })
    }

    /// A user may send an issue only for their own request; an admin for any.
    /// The rows may still be in the writer's queue, so a miss flushes once.
    async fn check_owner(&self, user: &User, request_id: &str) -> Result<(), Failure> {
        if user.is_admin {
            return Ok(());
        }
        let mut owner = self.diagnostics.request_user(request_id).await?;
        if owner.is_none() {
            let _ = tokio::task::spawn_blocking(crate::platform::logs::flush).await;
            owner = self.diagnostics.request_user(request_id).await?;
        }
        match owner {
            Some(Some(id)) if id == user.id => Ok(()),
            _ => Err(api::not_found("request", request_id, "request not found").into()),
        }
    }
}

fn display_name(user: &User) -> String {
    if user.display_name.is_empty() {
        user.username.clone()
    } else {
        user.display_name.clone()
    }
}

/// `internal on GET /api/v1/items/42`, or the message kow showed, or a
/// fallback.
fn title_of(line: Option<&report::RequestLine>, code: &str, message: Option<&str>) -> String {
    let title = match (line, message) {
        (Some(line), _) => format!("{code} on {} {}", line.method, line.path),
        (None, Some(message)) if !message.trim().is_empty() => {
            format!("{code}: {}", message.trim())
        }
        _ => format!("{code}: error report"),
    };
    let clean = report::clean(&title, None);
    let mut out = String::new();
    crate::platform::logs::escape_into(&mut out, &clean);
    out.chars().take(200).collect()
}

/// The first section of an issue's report: who sent it, their note and what
/// the browser said.
fn sender_section(user: &User, note: &str, client: &Client, now: Timestamp) -> Section {
    use std::fmt::Write as _;
    let mut body = String::new();
    let _ = writeln!(
        body,
        "user: {} ({}){}",
        display_name(user),
        user.id,
        if user.is_admin { ", admin" } else { "" }
    );
    let _ = writeln!(body, "sent: {}", now.rfc3339());
    for (key, value) in [
        ("kow build", &client.build),
        ("route", &client.route),
        ("browser", &client.user_agent),
        ("message shown", &client.message),
    ] {
        if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
            let _ = write!(body, "{key}: ");
            crate::platform::logs::escape_into(&mut body, value);
            body.push('\n');
        }
    }
    if !note.is_empty() {
        body.push_str("note:\n");
        body.push_str(note);
        body.push('\n');
    }
    Section {
        id: "sender",
        title: "Sent by",
        body: report::clean(&body, None),
        note: None,
    }
}
