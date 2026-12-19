//! Reads the stored log for the admin API and the report. Each call opens its
//! own read-only connection: the writer thread owns the only writer, and WAL
//! lets readers run beside it. These calls block; run them off the runtime.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use rusqlite::{params_from_iter, Connection, OpenFlags, OptionalExtension as _};

/// The largest page one query returns.
pub const MAX_LIMIT: i64 = 500;

/// What to read. Empty fields match every row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Rows at this level number or above (0 trace to 4 error).
    pub min_level: Option<u8>,
    /// Rows with exactly this priority.
    pub priority: Option<u8>,
    /// Rows at or after this time, epoch ms.
    pub from_ms: Option<i64>,
    /// Rows before this time, epoch ms.
    pub to_ms: Option<i64>,
    /// Rows of this request.
    pub request_id: Option<String>,
    /// Rows of this job.
    pub job_id: Option<String>,
    /// Rows of this task.
    pub task_id: Option<String>,
    /// Rows whose message or fields hold this text. Callers must also set a
    /// time window: the search scans rows.
    pub text: Option<String>,
    /// Rows with an id below this one (the cursor, newest first).
    pub before_id: Option<i64>,
    /// Rows to skip in the sorted list (a page by its number).
    pub offset: i64,
    /// Oldest first instead of newest first (the report reads in order).
    pub oldest_first: bool,
    /// The page size, at most [`MAX_LIMIT`].
    pub limit: i64,
}

/// One stored row as read back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredRow {
    /// The row id; the cursor.
    pub id: i64,
    /// Epoch ms.
    pub at: i64,
    /// 0 trace to 4 error.
    pub level: u8,
    /// 0 low, 1 normal, 2 high.
    pub priority: u8,
    /// The `tracing` target.
    pub target: String,
    /// The message.
    pub message: String,
    /// The other fields as a JSON object.
    pub fields: Option<serde_json::Value>,
    /// The server-made request id.
    pub request_id: Option<String>,
    /// The client's `X-Request-Id`.
    pub client_request_id: Option<String>,
    /// The signed-in user.
    pub user_id: Option<String>,
    /// The job.
    pub job_id: Option<String>,
    /// The task.
    pub task_id: Option<String>,
}

fn open(path: &Path) -> rusqlite::Result<Option<Connection>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // A file the writer has not set up yet has no table.
    let ready: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'logs'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(ready.map(|_| conn))
}

/// One page of rows, and how many rows the filter matches in all.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    /// The rows of the page.
    pub rows: Vec<StoredRow>,
    /// Every row the filter matches, whatever the cursor, offset and limit.
    pub total: i64,
}

/// The rows `filter` selects. A missing file or table reads as no rows.
pub fn query(path: &Path, filter: &Filter) -> rusqlite::Result<Vec<StoredRow>> {
    match open(path)? {
        Some(conn) => select(&conn, filter),
        None => Ok(Vec::new()),
    }
}

/// The rows `filter` selects with the count of all it matches, both read from
/// one snapshot. A missing file or table reads as no rows.
pub fn page(path: &Path, filter: &Filter) -> rusqlite::Result<Page> {
    let Some(mut conn) = open(path)? else {
        return Ok(Page::default());
    };
    let snapshot = conn.transaction()?;
    let (conditions, args) = conditions(&Filter {
        before_id: None,
        ..filter.clone()
    });
    let total = snapshot.query_row(
        &format!("SELECT COUNT(*) FROM logs{conditions}"),
        params_from_iter(args),
        |row| row.get(0),
    )?;
    Ok(Page {
        rows: select(&snapshot, filter)?,
        total,
    })
}

/// The `WHERE` of `filter` (empty when it matches every row) and its values.
fn conditions(filter: &Filter) -> (String, Vec<rusqlite::types::Value>) {
    let mut clauses: Vec<&str> = Vec::new();
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    use rusqlite::types::Value as V;
    if let Some(level) = filter.min_level {
        clauses.push("level >= ?");
        args.push(V::Integer(level.into()));
    }
    if let Some(priority) = filter.priority {
        clauses.push("priority = ?");
        args.push(V::Integer(priority.into()));
    }
    if let Some(from) = filter.from_ms {
        clauses.push("at >= ?");
        args.push(V::Integer(from));
    }
    if let Some(to) = filter.to_ms {
        clauses.push("at < ?");
        args.push(V::Integer(to));
    }
    if let Some(id) = &filter.request_id {
        clauses.push("request_id = ?");
        args.push(V::Text(id.clone()));
    }
    if let Some(id) = &filter.job_id {
        clauses.push("job_id = ?");
        args.push(V::Text(id.clone()));
    }
    if let Some(id) = &filter.task_id {
        clauses.push("task_id = ?");
        args.push(V::Text(id.clone()));
    }
    if let Some(text) = &filter.text {
        clauses.push("(message LIKE ? ESCAPE '\\' OR fields LIKE ? ESCAPE '\\')");
        let pattern = format!("%{}%", like_escape(text));
        args.push(V::Text(pattern.clone()));
        args.push(V::Text(pattern));
    }
    if let Some(before) = filter.before_id {
        clauses.push("id < ?");
        args.push(V::Integer(before));
    }
    let sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    (sql, args)
}

fn select(conn: &Connection, filter: &Filter) -> rusqlite::Result<Vec<StoredRow>> {
    use rusqlite::types::Value as V;
    let (conditions, mut args) = conditions(filter);
    let mut sql = format!(
        "SELECT id, at, level, priority, target, message, fields, request_id, \
         client_request_id, user_id, job_id, task_id FROM logs{conditions}"
    );
    sql.push_str(if filter.oldest_first {
        " ORDER BY id ASC"
    } else {
        " ORDER BY id DESC"
    });
    sql.push_str(" LIMIT ? OFFSET ?");
    args.push(V::Integer(filter.limit.clamp(1, MAX_LIMIT)));
    args.push(V::Integer(filter.offset.max(0)));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), |row| {
        let fields: Option<String> = row.get(6)?;
        Ok(StoredRow {
            id: row.get(0)?,
            at: row.get(1)?,
            level: row.get(2)?,
            priority: row.get(3)?,
            target: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
            message: row.get(5)?,
            fields: fields.and_then(|f| serde_json::from_str(&f).ok()),
            request_id: row.get(7)?,
            client_request_id: row.get(8)?,
            user_id: row.get(9)?,
            job_id: row.get(10)?,
            task_id: row.get(11)?,
        })
    })?;
    rows.collect()
}

/// The user a request was made by, from its stored rows. `None` when no row
/// of the request is stored; `Some(None)` when the request had no user.
pub fn request_user(path: &Path, request_id: &str) -> rusqlite::Result<Option<Option<String>>> {
    let Some(conn) = open(path)? else {
        return Ok(None);
    };
    conn.query_row(
        "SELECT MAX(user_id), COUNT(*) FROM logs WHERE request_id = ?1",
        [request_id],
        |row| {
            let user: Option<String> = row.get(0)?;
            let count: i64 = row.get(1)?;
            Ok((count > 0).then_some(user))
        },
    )
}

/// The used size of the stored log in bytes, as the purge measures it.
pub fn used_bytes(path: &Path) -> rusqlite::Result<u64> {
    let Some(conn) = open(path)? else {
        return Ok(0);
    };
    let pragma = |name: &str| -> rusqlite::Result<i64> {
        conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
    };
    let used = pragma("page_count")? - pragma("freelist_count")?;
    Ok((used.max(0) * pragma("page_size")?) as u64)
}

/// Escapes `%`, `_` and `\` for a `LIKE ... ESCAPE '\'` pattern.
fn like_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The last `max_lines` lines of the file at `path`, reading at most
/// `max_bytes` from its end. A cut first line is dropped.
pub fn tail_file(path: &Path, max_lines: usize, max_bytes: u64) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(max_lines);
    let mut out = lines[skip..].join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}
