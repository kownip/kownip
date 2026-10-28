package catalog

import (
	"context"
	"fmt"
)

// LibraryCounts holds item counts for one library.
type LibraryCounts struct {
	LibraryID string
	Movies    int // movies in a movie library, 0 otherwise
	Series    int
	Seasons   int
	Episodes  int
	Files     int   // video_files with removed_at IS NULL
	Unprobed  int   // live files with probed_at IS NULL
	Unmatched int   // movies plus series with match_status = 'unmatched'
	SizeBytes int64 // live files' sizes added up
}

// libraryCountsSQL is one query for every library, so a list request needs no
// per-library round trip. Callers append an optional WHERE and ORDER BY.
const libraryCountsSQL = `SELECT l.id,
	(SELECT COUNT(*) FROM movies m WHERE m.library_id = l.id),
	(SELECT COUNT(*) FROM series sr WHERE sr.library_id = l.id),
	(SELECT COUNT(*) FROM seasons se JOIN series sr ON sr.id = se.series_id
		WHERE sr.library_id = l.id),
	(SELECT COUNT(*) FROM episodes e JOIN series sr ON sr.id = e.series_id
		WHERE sr.library_id = l.id),
	(SELECT COUNT(*) FROM video_files f
		WHERE f.library_id = l.id AND f.removed_at IS NULL),
	(SELECT COUNT(*) FROM video_files f
		WHERE f.library_id = l.id AND f.removed_at IS NULL AND f.probed_at IS NULL),
	(SELECT COUNT(*) FROM movies m
		WHERE m.library_id = l.id AND m.match_status = 'unmatched')
	+ (SELECT COUNT(*) FROM series sr
		WHERE sr.library_id = l.id AND sr.match_status = 'unmatched'),
	(SELECT COALESCE(SUM(f.size), 0) FROM video_files f
		WHERE f.library_id = l.id AND f.removed_at IS NULL)
	FROM libraries l`

// LibraryCounts returns one row per library, in ListLibraries order, including
// libraries with no items. The result is never nil.
func (s *Store) LibraryCounts(ctx context.Context) ([]LibraryCounts, error) {
	return s.libraryCounts(ctx, "", nil)
}

// LibraryCountsFor returns the counts row for one library. It returns
// ErrNotFound when the library does not exist.
func (s *Store) LibraryCountsFor(ctx context.Context, id string) (LibraryCounts, error) {
	rows, err := s.libraryCounts(ctx, " WHERE l.id = ?", []any{id})
	if err != nil {
		return LibraryCounts{}, err
	}
	if len(rows) == 0 {
		return LibraryCounts{}, ErrNotFound
	}
	return rows[0], nil
}

func (s *Store) libraryCounts(ctx context.Context, where string, args []any) ([]LibraryCounts, error) {
	rows, err := s.conn.QueryContext(ctx, libraryCountsSQL+where+" ORDER BY l.name", args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: library counts: %w", err)
	}
	defer rows.Close()

	out := []LibraryCounts{}
	for rows.Next() {
		var c LibraryCounts
		if err := rows.Scan(&c.LibraryID, &c.Movies, &c.Series, &c.Seasons,
			&c.Episodes, &c.Files, &c.Unprobed, &c.Unmatched, &c.SizeBytes); err != nil {
			return nil, fmt.Errorf("catalog: library counts: %w", err)
		}
		out = append(out, c)
	}
	return out, rows.Err()
}
