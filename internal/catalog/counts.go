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
	Episodes  int
	Files     int // video_files with removed_at IS NULL
	Unprobed  int // live files with probed_at IS NULL
	Unmatched int // movies plus series with match_status = 'unmatched'
}

// LibraryCounts returns one row per library, in ListLibraries order, including
// libraries with no items. The result is never nil.
func (s *Store) LibraryCounts(ctx context.Context) ([]LibraryCounts, error) {
	rows, err := s.conn.QueryContext(ctx, `SELECT l.id,
		(SELECT COUNT(*) FROM movies m WHERE m.library_id = l.id),
		(SELECT COUNT(*) FROM series sr WHERE sr.library_id = l.id),
		(SELECT COUNT(*) FROM episodes e JOIN series sr ON sr.id = e.series_id
			WHERE sr.library_id = l.id),
		(SELECT COUNT(*) FROM video_files f
			WHERE f.library_id = l.id AND f.removed_at IS NULL),
		(SELECT COUNT(*) FROM video_files f
			WHERE f.library_id = l.id AND f.removed_at IS NULL AND f.probed_at IS NULL),
		(SELECT COUNT(*) FROM movies m
			WHERE m.library_id = l.id AND m.match_status = 'unmatched')
		+ (SELECT COUNT(*) FROM series sr
			WHERE sr.library_id = l.id AND sr.match_status = 'unmatched')
		FROM libraries l ORDER BY l.name`)
	if err != nil {
		return nil, fmt.Errorf("catalog: library counts: %w", err)
	}
	defer rows.Close()

	out := []LibraryCounts{}
	for rows.Next() {
		var c LibraryCounts
		if err := rows.Scan(&c.LibraryID, &c.Movies, &c.Series, &c.Episodes,
			&c.Files, &c.Unprobed, &c.Unmatched); err != nil {
			return nil, fmt.Errorf("catalog: library counts: %w", err)
		}
		out = append(out, c)
	}
	return out, rows.Err()
}
