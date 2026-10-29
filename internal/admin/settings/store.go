// Package settings serves the runtime settings API: it lists every MOSS_*
// setting with the value in effect, and changes the writable ones without a
// restart. Stored values live in the settings table and beat the environment,
// which beats the default.
package settings

import (
	"context"
	"database/sql"
	"fmt"
	"sort"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

// Store keeps the settings changed through the API. A stored row beats the
// matching environment variable.
type Store struct {
	db *sql.DB
}

// NewStore returns a Store over database.
func NewStore(database *sql.DB) *Store { return &Store{db: database} }

// All returns every stored setting, keyed by environment variable name.
func (s *Store) All(ctx context.Context) (map[string]string, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT key, value FROM settings")
	if err != nil {
		return nil, fmt.Errorf("settings: list stored values: %w", err)
	}
	defer rows.Close()

	out := map[string]string{}
	for rows.Next() {
		var key, value string
		if err := rows.Scan(&key, &value); err != nil {
			return nil, fmt.Errorf("settings: scan stored value: %w", err)
		}
		out[key] = value
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("settings: list stored values: %w", err)
	}
	return out, nil
}

// Apply stores set and removes remove in one transaction, so a patch is
// all-or-nothing even if the database fails midway.
func (s *Store) Apply(ctx context.Context, set map[string]string, remove []string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("settings: begin patch: %w", err)
	}
	defer tx.Rollback()

	upsert := db.Rebind(s.db, "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) "+
		"ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at")
	now := time.Now().UnixMilli()
	keys := make([]string, 0, len(set))
	for key := range set {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	for _, key := range keys {
		if _, err := tx.ExecContext(ctx, upsert, key, set[key], now); err != nil {
			return fmt.Errorf("settings: store %s: %w", key, err)
		}
	}

	deleteStmt := db.Rebind(s.db, "DELETE FROM settings WHERE key = ?")
	for _, key := range remove {
		if _, err := tx.ExecContext(ctx, deleteStmt, key); err != nil {
			return fmt.Errorf("settings: reset %s: %w", key, err)
		}
	}

	if err := tx.Commit(); err != nil {
		return fmt.Errorf("settings: commit patch: %w", err)
	}
	return nil
}
