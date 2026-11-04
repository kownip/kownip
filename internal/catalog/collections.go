package catalog

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
)

// CollectionMember is a movie in a collection, as the collection detail lists it.
type CollectionMember struct {
	ID          string
	Title       string
	Year        int
	ReleaseDate string
}

const collectionCols = "c.id, c.library_id, c.provider, c.provider_id, c.name, c.overview, c.poster_url, c.backdrop_url, " +
	"(SELECT COUNT(*) FROM movies m WHERE m.collection_id = c.id)"

func scanCollection(row interface{ Scan(...any) error }) (Collection, error) {
	var (
		c                          Collection
		overview, poster, backdrop sql.NullString
	)
	if err := row.Scan(&c.ID, &c.LibraryID, &c.Provider, &c.ProviderID, &c.Name, &overview, &poster, &backdrop, &c.ItemCount); err != nil {
		return Collection{}, err
	}
	c.Overview, c.PosterURL, c.BackdropURL = overview.String, poster.String, backdrop.String
	return c, nil
}

// CollectionByID returns the collection with the given id, or ErrNotFound.
func (s *Store) CollectionByID(ctx context.Context, id string) (Collection, error) {
	row := s.conn.QueryRowContext(ctx, s.q("SELECT "+collectionCols+" FROM collections c WHERE c.id = ?"), id)
	c, err := scanCollection(row)
	if errors.Is(err, sql.ErrNoRows) {
		return Collection{}, ErrNotFound
	}
	if err != nil {
		return Collection{}, fmt.Errorf("catalog: collection by id: %w", err)
	}
	return c, nil
}

// CollectionMembers returns the movies of collection id in release-date order,
// oldest first. Movies without a release date come last.
func (s *Store) CollectionMembers(ctx context.Context, id string) ([]CollectionMember, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT m.id, m.title, m.year, m.release_date FROM movies m
		WHERE m.collection_id = ? ORDER BY (m.release_date IS NULL), m.release_date, m.year, m.id`), id)
	if err != nil {
		return nil, fmt.Errorf("catalog: collection members: %w", err)
	}
	defer rows.Close()
	out := []CollectionMember{}
	for rows.Next() {
		var (
			m       CollectionMember
			year    sql.NullInt64
			release sql.NullString
		)
		if err := rows.Scan(&m.ID, &m.Title, &year, &release); err != nil {
			return nil, fmt.Errorf("catalog: scan collection member: %w", err)
		}
		m.Year, m.ReleaseDate = int(year.Int64), release.String
		out = append(out, m)
	}
	return out, rows.Err()
}

// CollectionsPage returns up to limit collections of libraryID that hold at
// least minItems movies, ordered by name then id. afterName and afterID are the
// last collection of the previous page; both empty for the first page.
func (s *Store) CollectionsPage(ctx context.Context, libraryID string, minItems int, afterName, afterID string, limit int) ([]Collection, error) {
	query := s.q("SELECT " + collectionCols + ` FROM collections c
		WHERE c.library_id = ? AND (SELECT COUNT(*) FROM movies m WHERE m.collection_id = c.id) >= ?
		AND (c.name > ? OR (c.name = ? AND c.id > ?))
		ORDER BY c.name, c.id LIMIT ?`)
	rows, err := s.conn.QueryContext(ctx, query, libraryID, minItems, afterName, afterName, afterID, limit)
	if err != nil {
		return nil, fmt.Errorf("catalog: collections page: %w", err)
	}
	defer rows.Close()
	out := []Collection{}
	for rows.Next() {
		c, err := scanCollection(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: scan collection: %w", err)
		}
		out = append(out, c)
	}
	return out, rows.Err()
}

// CollectionsAcross is CollectionsPage over several libraries: the collections
// of the libraries in libraryIDs, or of every library when all is true. The
// library filter is part of the query, so a page never holds a collection the
// caller may not see.
func (s *Store) CollectionsAcross(ctx context.Context, libraryIDs []string, all bool, minItems int, afterName, afterID string, limit int) ([]Collection, error) {
	where := "1 = 1"
	args := []any{}
	if !all {
		if len(libraryIDs) == 0 {
			return []Collection{}, nil
		}
		marks := make([]string, len(libraryIDs))
		for i, id := range libraryIDs {
			marks[i] = "?"
			args = append(args, id)
		}
		where = "c.library_id IN (" + strings.Join(marks, ", ") + ")"
	}
	args = append(args, minItems, afterName, afterName, afterID, limit)
	query := s.q("SELECT " + collectionCols + ` FROM collections c
		WHERE ` + where + ` AND (SELECT COUNT(*) FROM movies m WHERE m.collection_id = c.id) >= ?
		AND (c.name > ? OR (c.name = ? AND c.id > ?))
		ORDER BY c.name, c.id LIMIT ?`)
	rows, err := s.conn.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: collections across libraries: %w", err)
	}
	defer rows.Close()
	out := []Collection{}
	for rows.Next() {
		c, err := scanCollection(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: scan collection: %w", err)
		}
		out = append(out, c)
	}
	return out, rows.Err()
}
