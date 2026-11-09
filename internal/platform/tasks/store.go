package tasks

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"sort"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

// Store persists jobs, tasks and job logs. The database is the source of
// truth; every method is one transaction, so the task row, the job counters
// and the job state change together. Store is safe for concurrent use.
type Store struct {
	db  *sql.DB
	now func() time.Time
}

// NewStore returns a Store over database, which must have the schema applied.
func NewStore(database *sql.DB) *Store {
	return &Store{db: database, now: time.Now}
}

// SetClock replaces the time source; for tests.
func (s *Store) SetClock(now func() time.Time) { s.now = now }

type querier interface {
	ExecContext(ctx context.Context, query string, args ...any) (sql.Result, error)
	QueryContext(ctx context.Context, query string, args ...any) (*sql.Rows, error)
	QueryRowContext(ctx context.Context, query string, args ...any) *sql.Row
}

func (s *Store) q(query string) string { return db.Rebind(s.db, query) }

func (s *Store) exec(ctx context.Context, tx querier, query string, args ...any) (int64, error) {
	res, err := tx.ExecContext(ctx, s.q(query), args...)
	if err != nil {
		return 0, err
	}
	return res.RowsAffected()
}

// inTx runs fn in a transaction, committing when it returns nil.
func (s *Store) inTx(ctx context.Context, name string, fn func(tx *sql.Tx) error) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("tasks: begin %s: %w", name, err)
	}
	defer tx.Rollback()
	// Serialize scheduler state changes before reading any rows. Enqueue can
	// move a task between jobs, while completion and promotion touch the same
	// rows in the opposite direction; locking individual rows would otherwise
	// allow both stale decisions and deadlocks. The lock is database-scoped,
	// so separate Store instances and processes participate too.
	if db.IsPostgres(s.db) {
		if _, err := tx.ExecContext(ctx, "SELECT pg_advisory_xact_lock(1802465139, 1952543595)"); err != nil {
			return fmt.Errorf("tasks: lock %s: %w", name, err)
		}
	} else {
		// Acquire SQLite's write reservation before the first read, avoiding a
		// deferred transaction's read-to-write upgrade race. Even with no rows,
		// this UPDATE starts a write transaction.
		if _, err := tx.ExecContext(ctx, "UPDATE jobs SET id = id WHERE 1 = 0"); err != nil {
			return fmt.Errorf("tasks: lock %s: %w", name, err)
		}
	}
	if err := fn(tx); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("tasks: commit %s: %w", name, err)
	}
	return nil
}

func newID() string {
	var b [16]byte
	rand.Read(b[:]) // never fails since Go 1.24
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:])
}

func ms(t time.Time) int64 { return t.UnixMilli() }

func fromMs(v sql.NullInt64) time.Time {
	if !v.Valid {
		return time.Time{}
	}
	return time.UnixMilli(v.Int64)
}

func msOrNil(t time.Time) any {
	if t.IsZero() {
		return nil
	}
	return t.UnixMilli()
}

func jsonOrNil(j json.RawMessage) any {
	if len(j) == 0 {
		return nil
	}
	return string(j)
}

func strOrNil(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func rawJSON(s sql.NullString) json.RawMessage {
	if !s.Valid || s.String == "" {
		return nil
	}
	return json.RawMessage(s.String)
}

func b2i(b bool) int {
	if b {
		return 1
	}
	return 0
}

// activeJobStates and the like are SQL lists, kept in one place.
const (
	activeJobSQL = "('queued', 'running', 'paused')"
	liveTaskSQL  = "('pending', 'running')"
	deadJobSQL   = "('canceled', 'failed')"
)

const jobCols = "id, kind, key, priority, state, created_by, params, progress, result, warnings, error, " +
	"tasks_total, tasks_done, tasks_failed, created_at, started_at, finished_at"

func scanJob(row interface{ Scan(...any) error }) (Job, error) {
	var (
		j                                Job
		prio                             int
		state                            string
		createdBy, params, progress, res sql.NullString
		warnings, errMsg                 sql.NullString
		createdAt                        int64
		startedAt, finishedAt            sql.NullInt64
	)
	err := row.Scan(&j.ID, &j.Kind, &j.Key, &prio, &state, &createdBy, &params, &progress, &res, &warnings, &errMsg,
		&j.TasksTotal, &j.TasksDone, &j.TasksFailed, &createdAt, &startedAt, &finishedAt)
	if err != nil {
		return Job{}, err
	}
	j.Priority, j.State = Priority(prio), JobState(state)
	j.CreatedBy, j.Error = createdBy.String, errMsg.String
	j.Params, j.Progress, j.Result, j.Warnings = rawJSON(params), rawJSON(progress), rawJSON(res), rawJSON(warnings)
	j.CreatedAt, j.StartedAt, j.FinishedAt = time.UnixMilli(createdAt), fromMs(startedAt), fromMs(finishedAt)
	return j, nil
}

const taskCols = "id, job_id, kind, key, payload, priority, boost, bumped, state, attempts, idle_retries, " +
	"run_after, retry_at, checkpoint, last_error, created_at, started_at, finished_at"

func scanTask(row interface{ Scan(...any) error }) (Task, error) {
	var (
		t                                   Task
		jobID, checkpoint, lastErr, payload sql.NullString
		prio, boost, bumped                 int
		state                               string
		runAfter, createdAt                 int64
		retryAt, startedAt, finishedAt      sql.NullInt64
	)
	err := row.Scan(&t.ID, &jobID, &t.Kind, &t.Key, &payload, &prio, &boost, &bumped, &state, &t.Attempts,
		&t.IdleRetries, &runAfter, &retryAt, &checkpoint, &lastErr, &createdAt, &startedAt, &finishedAt)
	if err != nil {
		return Task{}, err
	}
	t.JobID, t.Payload, t.Checkpoint, t.LastError = jobID.String, rawJSON(payload), rawJSON(checkpoint), lastErr.String
	t.Priority, t.Boost, t.Bumped, t.State = Priority(prio), boost != 0, bumped != 0, TaskState(state)
	t.RunAfter, t.CreatedAt = time.UnixMilli(runAfter), time.UnixMilli(createdAt)
	t.RetryAt, t.StartedAt, t.FinishedAt = fromMs(retryAt), fromMs(startedAt), fromMs(finishedAt)
	return t, nil
}

// GetJob returns the job, or ErrNotFound.
func (s *Store) GetJob(ctx context.Context, id string) (Job, error) {
	return s.getJob(ctx, s.db, id)
}

func (s *Store) getJob(ctx context.Context, q querier, id string) (Job, error) {
	j, err := scanJob(q.QueryRowContext(ctx, s.q("SELECT "+jobCols+" FROM jobs WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Job{}, ErrNotFound
	}
	if err != nil {
		return Job{}, fmt.Errorf("tasks: get job: %w", err)
	}
	return j, nil
}

// ActiveJob returns the queued, running or paused job for (kind, key).
func (s *Store) ActiveJob(ctx context.Context, kind, key string) (Job, bool, error) {
	j, err := scanJob(s.db.QueryRowContext(ctx, s.q("SELECT "+jobCols+" FROM jobs WHERE kind = ? AND key = ? AND state IN "+activeJobSQL), kind, key))
	if errors.Is(err, sql.ErrNoRows) {
		return Job{}, false, nil
	}
	if err != nil {
		return Job{}, false, fmt.Errorf("tasks: active job: %w", err)
	}
	return j, true, nil
}

// LatestJob returns the newest job of a kind and key, active or finished.
func (s *Store) LatestJob(ctx context.Context, kind, key string) (Job, bool, error) {
	j, err := scanJob(s.db.QueryRowContext(ctx,
		s.q("SELECT "+jobCols+" FROM jobs WHERE kind = ? AND key = ? ORDER BY created_at DESC, id DESC LIMIT 1"), kind, key))
	if errors.Is(err, sql.ErrNoRows) {
		return Job{}, false, nil
	}
	if err != nil {
		return Job{}, false, fmt.Errorf("tasks: latest job: %w", err)
	}
	return j, true, nil
}

// ListJobs returns jobs in the given states (all when none), newest first.
func (s *Store) ListJobs(ctx context.Context, states ...JobState) ([]Job, error) {
	query := "SELECT " + jobCols + " FROM jobs"
	var args []any
	if len(states) > 0 {
		query += " WHERE state IN (" + placeholders(len(states)) + ")"
		for _, st := range states {
			args = append(args, string(st))
		}
	}
	query += " ORDER BY created_at DESC, id DESC"
	rows, err := s.db.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("tasks: list jobs: %w", err)
	}
	defer rows.Close()
	var out []Job
	for rows.Next() {
		j, err := scanJob(rows)
		if err != nil {
			return nil, fmt.Errorf("tasks: scan job: %w", err)
		}
		out = append(out, j)
	}
	return out, rows.Err()
}

// GetTask returns the task, or ErrNotFound (also for a succeeded task).
func (s *Store) GetTask(ctx context.Context, id string) (Task, error) {
	t, err := scanTask(s.db.QueryRowContext(ctx, s.q("SELECT "+taskCols+" FROM tasks WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Task{}, ErrNotFound
	}
	if err != nil {
		return Task{}, fmt.Errorf("tasks: get task: %w", err)
	}
	return t, nil
}

// JobTasks returns a job's stored tasks in a state, oldest first. limit <= 0
// means no limit.
func (s *Store) JobTasks(ctx context.Context, jobID string, state TaskState, limit int) ([]Task, error) {
	query := "SELECT " + taskCols + " FROM tasks WHERE job_id = ? AND state = ? ORDER BY created_at, id"
	args := []any{jobID, string(state)}
	if limit > 0 {
		query += " LIMIT ?"
		args = append(args, limit)
	}
	return s.queryTasks(ctx, query, args...)
}

// FailedTasks returns the stored failed tasks of a kind, latest failure first, across
// jobs (a job's failed tasks stay until the job is pruned). limit <= 0 means
// no limit.
func (s *Store) FailedTasks(ctx context.Context, kind string, limit int) ([]Task, error) {
	query := "SELECT " + taskCols + " FROM tasks WHERE kind = ? AND state = ? ORDER BY finished_at DESC, id"
	args := []any{kind, string(TaskFailed)}
	if limit > 0 {
		query += " LIMIT ?"
		args = append(args, limit)
	}
	return s.queryTasks(ctx, query, args...)
}

func (s *Store) queryTasks(ctx context.Context, query string, args ...any) ([]Task, error) {
	rows, err := s.db.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("tasks: query tasks: %w", err)
	}
	defer rows.Close()
	var out []Task
	for rows.Next() {
		t, err := scanTask(rows)
		if err != nil {
			return nil, fmt.Errorf("tasks: scan task: %w", err)
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

// InsertJob creates a job in state queued and enqueues seed tasks into it, in
// one transaction. If an active job with the same (kind, key) exists it
// returns that job and ErrJobActive, and changes nothing.
func (s *Store) InsertJob(ctx context.Context, nj NewJob, seed ...NewTask) (Job, EnqueueResult, error) {
	if nj.Kind == "" || nj.Key == "" || !nj.Priority.Valid() {
		return Job{}, EnqueueResult{}, errors.New("tasks: job needs kind, key and a valid priority")
	}
	var (
		job Job
		res EnqueueResult
	)
	err := s.inTx(ctx, "insert job", func(tx *sql.Tx) error {
		now := s.now()
		var id string
		for {
			id = newID()
			n, err := s.exec(ctx, tx, "INSERT INTO jobs (id, kind, key, priority, state, created_by, params, created_at) "+
				"VALUES (?, ?, ?, ?, 'queued', ?, ?, ?) ON CONFLICT (kind, key) WHERE state IN "+activeJobSQL+" DO NOTHING",
				id, nj.Kind, nj.Key, int(nj.Priority), strOrNil(nj.CreatedBy), jsonOrNil(nj.Params), ms(now))
			if err != nil {
				return fmt.Errorf("tasks: insert job: %w", err)
			}
			if n != 0 {
				break
			}
			err = tx.QueryRowContext(ctx, s.q("SELECT id FROM jobs WHERE kind = ? AND key = ? AND state IN "+activeJobSQL), nj.Kind, nj.Key).Scan(&id)
			if errors.Is(err, sql.ErrNoRows) {
				// The conflicting job finished after the insert checked it.
				continue
			}
			if err != nil {
				return fmt.Errorf("tasks: check active job: %w", err)
			}
			job, err = s.getJob(ctx, tx, id)
			if err != nil {
				return err
			}
			return ErrJobActive
		}
		var err error
		if res, err = s.enqueue(ctx, tx, id, nj.Priority, seed, now); err != nil {
			return err
		}
		job, err = s.getJob(ctx, tx, id)
		return err
	})
	return job, res, err
}

// Enqueue adds tasks to an active job at the job's priority, one transaction
// for the batch. For each task, in order:
//   - a pending or running task with the same (Kind, Key) in the same job is
//     left alone (Covered);
//   - a running one elsewhere is left alone (Covered);
//   - a pending one elsewhere whose priority is lower than the job's moves to
//     this job and takes its priority, and both jobs' tasks_total change
//     (Moved); at the same or a higher priority it stays (Covered);
//   - a SkipIfFailed task with a failed row for the key is dropped (Skipped);
//   - otherwise it is inserted (Added).
func (s *Store) Enqueue(ctx context.Context, jobID string, tasks ...NewTask) (EnqueueResult, error) {
	var res EnqueueResult
	err := s.inTx(ctx, "enqueue", func(tx *sql.Tx) error {
		job, err := s.getJob(ctx, tx, jobID)
		if err != nil {
			return err
		}
		if !job.State.Active() {
			return ErrJobInactive
		}
		res, err = s.enqueue(ctx, tx, jobID, job.Priority, tasks, s.now())
		return err
	})
	return res, err
}

// EnqueueStandalone adds tasks with no job at priority p, with the same
// deduplication as Enqueue. A pending task found in a job is raised to p but
// stays in its job.
func (s *Store) EnqueueStandalone(ctx context.Context, p Priority, tasks ...NewTask) (EnqueueResult, error) {
	if !p.Valid() {
		return EnqueueResult{}, errors.New("tasks: invalid priority")
	}
	var res EnqueueResult
	err := s.inTx(ctx, "enqueue", func(tx *sql.Tx) error {
		var err error
		res, err = s.enqueue(ctx, tx, "", p, tasks, s.now())
		return err
	})
	return res, err
}

// enqueue must run under inTx's scheduler lock: its read-before-insert and
// task moves rely on serialization with other enqueues and job transitions.
func (s *Store) enqueue(ctx context.Context, tx *sql.Tx, jobID string, prio Priority, tasks []NewTask, now time.Time) (EnqueueResult, error) {
	var res EnqueueResult
	totals := map[string]int{} // job id -> change in tasks_total
	for _, nt := range tasks {
		if nt.Kind == "" || nt.Key == "" {
			return res, errors.New("tasks: task needs kind and key")
		}
		var (
			existingID, state string
			existingJob       sql.NullString
			existingPrio      int
		)
		err := tx.QueryRowContext(ctx, s.q("SELECT id, job_id, priority, state FROM tasks WHERE kind = ? AND key = ? AND state IN "+liveTaskSQL),
			nt.Kind, nt.Key).Scan(&existingID, &existingJob, &existingPrio, &state)
		switch {
		case err == nil:
			if state != string(TaskPending) || Priority(existingPrio) >= prio || (jobID != "" && existingJob.String == jobID) {
				res.Covered++
				continue
			}
			if _, err := s.exec(ctx, tx, "UPDATE tasks SET priority = ?, boost = 0, bumped = 0 WHERE id = ?", int(prio), existingID); err != nil {
				return res, fmt.Errorf("tasks: raise task: %w", err)
			}
			if jobID != "" {
				if _, err := s.exec(ctx, tx, "UPDATE tasks SET job_id = ? WHERE id = ?", jobID, existingID); err != nil {
					return res, fmt.Errorf("tasks: move task: %w", err)
				}
				totals[jobID]++
				if existingJob.Valid {
					totals[existingJob.String]--
				}
			}
			p, err := s.pendingTask(ctx, tx, existingID)
			if err != nil {
				return res, err
			}
			res.Moved++
			res.Pending = append(res.Pending, p)
			continue
		case !errors.Is(err, sql.ErrNoRows):
			return res, fmt.Errorf("tasks: find active task: %w", err)
		}

		if nt.SkipIfFailed {
			var one int
			err := tx.QueryRowContext(ctx, s.q("SELECT 1 FROM tasks WHERE kind = ? AND key = ? AND state = 'failed' LIMIT 1"), nt.Kind, nt.Key).Scan(&one)
			if err == nil {
				res.Skipped++
				continue
			}
			if !errors.Is(err, sql.ErrNoRows) {
				return res, fmt.Errorf("tasks: find failed task: %w", err)
			}
		}

		runAfter := nt.RunAfter
		if runAfter.IsZero() {
			runAfter = now
		}
		payload := string(nt.Payload)
		if payload == "" {
			payload = "{}"
		}
		id := newID()
		if _, err := s.exec(ctx, tx, "INSERT INTO tasks (id, job_id, kind, key, payload, priority, state, run_after, created_at) "+
			"VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
			id, strOrNil(jobID), nt.Kind, nt.Key, payload, int(prio), ms(runAfter), ms(now)); err != nil {
			return res, fmt.Errorf("tasks: insert task: %w", err)
		}
		if jobID != "" {
			totals[jobID]++
		}
		res.Added++
		res.Pending = append(res.Pending, PendingTask{ID: id, JobID: jobID, Kind: nt.Kind, Key: nt.Key,
			Priority: prio, RunAfter: time.UnixMilli(ms(runAfter)), CreatedAt: time.UnixMilli(ms(now))})
	}

	ids := make([]string, 0, len(totals))
	for id := range totals {
		ids = append(ids, id)
	}
	sort.Strings(ids)
	for _, id := range ids {
		if totals[id] == 0 {
			continue
		}
		if _, err := s.exec(ctx, tx, "UPDATE jobs SET tasks_total = tasks_total + ? WHERE id = ?", totals[id], id); err != nil {
			return res, fmt.Errorf("tasks: count tasks: %w", err)
		}
	}
	return res, nil
}

func (s *Store) pendingTask(ctx context.Context, q querier, id string) (PendingTask, error) {
	var (
		p                   PendingTask
		jobID               sql.NullString
		prio, boost         int
		runAfter, createdAt int64
	)
	err := q.QueryRowContext(ctx, s.q("SELECT id, job_id, kind, key, priority, boost, run_after, created_at FROM tasks WHERE id = ?"), id).
		Scan(&p.ID, &jobID, &p.Kind, &p.Key, &prio, &boost, &runAfter, &createdAt)
	if err != nil {
		return PendingTask{}, fmt.Errorf("tasks: read pending task: %w", err)
	}
	p.JobID, p.Priority, p.Boost = jobID.String, Priority(prio), boost != 0
	p.RunAfter, p.CreatedAt = time.UnixMilli(runAfter), time.UnixMilli(createdAt)
	return p, nil
}

// ListPending returns every pending task, oldest first, to build the
// dispatcher's index at startup.
func (s *Store) ListPending(ctx context.Context) ([]PendingTask, error) {
	rows, err := s.db.QueryContext(ctx, s.q("SELECT id, job_id, kind, key, priority, boost, run_after, created_at "+
		"FROM tasks WHERE state = 'pending' ORDER BY created_at, id"))
	if err != nil {
		return nil, fmt.Errorf("tasks: list pending: %w", err)
	}
	defer rows.Close()
	var out []PendingTask
	for rows.Next() {
		var (
			p                   PendingTask
			jobID               sql.NullString
			prio, boost         int
			runAfter, createdAt int64
		)
		if err := rows.Scan(&p.ID, &jobID, &p.Kind, &p.Key, &prio, &boost, &runAfter, &createdAt); err != nil {
			return nil, fmt.Errorf("tasks: scan pending task: %w", err)
		}
		p.JobID, p.Priority, p.Boost = jobID.String, Priority(prio), boost != 0
		p.RunAfter, p.CreatedAt = time.UnixMilli(runAfter), time.UnixMilli(createdAt)
		out = append(out, p)
	}
	return out, rows.Err()
}

// Claim marks a pending task running and returns it with its payload. The
// first claim in a queued job also starts the job. ok is false, and nothing
// changes, when the task is no longer pending (a stale index entry) or its
// job is paused, canceled or failed. Tasks of a completed job (a retried
// failure) can be claimed.
func (s *Store) Claim(ctx context.Context, id string) (t Task, ok bool, err error) {
	err = s.inTx(ctx, "claim", func(tx *sql.Tx) error {
		now := ms(s.now())
		n, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'running', started_at = ?, finished_at = NULL "+
			"WHERE id = ? AND state = 'pending' AND (job_id IS NULL OR job_id IN "+
			"(SELECT id FROM jobs WHERE state NOT IN ('paused', 'canceled', 'failed')))", now, id)
		if err != nil {
			return fmt.Errorf("tasks: claim: %w", err)
		}
		if n == 0 {
			return nil
		}
		t, err = scanTask(tx.QueryRowContext(ctx, s.q("SELECT "+taskCols+" FROM tasks WHERE id = ?"), id))
		if err != nil {
			return fmt.Errorf("tasks: read claimed task: %w", err)
		}
		ok = true
		if t.JobID != "" {
			if _, err := s.exec(ctx, tx, "UPDATE jobs SET state = 'running', started_at = ? WHERE id = ? AND state = 'queued'", now, t.JobID); err != nil {
				return fmt.Errorf("tasks: start job: %w", err)
			}
		}
		return nil
	})
	return t, ok, err
}

// runningTask reads a running task and the state of its job ("" for none).
func (s *Store) runningTask(ctx context.Context, tx *sql.Tx, id string) (t Task, jobState JobState, err error) {
	t, err = scanTask(tx.QueryRowContext(ctx, s.q("SELECT "+taskCols+" FROM tasks WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Task{}, "", ErrNotFound
	}
	if err != nil {
		return Task{}, "", fmt.Errorf("tasks: read task: %w", err)
	}
	if t.State != TaskRunning {
		return Task{}, "", ErrNotRunning
	}
	if t.JobID != "" {
		var st string
		if err := tx.QueryRowContext(ctx, s.q("SELECT state FROM jobs WHERE id = ?"), t.JobID).Scan(&st); err != nil {
			return Task{}, "", fmt.Errorf("tasks: read job state: %w", err)
		}
		jobState = JobState(st)
	}
	return t, jobState, nil
}

// completeIfDone completes an active job with no pending or running task.
func (s *Store) completeIfDone(ctx context.Context, tx *sql.Tx, jobID string, now int64) error {
	if jobID == "" {
		return nil
	}
	_, err := s.exec(ctx, tx, "UPDATE jobs SET state = 'completed', finished_at = ? WHERE id = ? AND state IN "+activeJobSQL+
		" AND NOT EXISTS (SELECT 1 FROM tasks WHERE job_id = ? AND state IN "+liveTaskSQL+")", now, jobID, jobID)
	if err != nil {
		return fmt.Errorf("tasks: complete job: %w", err)
	}
	return nil
}

// CompleteEmpty completes an active job that has no pending or running task, as
// when a refresh found nothing to do; no task would ever finish it. It is a
// no-op for a job that still has work.
func (s *Store) CompleteEmpty(ctx context.Context, jobID string) error {
	return s.inTx(ctx, "complete empty job", func(tx *sql.Tx) error {
		return s.completeIfDone(ctx, tx, jobID, ms(s.now()))
	})
}

// Succeed deletes a running task and adds one to its job's tasks_done, in one
// transaction. The job completes if that was its last pending or running task.
func (s *Store) Succeed(ctx context.Context, id string) error {
	return s.inTx(ctx, "succeed", func(tx *sql.Tx) error {
		t, _, err := s.runningTask(ctx, tx, id)
		if err != nil {
			return err
		}
		if _, err := s.exec(ctx, tx, "DELETE FROM tasks WHERE id = ?", id); err != nil {
			return fmt.Errorf("tasks: delete task: %w", err)
		}
		if t.JobID == "" {
			return nil
		}
		if _, err := s.exec(ctx, tx, "UPDATE jobs SET tasks_done = tasks_done + 1 WHERE id = ?", t.JobID); err != nil {
			return fmt.Errorf("tasks: count done: %w", err)
		}
		return s.completeIfDone(ctx, tx, t.JobID, ms(s.now()))
	})
}

// Retry returns a running task to pending after a failed attempt: attempts
// goes up by one and the task waits until runAfter (zero means now). If the
// task's job was canceled or failed meanwhile, the task is canceled instead.
func (s *Store) Retry(ctx context.Context, id, errMsg string, runAfter time.Time) error {
	return s.requeue(ctx, id, true, errMsg, false, runAfter)
}

// Requeue returns a running task to pending without using an attempt: a
// preemption, a pause, a shutdown, or an unavailable dependency. If the
// task's job was canceled or failed meanwhile, the task is canceled instead.
func (s *Store) Requeue(ctx context.Context, id string, opts RequeueOptions) error {
	return s.requeue(ctx, id, false, "", opts.Preempted, opts.RunAfter)
}

func (s *Store) requeue(ctx context.Context, id string, attempt bool, errMsg string, preempted bool, runAfter time.Time) error {
	return s.inTx(ctx, "requeue", func(tx *sql.Tx) error {
		t, jobState, err := s.runningTask(ctx, tx, id)
		if err != nil {
			return err
		}
		now := s.now()
		if jobState == JobCanceled || jobState == JobFailed {
			return s.cancelRunning(ctx, tx, id, ms(now))
		}
		if runAfter.IsZero() {
			runAfter = now
		}
		prio, boost, bumped := t.Priority, t.Boost, t.Bumped
		if preempted {
			if !bumped && prio < PriorityRequested {
				prio++
			}
			boost, bumped = true, true
		}
		attempts, lastErr := t.Attempts, strOrNil(t.LastError)
		if attempt {
			attempts++
			lastErr = strOrNil(errMsg)
		}
		if _, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'pending', priority = ?, boost = ?, bumped = ?, attempts = ?, "+
			"last_error = ?, run_after = ?, started_at = NULL WHERE id = ?",
			int(prio), b2i(boost), b2i(bumped), attempts, lastErr, ms(runAfter), id); err != nil {
			return fmt.Errorf("tasks: requeue: %w", err)
		}
		return nil
	})
}

func (s *Store) cancelRunning(ctx context.Context, tx *sql.Tx, id string, now int64) error {
	if _, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'canceled', finished_at = ? WHERE id = ?", now, id); err != nil {
		return fmt.Errorf("tasks: cancel task: %w", err)
	}
	return nil
}

// Fail ends a running task as failed: attempts goes up by one, the job's
// tasks_failed too, and spec.RetryAt (if set) schedules the idle retry. The
// job completes if nothing else is pending or running.
func (s *Store) Fail(ctx context.Context, id string, spec FailSpec) error {
	return s.inTx(ctx, "fail", func(tx *sql.Tx) error {
		t, _, err := s.runningTask(ctx, tx, id)
		if err != nil {
			return err
		}
		now := ms(s.now())
		if err := s.failTask(ctx, tx, t, spec.Err, spec.RetryAt, now); err != nil {
			return err
		}
		return s.completeIfDone(ctx, tx, t.JobID, now)
	})
}

func (s *Store) failTask(ctx context.Context, tx *sql.Tx, t Task, errMsg string, retryAt time.Time, now int64) error {
	if _, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'failed', attempts = attempts + 1, last_error = ?, retry_at = ?, finished_at = ? WHERE id = ?",
		strOrNil(errMsg), msOrNil(retryAt), now, t.ID); err != nil {
		return fmt.Errorf("tasks: fail task: %w", err)
	}
	if t.JobID != "" {
		if _, err := s.exec(ctx, tx, "UPDATE jobs SET tasks_failed = tasks_failed + 1 WHERE id = ?", t.JobID); err != nil {
			return fmt.Errorf("tasks: count failed: %w", err)
		}
	}
	return nil
}

// FailFatal ends a running task as failed with no retry and fails its whole
// job: the job's error is errMsg and its pending tasks are canceled. Running
// siblings are returned for the scheduler to interrupt. A standalone task
// just fails.
func (s *Store) FailFatal(ctx context.Context, id, errMsg string) (Cancellation, error) {
	var c Cancellation
	err := s.inTx(ctx, "fail fatal", func(tx *sql.Tx) error {
		t, jobState, err := s.runningTask(ctx, tx, id)
		if err != nil {
			return err
		}
		now := ms(s.now())
		if err := s.failTask(ctx, tx, t, errMsg, time.Time{}, now); err != nil {
			return err
		}
		if t.JobID == "" || !jobState.Active() {
			return nil
		}
		c, err = s.endJob(ctx, tx, t.JobID, JobFailed, errMsg, now)
		return err
	})
	return c, err
}

// CancelTask cancels a pending or running task, for example a running task
// interrupted by a job cancel. Its job completes if nothing else is pending
// or running.
func (s *Store) CancelTask(ctx context.Context, id string) error {
	return s.inTx(ctx, "cancel task", func(tx *sql.Tx) error {
		t, err := scanTask(tx.QueryRowContext(ctx, s.q("SELECT "+taskCols+" FROM tasks WHERE id = ?"), id))
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return fmt.Errorf("tasks: read task: %w", err)
		}
		if t.State != TaskPending && t.State != TaskRunning {
			return ErrNotRunning
		}
		now := ms(s.now())
		if err := s.cancelRunning(ctx, tx, id, now); err != nil {
			return err
		}
		return s.completeIfDone(ctx, tx, t.JobID, now)
	})
}

// CancelJob cancels an active job: its pending tasks are canceled, its failed
// tasks lose their scheduled retry, and running tasks are returned for the
// scheduler to interrupt. It returns ErrJobInactive for a finished job.
func (s *Store) CancelJob(ctx context.Context, id string) (Cancellation, error) {
	var c Cancellation
	err := s.inTx(ctx, "cancel job", func(tx *sql.Tx) error {
		job, err := s.getJob(ctx, tx, id)
		if err != nil {
			return err
		}
		if !job.State.Active() {
			return ErrJobInactive
		}
		c, err = s.endJob(ctx, tx, id, JobCanceled, "", ms(s.now()))
		return err
	})
	return c, err
}

// endJob moves an active job to a final state (canceled or failed).
func (s *Store) endJob(ctx context.Context, tx *sql.Tx, id string, state JobState, errMsg string, now int64) (Cancellation, error) {
	var c Cancellation
	if _, err := s.exec(ctx, tx, "UPDATE jobs SET state = ?, error = ?, finished_at = ? WHERE id = ?", string(state), strOrNil(errMsg), now, id); err != nil {
		return c, fmt.Errorf("tasks: end job: %w", err)
	}
	n, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'canceled', finished_at = ? WHERE job_id = ? AND state = 'pending'", now, id)
	if err != nil {
		return c, fmt.Errorf("tasks: cancel pending: %w", err)
	}
	c.Canceled = int(n)
	if _, err := s.exec(ctx, tx, "UPDATE tasks SET retry_at = NULL WHERE job_id = ? AND state = 'failed' AND retry_at IS NOT NULL", id); err != nil {
		return c, fmt.Errorf("tasks: clear retries: %w", err)
	}
	rows, err := tx.QueryContext(ctx, s.q("SELECT id FROM tasks WHERE job_id = ? AND state = 'running' ORDER BY id"), id)
	if err != nil {
		return c, fmt.Errorf("tasks: list running: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var tid string
		if err := rows.Scan(&tid); err != nil {
			return c, err
		}
		c.Running = append(c.Running, tid)
	}
	return c, rows.Err()
}

// PauseJob pauses a queued or running job; pausing a paused job is a no-op.
// Its pending tasks stay pending but cannot be claimed. Running tasks are the
// scheduler's business (requeue the preemptible ones with Requeue).
func (s *Store) PauseJob(ctx context.Context, id string) (Job, error) {
	return s.setPaused(ctx, id, true)
}

// ResumeJob resumes a paused job, to running if a task was ever claimed in
// it and to queued otherwise; resuming an unpaused active job is a no-op.
func (s *Store) ResumeJob(ctx context.Context, id string) (Job, error) {
	return s.setPaused(ctx, id, false)
}

func (s *Store) setPaused(ctx context.Context, id string, pause bool) (Job, error) {
	var job Job
	err := s.inTx(ctx, "pause job", func(tx *sql.Tx) error {
		var err error
		if job, err = s.getJob(ctx, tx, id); err != nil {
			return err
		}
		if !job.State.Active() {
			return ErrJobInactive
		}
		if pause && job.State != JobPaused {
			_, err = s.exec(ctx, tx, "UPDATE jobs SET state = 'paused' WHERE id = ?", id)
		} else if !pause && job.State == JobPaused {
			_, err = s.exec(ctx, tx, "UPDATE jobs SET state = CASE WHEN started_at IS NULL THEN 'queued' ELSE 'running' END WHERE id = ?", id)
		}
		if err != nil {
			return fmt.Errorf("tasks: set paused: %w", err)
		}
		job, err = s.getJob(ctx, tx, id)
		return err
	})
	return job, err
}

// PromoteJob raises an active job's priority to p, and that of its pending
// tasks (clearing their preemption boost). It never lowers anything:
// changed is false when p is not above the job's priority.
func (s *Store) PromoteJob(ctx context.Context, id string, p Priority) (changed bool, err error) {
	if !p.Valid() {
		return false, errors.New("tasks: invalid priority")
	}
	err = s.inTx(ctx, "promote job", func(tx *sql.Tx) error {
		// Test and update under the database's row lock. A prior read followed by
		// an unconditional update can lower the priority when promotions race.
		n, err := s.exec(ctx, tx, "UPDATE jobs SET priority = ? WHERE id = ? AND state IN "+activeJobSQL+" AND priority < ?", int(p), id, int(p))
		if err != nil {
			return fmt.Errorf("tasks: promote job: %w", err)
		}
		if n == 0 {
			job, err := s.getJob(ctx, tx, id)
			if err != nil {
				return err
			}
			if !job.State.Active() {
				return ErrJobInactive
			}
			return nil
		}
		changed = true
		if _, err := s.exec(ctx, tx, "UPDATE tasks SET priority = ?, boost = 0, bumped = 0 WHERE job_id = ? AND state = 'pending' AND priority < ?",
			int(p), id, int(p)); err != nil {
			return fmt.Errorf("tasks: promote tasks: %w", err)
		}
		return nil
	})
	return changed, err
}

// UpdateJob stores progress, result or warnings; nil fields are unchanged.
func (s *Store) UpdateJob(ctx context.Context, id string, d JobData) error {
	set, args := "", []any(nil)
	for _, c := range []struct {
		col string
		val json.RawMessage
	}{{"progress", d.Progress}, {"result", d.Result}, {"warnings", d.Warnings}} {
		if c.val == nil {
			continue
		}
		if set != "" {
			set += ", "
		}
		set += c.col + " = ?"
		args = append(args, string(c.val))
	}
	if set == "" {
		return nil
	}
	n, err := s.exec(ctx, s.db, "UPDATE jobs SET "+set+" WHERE id = ?", append(args, id)...)
	if err != nil {
		return fmt.Errorf("tasks: update job: %w", err)
	}
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

// SaveCheckpoint stores a running task's checkpoint.
func (s *Store) SaveCheckpoint(ctx context.Context, id string, cp json.RawMessage) error {
	n, err := s.exec(ctx, s.db, "UPDATE tasks SET checkpoint = ? WHERE id = ? AND state = 'running'", jsonOrNil(cp), id)
	if err != nil {
		return fmt.Errorf("tasks: save checkpoint: %w", err)
	}
	if n == 0 {
		return ErrNotRunning
	}
	return nil
}

// RetryFailed returns a failed task to pending at priority p, with no
// backoff, and takes one off its job's tasks_failed. With auto (the idle
// retry when retry_at is due) idle_retries goes up by one and attempts is
// kept; without it (an admin's retry) attempts and idle_retries reset. It
// returns false, and clears the task's retry_at, when a pending or running
// task with the same (Kind, Key) exists now: that one supersedes it. It
// returns ErrNotFailed for a task in another state and ErrJobInactive when
// the task's job was canceled or failed.
func (s *Store) RetryFailed(ctx context.Context, id string, p Priority, auto bool) (requeued bool, err error) {
	if !p.Valid() {
		return false, errors.New("tasks: invalid priority")
	}
	err = s.inTx(ctx, "retry failed", func(tx *sql.Tx) error {
		t, err := scanTask(tx.QueryRowContext(ctx, s.q("SELECT "+taskCols+" FROM tasks WHERE id = ?"), id))
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return fmt.Errorf("tasks: read task: %w", err)
		}
		if t.State != TaskFailed {
			return ErrNotFailed
		}
		if t.JobID != "" {
			var st string
			if err := tx.QueryRowContext(ctx, s.q("SELECT state FROM jobs WHERE id = ?"), t.JobID).Scan(&st); err != nil {
				return fmt.Errorf("tasks: read job state: %w", err)
			}
			if JobState(st) == JobCanceled || JobState(st) == JobFailed {
				return ErrJobInactive
			}
		}
		var one int
		err = tx.QueryRowContext(ctx, s.q("SELECT 1 FROM tasks WHERE kind = ? AND key = ? AND state IN "+liveTaskSQL+" LIMIT 1"), t.Kind, t.Key).Scan(&one)
		if err == nil {
			if _, err := s.exec(ctx, tx, "UPDATE tasks SET retry_at = NULL WHERE id = ?", id); err != nil {
				return fmt.Errorf("tasks: clear retry: %w", err)
			}
			return nil
		}
		if !errors.Is(err, sql.ErrNoRows) {
			return fmt.Errorf("tasks: find active task: %w", err)
		}
		attempts, idle := t.Attempts, t.IdleRetries
		if auto {
			idle++
		} else {
			attempts, idle = 0, 0
		}
		now := ms(s.now())
		if _, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'pending', priority = ?, boost = 0, bumped = 0, attempts = ?, idle_retries = ?, "+
			"run_after = ?, retry_at = NULL, started_at = NULL, finished_at = NULL WHERE id = ?", int(p), attempts, idle, now, id); err != nil {
			return fmt.Errorf("tasks: retry task: %w", err)
		}
		if t.JobID != "" {
			if _, err := s.exec(ctx, tx, "UPDATE jobs SET tasks_failed = tasks_failed - 1 WHERE id = ?", t.JobID); err != nil {
				return fmt.Errorf("tasks: count failed: %w", err)
			}
		}
		requeued = true
		return nil
	})
	return requeued, err
}

// StopRetry clears a failed task's scheduled retry, for one the scheduler
// cannot requeue (its job ended).
func (s *Store) StopRetry(ctx context.Context, id string) error {
	if _, err := s.exec(ctx, s.db, "UPDATE tasks SET retry_at = NULL WHERE id = ? AND state = 'failed'", id); err != nil {
		return fmt.Errorf("tasks: stop retry: %w", err)
	}
	return nil
}

// DueRetries returns failed tasks whose retry_at has passed, oldest first, for
// RetryFailed at idle. limit <= 0 means no limit.
func (s *Store) DueRetries(ctx context.Context, limit int) ([]Task, error) {
	query := "SELECT " + taskCols + " FROM tasks WHERE state = 'failed' AND retry_at IS NOT NULL AND retry_at <= ? ORDER BY retry_at, id"
	args := []any{ms(s.now())}
	if limit > 0 {
		query += " LIMIT ?"
		args = append(args, limit)
	}
	return s.queryTasks(ctx, query, args...)
}

// NextRetry returns the earliest retry_at among failed tasks.
func (s *Store) NextRetry(ctx context.Context) (time.Time, bool, error) {
	var at sql.NullInt64
	err := s.db.QueryRowContext(ctx, s.q("SELECT MIN(retry_at) FROM tasks WHERE state = 'failed' AND retry_at IS NOT NULL")).Scan(&at)
	if err != nil {
		return time.Time{}, false, fmt.Errorf("tasks: next retry: %w", err)
	}
	return fromMs(at), at.Valid, nil
}

func placeholders(n int) string {
	b := make([]byte, 0, n*3)
	for i := 0; i < n; i++ {
		if i > 0 {
			b = append(b, ',', ' ')
		}
		b = append(b, '?')
	}
	return string(b)
}
