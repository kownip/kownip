package catalog

import (
	"context"
	"database/sql"
	"fmt"
	"strings"
)

// LibraryStamp is a library's updated_at. It moves on every change a title list
// can show, so the stamps of the libraries a user may see say whether a cached
// list is still current.
type LibraryStamp struct {
	ID        string
	UpdatedAt int64 // epoch milliseconds
}

// execer is the part of *sql.DB and *sql.Tx the writes need.
type execer interface {
	ExecContext(ctx context.Context, query string, args ...any) (sql.Result, error)
}

// touchExpr moves a stamp to now, or one past the stored value when the clock
// has not moved past it, so a library's stamp never repeats. Its two
// placeholders are the time; the library id comes after.
const touchExpr = "updated_at = CASE WHEN updated_at >= ? THEN updated_at + 1 ELSE ? END"

// touchLibrary moves libraryID's stamp.
func (s *Store) touchLibrary(ctx context.Context, ex execer, libraryID string) error {
	now := s.now().UnixMilli()
	if _, err := ex.ExecContext(ctx, s.q("UPDATE libraries SET "+touchExpr+" WHERE id = ?"), now, now, libraryID); err != nil {
		return fmt.Errorf("catalog: touch library: %w", err)
	}
	return nil
}

// touchRowLibrary moves the stamp of the library that holds row id of table
// (movies, series or video_files). table is a fixed name from this package.
func (s *Store) touchRowLibrary(ctx context.Context, ex execer, table, id string) error {
	now := s.now().UnixMilli()
	query := "UPDATE libraries SET " + touchExpr + " WHERE id = (SELECT library_id FROM " + table + " WHERE id = ?)"
	if _, err := ex.ExecContext(ctx, s.q(query), now, now, id); err != nil {
		return fmt.Errorf("catalog: touch library: %w", err)
	}
	return nil
}

// LibraryStamps returns the stamps of the libraries in ids, or of every library
// when all is true, ordered by id. A request with no libraries returns none.
func (s *Store) LibraryStamps(ctx context.Context, all bool, ids []string) ([]LibraryStamp, error) {
	query := "SELECT id, updated_at FROM libraries"
	var args []any
	if !all {
		if len(ids) == 0 {
			return nil, nil
		}
		query += " WHERE id IN (" + strings.TrimSuffix(strings.Repeat("?, ", len(ids)), ", ") + ")"
		for _, id := range ids {
			args = append(args, id)
		}
	}
	rows, err := s.conn.QueryContext(ctx, s.q(query+" ORDER BY id"), args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: library stamps: %w", err)
	}
	defer rows.Close()
	var out []LibraryStamp
	for rows.Next() {
		var st LibraryStamp
		if err := rows.Scan(&st.ID, &st.UpdatedAt); err != nil {
			return nil, fmt.Errorf("catalog: library stamps: %w", err)
		}
		out = append(out, st)
	}
	return out, rows.Err()
}
