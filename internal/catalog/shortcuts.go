package catalog

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"time"
)

// Shortcut is a user's saved title filter, shown with every row (KOW request
// 24). Filter is the JSON of the title filter parameters; the HTTP layer checks
// it. Only the user who owns a shortcut can read or change it.
type Shortcut struct {
	ID        string
	UserID    string
	Name      string
	Filter    []byte // a JSON object
	Pinned    bool
	Position  int
	CreatedAt time.Time
	UpdatedAt time.Time
}

const shortcutCols = "id, user_id, name, filter, pinned, position, created_at, updated_at"

func scanShortcut(row scanner) (Shortcut, error) {
	var (
		sc               Shortcut
		filter           string
		created, updated int64
	)
	if err := row.Scan(&sc.ID, &sc.UserID, &sc.Name, &filter, &sc.Pinned, &sc.Position, &created, &updated); err != nil {
		return Shortcut{}, err
	}
	sc.Filter = []byte(filter)
	sc.CreatedAt = time.UnixMilli(created)
	sc.UpdatedAt = time.UnixMilli(updated)
	return sc, nil
}

// ListShortcuts returns the user's shortcuts in position order, then id.
func (s *Store) ListShortcuts(ctx context.Context, userID string) ([]Shortcut, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+shortcutCols+" FROM shortcuts WHERE user_id = ? ORDER BY position, id"), userID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list shortcuts: %w", err)
	}
	defer rows.Close()
	var out []Shortcut
	for rows.Next() {
		sc, err := scanShortcut(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list shortcuts: %w", err)
		}
		out = append(out, sc)
	}
	return out, rows.Err()
}

// GetShortcut returns the user's shortcut id, or ErrNotFound. Another user's
// shortcut is ErrNotFound too.
func (s *Store) GetShortcut(ctx context.Context, userID, id string) (Shortcut, error) {
	sc, err := scanShortcut(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+shortcutCols+" FROM shortcuts WHERE id = ? AND user_id = ?"), id, userID))
	if errors.Is(err, sql.ErrNoRows) {
		return Shortcut{}, ErrNotFound
	}
	if err != nil {
		return Shortcut{}, fmt.Errorf("catalog: get shortcut: %w", err)
	}
	return sc, nil
}

// CreateShortcut inserts sc for its user, filling ID and the timestamps.
func (s *Store) CreateShortcut(ctx context.Context, sc *Shortcut) error {
	sc.ID = newID()
	sc.CreatedAt = s.now()
	sc.UpdatedAt = sc.CreatedAt
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO shortcuts (`+shortcutCols+`)
		VALUES (?, ?, ?, ?, ?, ?, ?, ?)`),
		sc.ID, sc.UserID, sc.Name, string(sc.Filter), sc.Pinned, sc.Position,
		sc.CreatedAt.UnixMilli(), sc.UpdatedAt.UnixMilli())
	if err != nil {
		return fmt.Errorf("catalog: create shortcut: %w", err)
	}
	return nil
}

// SaveShortcut writes the name, filter, pin and position of sc, which must be
// one GetShortcut returned. It is ErrNotFound when the shortcut has gone.
func (s *Store) SaveShortcut(ctx context.Context, sc *Shortcut) error {
	sc.UpdatedAt = s.now()
	res, err := s.conn.ExecContext(ctx, s.q(`UPDATE shortcuts SET name = ?, filter = ?, pinned = ?,
		position = ?, updated_at = ? WHERE id = ? AND user_id = ?`),
		sc.Name, string(sc.Filter), sc.Pinned, sc.Position, sc.UpdatedAt.UnixMilli(), sc.ID, sc.UserID)
	if err != nil {
		return fmt.Errorf("catalog: save shortcut: %w", err)
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return ErrNotFound
	}
	return nil
}

// DeleteShortcut removes the user's shortcut id. It is ErrNotFound when there is
// no such shortcut for the user.
func (s *Store) DeleteShortcut(ctx context.Context, userID, id string) error {
	res, err := s.conn.ExecContext(ctx, s.q("DELETE FROM shortcuts WHERE id = ? AND user_id = ?"), id, userID)
	if err != nil {
		return fmt.Errorf("catalog: delete shortcut: %w", err)
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return ErrNotFound
	}
	return nil
}
