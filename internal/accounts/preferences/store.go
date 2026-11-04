// Package preferences keeps per-user preferences that follow a person across
// devices. moss stores each one as a JSON document and returns it as it was
// saved; the client that owns the document decides what is inside. The only
// checks are the key, the size and a version number, so a client can change a
// document's shape without a moss release.
package preferences

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"time"

	mossdb "github.com/kownip/moss/internal/platform/db"
)

// ErrNotFound is returned by Get when the user has stored nothing under a key.
var ErrNotFound = errors.New("preference not found")

// Entry is one stored preference.
type Entry struct {
	UserID    string
	Key       string
	Value     []byte
	UpdatedAt time.Time
}

// Store reads and writes the user_preferences table.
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

// Put stores value for the user and key, replacing what was there. UpdatedAt
// is stamped from the store clock.
func (s *Store) Put(ctx context.Context, userID, key string, value []byte) error {
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO user_preferences (user_id, key, value, updated_at)
		VALUES (?, ?, ?, ?)
		ON CONFLICT (user_id, key) DO UPDATE SET
			value = excluded.value,
			updated_at = excluded.updated_at`),
		userID, key, string(value), s.now().UnixMilli())
	if err != nil {
		return fmt.Errorf("preferences: put %s: %w", key, err)
	}
	return nil
}

// Get returns what the user stored under key, or ErrNotFound.
func (s *Store) Get(ctx context.Context, userID, key string) (Entry, error) {
	var (
		e       = Entry{UserID: userID, Key: key}
		value   string
		updated int64
	)
	err := s.conn.QueryRowContext(ctx, s.q(
		`SELECT value, updated_at FROM user_preferences WHERE user_id = ? AND key = ?`), userID, key,
	).Scan(&value, &updated)
	if errors.Is(err, sql.ErrNoRows) {
		return Entry{}, ErrNotFound
	}
	if err != nil {
		return Entry{}, fmt.Errorf("preferences: get %s: %w", key, err)
	}
	e.Value, e.UpdatedAt = []byte(value), time.UnixMilli(updated).UTC()
	return e, nil
}

// Delete removes what the user stored under key. Deleting nothing is not an
// error.
func (s *Store) Delete(ctx context.Context, userID, key string) error {
	if _, err := s.conn.ExecContext(ctx, s.q(
		`DELETE FROM user_preferences WHERE user_id = ? AND key = ?`), userID, key); err != nil {
		return fmt.Errorf("preferences: delete %s: %w", key, err)
	}
	return nil
}
