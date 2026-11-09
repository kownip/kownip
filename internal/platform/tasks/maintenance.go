package tasks

import (
	"context"
	"database/sql"
	"fmt"
	"math"
	"strings"
	"time"
)

// Recover runs at startup, before the dispatcher: running tasks go back to
// pending (handlers must be safe to run twice), except those of a canceled or
// failed job, which are canceled; and paused jobs resume, because pause does
// not survive a restart. Attempts are unchanged.
func (s *Store) Recover(ctx context.Context) (RecoveryResult, error) {
	var r RecoveryResult
	err := s.inTx(ctx, "recover", func(tx *sql.Tx) error {
		n, err := s.exec(ctx, tx, "UPDATE tasks SET state = 'canceled', finished_at = ? WHERE state = 'running' AND job_id IN "+
			"(SELECT id FROM jobs WHERE state IN "+deadJobSQL+")", ms(s.now()))
		if err != nil {
			return fmt.Errorf("tasks: recover canceled: %w", err)
		}
		r.Canceled = int(n)
		if n, err = s.exec(ctx, tx, "UPDATE tasks SET state = 'pending', started_at = NULL WHERE state = 'running'"); err != nil {
			return fmt.Errorf("tasks: recover running: %w", err)
		}
		r.Requeued = int(n)
		if n, err = s.exec(ctx, tx, "UPDATE jobs SET state = CASE WHEN started_at IS NULL THEN 'queued' ELSE 'running' END WHERE state = 'paused'"); err != nil {
			return fmt.Errorf("tasks: recover paused: %w", err)
		}
		r.Resumed = int(n)
		return nil
	})
	return r, err
}

// Prune applies the history rules (Q3, Q4). A finished job (completed,
// failed, canceled) is deleted with its stored tasks and log when it is
// outside the newest KeepJobs or finished more than MaxAge ago. Active jobs
// are never touched. Finished standalone tasks (failed with no retry
// scheduled, or canceled) older than MaxAge go too, and log lines older than
// LogMaxAge are deleted from every job.
func (s *Store) Prune(ctx context.Context, p PrunePolicy) (PruneResult, error) {
	var r PruneResult
	err := s.inTx(ctx, "prune", func(tx *sql.Tx) error {
		doomed := map[string]bool{}
		collect := func(query string, args ...any) error {
			rows, err := tx.QueryContext(ctx, s.q(query), args...)
			if err != nil {
				return fmt.Errorf("tasks: select jobs to prune: %w", err)
			}
			defer rows.Close()
			for rows.Next() {
				var id string
				if err := rows.Scan(&id); err != nil {
					return err
				}
				doomed[id] = true
			}
			return rows.Err()
		}
		const finished = "state NOT IN " + activeJobSQL
		const finishedAt = "COALESCE(finished_at, created_at)"
		now := s.now()
		if p.KeepJobs > 0 {
			if err := collect("SELECT id FROM jobs WHERE "+finished+" ORDER BY "+finishedAt+" DESC, id DESC LIMIT ? OFFSET ?",
				math.MaxInt32, p.KeepJobs); err != nil {
				return err
			}
		}
		if p.MaxAge > 0 {
			if err := collect("SELECT id FROM jobs WHERE "+finished+" AND "+finishedAt+" < ?", ms(now.Add(-p.MaxAge))); err != nil {
				return err
			}
		}
		ids := make([]string, 0, len(doomed))
		for id := range doomed {
			ids = append(ids, id)
		}
		for len(ids) > 0 {
			chunk := ids
			if len(chunk) > 500 {
				chunk = chunk[:500]
			}
			ids = ids[len(chunk):]
			args := make([]any, len(chunk))
			for i, id := range chunk {
				args[i] = id
			}
			in := " WHERE job_id IN (" + placeholders(len(chunk)) + ")"
			n, err := s.exec(ctx, tx, "DELETE FROM job_logs"+in, args...)
			if err != nil {
				return fmt.Errorf("tasks: prune logs: %w", err)
			}
			r.Logs += int(n)
			if n, err = s.exec(ctx, tx, "DELETE FROM tasks"+in, args...); err != nil {
				return fmt.Errorf("tasks: prune tasks: %w", err)
			}
			r.Tasks += int(n)
			if n, err = s.exec(ctx, tx, "DELETE FROM jobs WHERE id IN ("+placeholders(len(chunk))+")", args...); err != nil {
				return fmt.Errorf("tasks: prune jobs: %w", err)
			}
			r.Jobs += int(n)
		}
		if p.MaxAge > 0 {
			n, err := s.exec(ctx, tx, "DELETE FROM tasks WHERE job_id IS NULL AND retry_at IS NULL AND state IN ('failed', 'canceled') "+
				"AND finished_at < ?", ms(now.Add(-p.MaxAge)))
			if err != nil {
				return fmt.Errorf("tasks: prune standalone tasks: %w", err)
			}
			r.Tasks += int(n)
		}
		if p.LogMaxAge > 0 {
			n, err := s.exec(ctx, tx, "DELETE FROM job_logs WHERE at < ?", ms(now.Add(-p.LogMaxAge)))
			if err != nil {
				return fmt.Errorf("tasks: prune old logs: %w", err)
			}
			r.Logs += int(n)
		}
		return nil
	})
	return r, err
}

// AppendLogs stores lines at the end of a job's log, assigning Seq, then
// trims the log to the newest keep lines (keep <= 0 means no cap). It is
// meant for a single writer per job, the batched log writer.
func (s *Store) AppendLogs(ctx context.Context, jobID string, lines []LogLine, keep int) error {
	if len(lines) == 0 {
		return nil
	}
	return s.inTx(ctx, "append logs", func(tx *sql.Tx) error {
		var last int64
		if err := tx.QueryRowContext(ctx, s.q("SELECT COALESCE(MAX(seq), 0) FROM job_logs WHERE job_id = ?"), jobID).Scan(&last); err != nil {
			return fmt.Errorf("tasks: next log seq: %w", err)
		}
		// Bound the number of parameters for SQLite and reduce round trips while
		// holding the scheduler transaction lock.
		const batchSize = 100
		for start := 0; start < len(lines); start += batchSize {
			end := min(start+batchSize, len(lines))
			args := make([]any, 0, (end-start)*6)
			for _, l := range lines[start:end] {
				last++
				at := l.At
				if at.IsZero() {
					at = s.now()
				}
				args = append(args, jobID, last, ms(at), l.Level, l.Message, jsonOrNil(l.Attrs))
			}
			values := strings.TrimSuffix(strings.Repeat("(?, ?, ?, ?, ?, ?),", end-start), ",")
			if _, err := s.exec(ctx, tx, "INSERT INTO job_logs (job_id, seq, at, level, message, attrs) VALUES "+values, args...); err != nil {
				return fmt.Errorf("tasks: append log: %w", err)
			}
		}
		if keep > 0 {
			if _, err := s.exec(ctx, tx, "DELETE FROM job_logs WHERE job_id = ? AND seq <= ?", jobID, last-int64(keep)); err != nil {
				return fmt.Errorf("tasks: trim logs: %w", err)
			}
		}
		return nil
	})
}

// JobLogs returns a job's log lines with Seq above after, oldest first.
// limit <= 0 means no limit.
func (s *Store) JobLogs(ctx context.Context, jobID string, after int64, limit int) ([]LogLine, error) {
	query := "SELECT seq, at, level, message, attrs FROM job_logs WHERE job_id = ? AND seq > ? ORDER BY seq"
	args := []any{jobID, after}
	if limit > 0 {
		query += " LIMIT ?"
		args = append(args, limit)
	}
	rows, err := s.db.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("tasks: job logs: %w", err)
	}
	defer rows.Close()
	var out []LogLine
	for rows.Next() {
		var (
			l     LogLine
			at    int64
			attrs sql.NullString
		)
		if err := rows.Scan(&l.Seq, &at, &l.Level, &l.Message, &attrs); err != nil {
			return nil, fmt.Errorf("tasks: scan log: %w", err)
		}
		l.At, l.Attrs = time.UnixMilli(at), rawJSON(attrs)
		out = append(out, l)
	}
	return out, rows.Err()
}
