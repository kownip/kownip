//! History: recovery at startup, pruning, and the stored job log. Port of
//! `internal/platform/tasks/maintenance.go`.

use moss_platform::db::Value;
use moss_platform::logs::scrub;
use moss_platform::timestamp::{Duration, Timestamp};

use super::{placeholders, Error, LogLine, Result, Store};

/// Bounds history. A zero field disables that rule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrunePolicy {
    /// Keep this many finished jobs, newest first.
    pub keep_jobs: i64,
    /// Drop finished jobs, and finished standalone tasks, older than this.
    pub max_age: Duration,
    /// Drop log lines older than this, for any job.
    pub log_max_age: Duration,
}

/// Counts what [`Store::prune`] deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneResult {
    /// Jobs deleted.
    pub jobs: i64,
    /// Tasks deleted.
    pub tasks: i64,
    /// Log lines deleted.
    pub logs: i64,
}

/// Counts what [`Store::recover`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecoveryResult {
    /// Running tasks back to pending.
    pub requeued: i64,
    /// Running tasks of a canceled or failed job, canceled.
    pub canceled: i64,
    /// Paused jobs resumed.
    pub resumed: i64,
}

/// The active job states, as a SQL list.
const ACTIVE_JOB_SQL: &str = "('queued', 'running', 'paused')";

fn ms(t: Timestamp) -> i64 {
    t.0
}

impl Store {
    /// Applies the history rules. A finished job is deleted with its stored
    /// tasks and log when it is outside the newest `keep_jobs` or finished more
    /// than `max_age` ago. Active jobs are never touched.
    pub async fn prune(&self, p: PrunePolicy) -> Result<PruneResult> {
        self.in_tx("prune", async |tx| {
            let mut r = PruneResult::default();
            let mut doomed: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            let finished = "state NOT IN ".to_string() + ACTIVE_JOB_SQL;
            let finished_at = "COALESCE(finished_at, created_at)";
            let now = self.now();
            if p.keep_jobs > 0 {
                let query = self
                    .db()
                    .query(&format!(
                        "SELECT id FROM jobs WHERE {finished} ORDER BY {finished_at} DESC, id DESC LIMIT ? OFFSET ?"
                    ))
                    .bind(i64::from(i32::MAX))
                    .bind(p.keep_jobs);
                let rows = tx.fetch_all(query).await.map_err(|e| {
                    Error::Message(format!("tasks: select jobs to prune: {e}"))
                })?;
                for row in &rows {
                    doomed.insert(row.get_index::<String>(0)?);
                }
            }
            if p.max_age.0 > 0 {
                let query = self
                    .db()
                    .query(&format!(
                        "SELECT id FROM jobs WHERE {finished} AND {finished_at} < ?"
                    ))
                    .bind(ms(now.sub(p.max_age)));
                let rows = tx.fetch_all(query).await.map_err(|e| {
                    Error::Message(format!("tasks: select jobs to prune: {e}"))
                })?;
                for row in &rows {
                    doomed.insert(row.get_index::<String>(0)?);
                }
            }
            let ids: Vec<String> = doomed.into_iter().collect();
            let mut rest = &ids[..];
            while !rest.is_empty() {
                let take = rest.len().min(500);
                let (chunk, tail) = rest.split_at(take);
                rest = tail;
                let in_list = format!(" WHERE job_id IN ({})", placeholders(chunk.len()));
                let mut logs = self.db().query(&format!("DELETE FROM job_logs{in_list}"));
                for id in chunk {
                    logs = logs.bind(id.as_str());
                }
                r.logs += tx.execute(logs).await.map_err(|e| {
                    Error::Message(format!("tasks: prune logs: {e}"))
                })? as i64;
                let mut tasks = self.db().query(&format!("DELETE FROM tasks{in_list}"));
                for id in chunk {
                    tasks = tasks.bind(id.as_str());
                }
                r.tasks += tx.execute(tasks).await.map_err(|e| {
                    Error::Message(format!("tasks: prune tasks: {e}"))
                })? as i64;
                let mut jobs = self.db().query(&format!(
                    "DELETE FROM jobs WHERE id IN ({})",
                    placeholders(chunk.len())
                ));
                for id in chunk {
                    jobs = jobs.bind(id.as_str());
                }
                r.jobs += tx.execute(jobs).await.map_err(|e| {
                    Error::Message(format!("tasks: prune jobs: {e}"))
                })? as i64;
                for id in chunk {
                    super::store::job_changed(tx, id);
                }
            }
            if p.max_age.0 > 0 {
                let n = tx
                    .execute(
                        self.db()
                            .query(
                                "DELETE FROM tasks WHERE job_id IS NULL AND retry_at IS NULL AND state IN ('failed', 'canceled') \
                                 AND finished_at < ?",
                            )
                            .bind(ms(now.sub(p.max_age))),
                    )
                    .await
                    .map_err(|e| Error::Message(format!("tasks: prune standalone tasks: {e}")))?;
                r.tasks += n as i64;
            }
            if p.log_max_age.0 > 0 {
                let n = tx
                    .execute(
                        self.db()
                            .query("DELETE FROM job_logs WHERE at < ?")
                            .bind(ms(now.sub(p.log_max_age))),
                    )
                    .await
                    .map_err(|e| Error::Message(format!("tasks: prune old logs: {e}")))?;
                r.logs += n as i64;
            }
            Ok(r)
        })
        .await
    }

    /// Stores lines at the end of a job's log, assigning `seq`, then trims the
    /// log to the newest `keep` lines (`keep <= 0` means no cap).
    pub async fn append_logs(&self, job_id: &str, lines: &[LogLine], keep: i64) -> Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        self.in_tx("append logs", async |tx| {
            let query = self
                .db()
                .query("SELECT COALESCE(MAX(seq), 0) FROM job_logs WHERE job_id = ?")
                .bind(job_id);
            let row = tx
                .fetch_one(query)
                .await
                .map_err(|e| Error::Message(format!("tasks: next log seq: {e}")))?;
            let mut last: i64 = row.get_index(0)?;
            // Bound the number of parameters for SQLite and reduce round trips
            // while holding the scheduler transaction lock.
            const BATCH_SIZE: usize = 100;
            for batch in lines.chunks(BATCH_SIZE) {
                let mut values = String::new();
                for i in 0..batch.len() {
                    if i > 0 {
                        values.push(',');
                    }
                    values.push_str("(?, ?, ?, ?, ?, ?)");
                }
                let mut built = self.db().query(&format!(
                    "INSERT INTO job_logs (job_id, seq, at, level, message, attrs) VALUES {values}"
                ));
                for line in batch {
                    last += 1;
                    let at = if line.at.is_zero() {
                        self.now()
                    } else {
                        line.at
                    };
                    // Job log lines are shown in the admin portal and copied
                    // into reports: the same scrubber as the app log.
                    let attrs = match &line.attrs {
                        None => Value::NullText,
                        Some(value) => {
                            let mut value = value.clone();
                            scrub::scrub_json(&mut value);
                            Value::Text(serde_json::to_string(&value).unwrap_or_default())
                        }
                    };
                    built = built
                        .bind(job_id)
                        .bind(last)
                        .bind(ms(at))
                        .bind(line.level.as_str())
                        .bind(scrub::scrub(&line.message).into_owned())
                        .bind(attrs);
                }
                tx.execute(built)
                    .await
                    .map_err(|e| Error::Message(format!("tasks: append log: {e}")))?;
            }
            if keep > 0 {
                tx.execute(
                    self.db()
                        .query("DELETE FROM job_logs WHERE job_id = ? AND seq <= ?")
                        .bind(job_id)
                        .bind(last - keep),
                )
                .await
                .map_err(|e| Error::Message(format!("tasks: trim logs: {e}")))?;
            }
            Ok(())
        })
        .await
    }

    /// A job's log lines with `seq` above `after`, oldest first. `limit <= 0`
    /// means no limit.
    pub async fn job_logs(&self, job_id: &str, after: i64, limit: i64) -> Result<Vec<LogLine>> {
        let mut query =
            "SELECT seq, at, level, message, attrs FROM job_logs WHERE job_id = ? AND seq > ? ORDER BY seq"
                .to_string();
        if limit > 0 {
            query.push_str(" LIMIT ?");
        }
        let mut built = self.db().query(&query).bind(job_id).bind(after);
        if limit > 0 {
            built = built.bind(limit);
        }
        let rows = built
            .fetch_all(self.db())
            .await
            .map_err(|e| Error::Message(format!("tasks: job logs: {e}")))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let attrs: Option<String> = row.get_index(4)?;
            out.push(LogLine {
                seq: row.get_index(0)?,
                at: Timestamp(row.get_index(1)?),
                level: row.get_index(2)?,
                message: row.get_index(3)?,
                attrs: attrs.and_then(|text| serde_json::from_str(&text).ok()),
            });
        }
        Ok(out)
    }
}
