package catalog

import (
	"context"
	"fmt"
	"strings"
)

// MovieCursor marks a position in the (sort_title, id) order.
type MovieCursor struct{ SortTitle, ID string }

// MovieQuery selects one page of a library's movies. The zero Search and a
// nil After mean no filter and the first page.
type MovieQuery struct {
	LibraryID string
	Search    string       // "" = no filter; see titleSearch
	After     *MovieCursor // nil = from the start; results are strictly after it
	Limit     int          // max rows returned
}

// MovieListing is a movie plus flags computed in the same query.
type MovieListing struct {
	Movie
	Playable  bool // at least one live (not removed) file has been probed
	HasPoster bool // a poster image record exists
}

// listingScanner appends the two flag columns to scanMovie's destinations, so
// the movie columns keep coming from scanMovie.
type listingScanner struct {
	row      scanner
	playable *bool
	poster   *bool
}

func (l listingScanner) Scan(dest ...any) error {
	return l.row.Scan(append(dest, l.playable, l.poster)...)
}

// ListMoviesPage returns one keyset page of movies that still have a live
// file, ordered by sort_title then id. Limit <= 0 returns no rows.
func (s *Store) ListMoviesPage(ctx context.Context, q MovieQuery) ([]MovieListing, error) {
	if q.Limit <= 0 {
		return nil, nil
	}
	query := "SELECT " + movieSelectCols + `,
		EXISTS (SELECT 1 FROM video_files f
			WHERE f.owner_kind = ? AND f.owner_id = movies.id AND f.removed_at IS NULL AND f.probed_at IS NOT NULL),
		EXISTS (SELECT 1 FROM images i
			WHERE i.owner_kind = ? AND i.owner_id = movies.id AND i.kind = ?)
		FROM movies
		WHERE library_id = ?
		  AND EXISTS (SELECT 1 FROM video_files f
			WHERE f.owner_kind = ? AND f.owner_id = movies.id AND f.removed_at IS NULL)`
	args := []any{OwnerMovie, OwnerMovie, ImagePoster, q.LibraryID, OwnerMovie}
	if q.Search != "" {
		clause, clauseArgs := s.titleSearch(OwnerMovie, q.LibraryID, q.Search)
		query += " AND " + clause
		args = append(args, clauseArgs...)
	}
	if q.After != nil {
		col := s.sortCol()
		query += " AND (" + col + " > ? OR (" + col + " = ? AND id > ?))"
		args = append(args, q.After.SortTitle, q.After.SortTitle, q.After.ID)
	}
	query += " ORDER BY " + s.sortCol() + ", id LIMIT ?"
	args = append(args, q.Limit)

	rows, err := s.conn.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: list movies page: %w", err)
	}
	defer rows.Close()
	var out []MovieListing
	for rows.Next() {
		var l MovieListing
		m, err := scanMovie(listingScanner{row: rows, playable: &l.Playable, poster: &l.HasPoster})
		if err != nil {
			return nil, fmt.Errorf("catalog: list movies page: %w", err)
		}
		l.Movie = m
		out = append(out, l)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list movies page: %w", err)
	}
	return out, nil
}

// titleSearch is the title filter of a page query. With a search index it is a
// token-prefix match on the index, which folds case and accents the same way
// on both drivers; without one it is the case-insensitive substring match.
func (s *Store) titleSearch(ownerKind, libraryID, search string) (string, []any) {
	if s.index != nil {
		sub, args := s.index.TitleMatch(ownerKind, libraryID, search)
		return "id IN (" + sub + ")", args
	}
	return `LOWER(title) LIKE ? ESCAPE '\'`, []any{"%" + escapeLike(strings.ToLower(search)) + "%"}
}

// escapeLike quotes the LIKE metacharacters so they match literally.
func escapeLike(s string) string {
	var b strings.Builder
	b.Grow(len(s) + 8)
	for _, r := range s {
		switch r {
		case '\\', '%', '_':
			b.WriteByte('\\')
		}
		b.WriteRune(r)
	}
	return b.String()
}

// ListMovieFiles returns the movie's live files ordered by rel_path.
func (s *Store) ListMovieFiles(ctx context.Context, movieID string) ([]VideoFile, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+fileCols+` FROM video_files
		WHERE owner_kind = ? AND owner_id = ? AND removed_at IS NULL ORDER BY rel_path`), OwnerMovie, movieID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list movie files: %w", err)
	}
	defer rows.Close()
	var out []VideoFile
	for rows.Next() {
		f, err := scanFile(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list movie files: %w", err)
		}
		out = append(out, f)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list movie files: %w", err)
	}
	return out, nil
}
