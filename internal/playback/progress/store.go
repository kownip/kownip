// Package progress stores and serves per-user watch progress: the resume
// position of an item, whether it has been watched, and the continue-watching
// list.
package progress

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"

	mossdb "github.com/kownip/moss/internal/platform/db"
)

// Owner kinds stored in watch_progress. Only movies are served through HTTP
// today; episodes use the same table.
const (
	KindMovie   = "movie"
	KindEpisode = "episode"
)

// ErrNotFound is returned by Get when no progress is stored for an item.
var ErrNotFound = errors.New("progress not found")

// Entry is one stored progress row.
type Entry struct {
	UserID      string
	OwnerKind   string
	OwnerID     string
	VideoFileID string
	PositionMS  int64
	DurationMS  int64
	Watched     bool
	UpdatedAt   time.Time
}

// Store reads and writes the watch_progress table.
type Store struct {
	conn *sql.DB
	now  func() time.Time
}

// NewStore builds a Store. now may be nil, which uses time.Now.
func NewStore(database *sql.DB, now func() time.Time) *Store {
	if now == nil {
		now = time.Now
	}
	return &Store{conn: database, now: now}
}

func (s *Store) q(query string) string { return mossdb.Rebind(s.conn, query) }

// Upsert stores e, replacing any progress already saved for the same user,
// kind and item. UpdatedAt is stamped from the store clock.
func (s *Store) Upsert(ctx context.Context, e Entry) error {
	e.UpdatedAt = s.now()
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("progress: begin upsert: %w", err)
	}
	defer tx.Rollback()
	_, err = tx.ExecContext(ctx, s.q(`INSERT INTO watch_progress
		(user_id, owner_kind, owner_id, video_file_id, position_ms, duration_ms, watched, updated_at)
		VALUES (?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT (user_id, owner_kind, owner_id) DO UPDATE SET
			video_file_id = excluded.video_file_id,
			position_ms = excluded.position_ms,
			duration_ms = excluded.duration_ms,
			watched = excluded.watched,
			updated_at = excluded.updated_at`),
		e.UserID, e.OwnerKind, e.OwnerID, nullString(e.VideoFileID), e.PositionMS,
		e.DurationMS, e.Watched, e.UpdatedAt.UnixMilli())
	if err != nil {
		return fmt.Errorf("progress: upsert: %w", err)
	}
	if err := s.bumpRevision(ctx, tx, e.UserID); err != nil {
		return err
	}
	return tx.Commit()
}

func (s *Store) bumpRevision(ctx context.Context, tx *sql.Tx, user string) error {
	_, err := tx.ExecContext(ctx, s.q(`INSERT INTO progress_revisions (user_id, revision) VALUES (?, 1)
		ON CONFLICT (user_id) DO UPDATE SET revision = progress_revisions.revision + 1`), user)
	if err != nil {
		return fmt.Errorf("progress: update revision: %w", err)
	}
	return nil
}

func (s *Store) revision(ctx context.Context, user string) (int64, error) {
	var revision int64
	err := s.conn.QueryRowContext(ctx, s.q(`SELECT revision FROM progress_revisions WHERE user_id = ?`), user).Scan(&revision)
	if errors.Is(err, sql.ErrNoRows) {
		return 0, nil
	}
	if err != nil {
		return 0, fmt.Errorf("progress: get revision: %w", err)
	}
	return revision, nil
}

// Get returns the stored progress for one item, or ErrNotFound.
func (s *Store) Get(ctx context.Context, user, kind, id string) (Entry, error) {
	e, err := scanEntry(s.conn.QueryRowContext(ctx, s.q(`SELECT
		user_id, owner_kind, owner_id, video_file_id, position_ms, duration_ms, watched, updated_at
		FROM watch_progress WHERE user_id = ? AND owner_kind = ? AND owner_id = ?`), user, kind, id))
	if errors.Is(err, sql.ErrNoRows) {
		return Entry{}, ErrNotFound
	}
	if err != nil {
		return Entry{}, fmt.Errorf("progress: get: %w", err)
	}
	return e, nil
}

// Delete forgets the progress for one item. It is idempotent.
func (s *Store) Delete(ctx context.Context, user, kind, id string) error {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("progress: begin delete: %w", err)
	}
	defer tx.Rollback()
	result, err := tx.ExecContext(ctx, s.q(`DELETE FROM watch_progress
		WHERE user_id = ? AND owner_kind = ? AND owner_id = ?`), user, kind, id)
	if err != nil {
		return fmt.Errorf("progress: delete: %w", err)
	}
	n, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if n > 0 {
		if err := s.bumpRevision(ctx, tx, user); err != nil {
			return err
		}
	}
	return tx.Commit()
}

// ownerBatch bounds the ids sent in one IN list.
const ownerBatch = 500

// ListForOwners returns the stored progress of the given items of one kind,
// in no particular order. Items without progress are left out.
func (s *Store) ListForOwners(ctx context.Context, user, kind string, ids []string) ([]Entry, error) {
	var out []Entry
	for start := 0; start < len(ids); start += ownerBatch {
		batch := ids[start:min(start+ownerBatch, len(ids))]
		args := make([]any, 0, len(batch)+2)
		args = append(args, user, kind)
		marks := make([]string, len(batch))
		for i, id := range batch {
			args = append(args, id)
			marks[i] = "?"
		}
		rows, err := s.conn.QueryContext(ctx, s.q(`SELECT
			user_id, owner_kind, owner_id, video_file_id, position_ms, duration_ms, watched, updated_at
			FROM watch_progress
			WHERE user_id = ? AND owner_kind = ? AND owner_id IN (`+strings.Join(marks, ", ")+`)`), args...)
		if err != nil {
			return nil, fmt.Errorf("progress: list for owners: %w", err)
		}
		for rows.Next() {
			e, err := scanEntry(rows)
			if err != nil {
				rows.Close()
				return nil, fmt.Errorf("progress: list for owners: %w", err)
			}
			out = append(out, e)
		}
		err = rows.Err()
		rows.Close()
		if err != nil {
			return nil, fmt.Errorf("progress: list for owners: %w", err)
		}
	}
	return out, nil
}

// ListContinue returns unwatched entries with a non-zero position, newest
// first.
func (s *Store) ListContinue(ctx context.Context, user string, limit int) ([]Entry, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT
		user_id, owner_kind, owner_id, video_file_id, position_ms, duration_ms, watched, updated_at
		FROM watch_progress
		WHERE user_id = ? AND watched = FALSE AND position_ms > 0
		ORDER BY updated_at DESC, owner_id
		LIMIT ?`), user, limit)
	if err != nil {
		return nil, fmt.Errorf("progress: list continue: %w", err)
	}
	defer rows.Close()

	out := make([]Entry, 0)
	for rows.Next() {
		e, err := scanEntry(rows)
		if err != nil {
			return nil, fmt.Errorf("progress: list continue: %w", err)
		}
		out = append(out, e)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("progress: list continue: %w", err)
	}
	return out, nil
}

func scanEntry(row interface{ Scan(...any) error }) (Entry, error) {
	var (
		e         Entry
		videoFile sql.NullString
		updatedAt int64
	)
	if err := row.Scan(&e.UserID, &e.OwnerKind, &e.OwnerID, &videoFile, &e.PositionMS,
		&e.DurationMS, &e.Watched, &updatedAt); err != nil {
		return Entry{}, err
	}
	e.VideoFileID = videoFile.String
	e.UpdatedAt = time.UnixMilli(updatedAt)
	return e, nil
}

func nullString(s string) any {
	if s == "" {
		return nil
	}
	return s
}
