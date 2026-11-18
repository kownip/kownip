-- Task scheduler (docs/task-scheduler.md): jobs, tasks and the stored job log.
-- A job groups tasks that share a purpose (a scan, a metadata pass); a task is
-- one unit of work. Succeeded tasks are deleted and only counted on the job.
-- Times are epoch milliseconds; JSON columns are TEXT.
CREATE TABLE jobs (
	id           TEXT PRIMARY KEY,
	kind         TEXT NOT NULL,
	key          TEXT NOT NULL,
	priority     INTEGER NOT NULL,
	state        TEXT NOT NULL,
	created_by   TEXT,
	params       TEXT,
	progress     TEXT,
	result       TEXT,
	warnings     TEXT,
	error        TEXT,
	tasks_total  INTEGER NOT NULL DEFAULT 0,
	tasks_done   INTEGER NOT NULL DEFAULT 0,
	tasks_failed INTEGER NOT NULL DEFAULT 0,
	created_at   BIGINT NOT NULL,
	started_at   BIGINT,
	finished_at  BIGINT
);
-- One active job per (kind, key).
CREATE UNIQUE INDEX jobs_active ON jobs (kind, key) WHERE state IN ('queued', 'running', 'paused');
CREATE INDEX jobs_created ON jobs (created_at);

CREATE TABLE tasks (
	id           TEXT PRIMARY KEY,
	job_id       TEXT REFERENCES jobs (id) ON DELETE CASCADE,
	kind         TEXT NOT NULL,
	key          TEXT NOT NULL,
	payload      TEXT NOT NULL,
	priority     INTEGER NOT NULL,
	boost        INTEGER NOT NULL DEFAULT 0,
	bumped       INTEGER NOT NULL DEFAULT 0,
	state        TEXT NOT NULL,
	attempts     INTEGER NOT NULL DEFAULT 0,
	idle_retries INTEGER NOT NULL DEFAULT 0,
	run_after    BIGINT NOT NULL,
	retry_at     BIGINT,
	checkpoint   TEXT,
	last_error   TEXT,
	created_at   BIGINT NOT NULL,
	started_at   BIGINT,
	finished_at  BIGINT
);
-- One live task per (kind, key); this is what deduplicates enqueues.
CREATE UNIQUE INDEX tasks_active ON tasks (kind, key) WHERE state IN ('pending', 'running');
CREATE INDEX tasks_job ON tasks (job_id, state);
CREATE INDEX tasks_state ON tasks (state, run_after);
CREATE INDEX tasks_retry ON tasks (retry_at) WHERE retry_at IS NOT NULL;

CREATE TABLE job_logs (
	job_id  TEXT NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
	seq     INTEGER NOT NULL,
	at      BIGINT NOT NULL,
	level   TEXT NOT NULL,
	message TEXT NOT NULL,
	attrs   TEXT,
	PRIMARY KEY (job_id, seq)
);
CREATE INDEX job_logs_at ON job_logs (at);
