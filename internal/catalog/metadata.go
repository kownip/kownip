package catalog

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"
)

// ListMovies returns every movie of the library ordered by sort title, then id.
func (s *Store) ListMovies(ctx context.Context, libraryID string) ([]Movie, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+movieSelectCols+
		" FROM movies WHERE library_id = ? ORDER BY "+s.sortCol()+", id"), libraryID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list movies: %w", err)
	}
	defer rows.Close()
	var out []Movie
	for rows.Next() {
		m, err := scanMovie(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list movies: %w", err)
		}
		out = append(out, m)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list movies: %w", err)
	}
	return out, nil
}

// updateColumn pairs a movies column with the value taken from a MovieUpdate.
type updateColumn struct {
	name  string
	value func(u MovieUpdate) any
}

// movieUpdateColumns is the fixed list of provider-derived columns written by
// ApplyMovieMetadata. Column names never come from callers.
var movieUpdateColumns = []updateColumn{
	{"title", func(u MovieUpdate) any { return u.Title }},
	{"sort_title", func(u MovieUpdate) any { return u.SortTitle }},
	{"original_title", func(u MovieUpdate) any { return strOrNil(u.OriginalTitle) }},
	{"original_language", func(u MovieUpdate) any { return strOrNil(u.OriginalLanguage) }},
	{"year", func(u MovieUpdate) any { return intOrNil(u.Year) }},
	{"release_date", func(u MovieUpdate) any { return strOrNil(u.ReleaseDate) }},
	{"runtime_s", func(u MovieUpdate) any { return intOrNil(u.RuntimeS) }},
	{"status", func(u MovieUpdate) any { return strOrNil(u.Status) }},
	{"overview", func(u MovieUpdate) any { return strOrNil(u.Overview) }},
	{"tagline", func(u MovieUpdate) any { return strOrNil(u.Tagline) }},
	{"homepage", func(u MovieUpdate) any { return strOrNil(u.Homepage) }},
	{"content_rating", func(u MovieUpdate) any { return strOrNil(u.ContentRating) }},
	{"adult", func(u MovieUpdate) any { return u.Adult }},
	{"ratings", func(u MovieUpdate) any { return ratingsOrNil(u.Ratings) }},
	{"genres", func(u MovieUpdate) any { return listJSON(u.Genres) }},
	{"keywords", func(u MovieUpdate) any { return listJSON(u.Keywords) }},
	{"production_companies", func(u MovieUpdate) any { return listJSON(u.ProductionCompanies) }},
	{"production_countries", func(u MovieUpdate) any { return listJSON(u.ProductionCountries) }},
	{"spoken_languages", func(u MovieUpdate) any { return listJSON(u.SpokenLanguages) }},
	{"collection_name", func(u MovieUpdate) any { return strOrNil(u.CollectionName) }},
}

// ApplyMovieMetadata writes u over the movie's provider-derived columns except
// those named in its locked_fields, and stamps metadata_updated_at, updated_at
// and match_status.
func (s *Store) ApplyMovieMetadata(ctx context.Context, movieID string, u MovieUpdate) error {
	status := u.MatchStatus
	if status == "" {
		status = MatchMatched
	}
	if !validMatchStatus(status) {
		return fmt.Errorf("catalog: apply movie metadata: invalid match status %q", status)
	}
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("catalog: apply movie metadata: %w", err)
	}
	defer tx.Rollback()

	var lockedRaw sql.NullString
	err = tx.QueryRowContext(ctx, s.q("SELECT locked_fields FROM movies WHERE id = ?"), movieID).Scan(&lockedRaw)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return fmt.Errorf("catalog: apply movie metadata: %w", err)
	}
	locked, err := parseList(lockedRaw)
	if err != nil {
		return fmt.Errorf("catalog: apply movie metadata: locked fields: %w", err)
	}

	now := s.now().UnixMilli()
	sets := []string{"match_status = ?", "metadata_updated_at = ?", "updated_at = ?"}
	args := []any{status, now, now}
	for _, c := range movieUpdateColumns {
		if slices.Contains(locked, c.name) {
			continue
		}
		sets = append(sets, c.name+" = ?")
		args = append(args, c.value(u))
	}
	// The sort score follows ratings: a locked ratings field keeps its score.
	if !slices.Contains(locked, "ratings") {
		sets = append(sets, "rating = ?")
		args = append(args, ratingScore(u.Ratings))
	}
	// The collection follows collection_name: a locked name keeps its
	// collection too.
	if !slices.Contains(locked, "collection_name") {
		collectionID, err := upsertCollection(ctx, tx, s, movieID, u.Collection, now)
		if err != nil {
			return err
		}
		sets = append(sets, "collection_id = ?")
		args = append(args, collectionID)
	}
	args = append(args, movieID)
	if _, err := tx.ExecContext(ctx, s.q("UPDATE movies SET "+strings.Join(sets, ", ")+" WHERE id = ?"), args...); err != nil {
		return fmt.Errorf("catalog: apply movie metadata: %w", err)
	}
	if err := s.reindex(ctx, tx, IndexRef{Kind: OwnerMovie, ID: movieID}); err != nil {
		return err
	}
	if err := s.touchRowLibrary(ctx, tx, "movies", movieID); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("catalog: apply movie metadata: %w", err)
	}
	return nil
}

// upsertCollection writes the provider's collection of the movie's library and
// returns its id, or nil when the provider names none. A collection that
// already exists keeps its id; its name is refreshed.
func upsertCollection(ctx context.Context, tx *sql.Tx, s *Store, movieID string, ref *CollectionRef, now int64) (any, error) {
	if ref == nil || ref.ProviderID == "" {
		return nil, nil
	}
	var libraryID string
	if err := tx.QueryRowContext(ctx, s.q("SELECT library_id FROM movies WHERE id = ?"), movieID).Scan(&libraryID); err != nil {
		return nil, fmt.Errorf("catalog: collection library: %w", err)
	}
	// An empty overview (none, or a failed lookup) keeps the stored one.
	if _, err := tx.ExecContext(ctx, s.q(`INSERT INTO collections
		(id, library_id, provider, provider_id, name, overview, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT (library_id, provider, provider_id) DO UPDATE SET name = excluded.name,
			overview = CASE WHEN excluded.overview IS NULL THEN collections.overview ELSE excluded.overview END`),
		newID(), libraryID, ref.Provider, ref.ProviderID, ref.Name, strOrNil(ref.Overview), now); err != nil {
		return nil, fmt.Errorf("catalog: upsert collection: %w", err)
	}
	var id string
	err := tx.QueryRowContext(ctx, s.q("SELECT id FROM collections WHERE library_id = ? AND provider = ? AND provider_id = ?"),
		libraryID, ref.Provider, ref.ProviderID).Scan(&id)
	if err != nil {
		return nil, fmt.Errorf("catalog: read collection: %w", err)
	}
	return id, nil
}

func validMatchStatus(status string) bool {
	return status == MatchUnmatched || status == MatchMatched || status == MatchManual
}

// SetLockedFields replaces the movie's locked field names.
func (s *Store) SetLockedFields(ctx context.Context, movieID string, fields []string) error {
	res, err := s.conn.ExecContext(ctx, s.q("UPDATE movies SET locked_fields = ?, updated_at = ? WHERE id = ?"),
		listJSON(fields), s.now().UnixMilli(), movieID)
	return expectOne(res, err, "set locked fields")
}

// SetMatchStatus sets the movie's match status.
func (s *Store) SetMatchStatus(ctx context.Context, movieID, status string) error {
	if !validMatchStatus(status) {
		return fmt.Errorf("catalog: set match status: invalid status %q", status)
	}
	return s.setMatchStatus(ctx, "movies", OwnerMovie, movieID, status, "set match status")
}

// setMatchStatus sets match_status on one row of table and reindexes it, since
// an unmatched title is left out of search.
func (s *Store) setMatchStatus(ctx context.Context, table, ownerKind, id, status, what string) error {
	return s.inTx(ctx, func(tx *sql.Tx) error {
		res, err := tx.ExecContext(ctx, s.q("UPDATE "+table+" SET match_status = ?, updated_at = ? WHERE id = ?"),
			status, s.now().UnixMilli(), id)
		return expectOne(res, err, what)
	}, IndexRef{Kind: ownerKind, ID: id})
}

func expectOne(res sql.Result, err error, what string) error {
	if err != nil {
		return fmt.Errorf("catalog: %s: %w", what, err)
	}
	n, err := res.RowsAffected()
	if err != nil {
		return fmt.Errorf("catalog: %s: %w", what, err)
	}
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

// --- external ids ------------------------------------------------------

// SetExternalID inserts or replaces the id for (owner, provider).
func (s *Store) SetExternalID(ctx context.Context, ownerKind, ownerID, provider, externalID string) error {
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO external_ids (owner_kind, owner_id, provider, external_id)
		VALUES (?, ?, ?, ?)
		ON CONFLICT (owner_kind, owner_id, provider) DO UPDATE SET external_id = excluded.external_id`),
		ownerKind, ownerID, provider, externalID)
	if err != nil {
		return fmt.Errorf("catalog: set external id: %w", err)
	}
	return nil
}

// ExternalIDs returns provider -> external id for the owner; never nil.
func (s *Store) ExternalIDs(ctx context.Context, ownerKind, ownerID string) (map[string]string, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(
		"SELECT provider, external_id FROM external_ids WHERE owner_kind = ? AND owner_id = ?"), ownerKind, ownerID)
	if err != nil {
		return nil, fmt.Errorf("catalog: external ids: %w", err)
	}
	defer rows.Close()
	out := map[string]string{}
	for rows.Next() {
		var p, id string
		if err := rows.Scan(&p, &id); err != nil {
			return nil, fmt.Errorf("catalog: external ids: %w", err)
		}
		out[p] = id
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: external ids: %w", err)
	}
	return out, nil
}

// FindByExternalID returns the owner id holding externalID at provider.
func (s *Store) FindByExternalID(ctx context.Context, ownerKind, provider, externalID string) (string, error) {
	var id string
	err := s.conn.QueryRowContext(ctx, s.q(`SELECT owner_id FROM external_ids
		WHERE owner_kind = ? AND provider = ? AND external_id = ? ORDER BY owner_id LIMIT 1`),
		ownerKind, provider, externalID).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return "", ErrNotFound
	}
	if err != nil {
		return "", fmt.Errorf("catalog: find by external id: %w", err)
	}
	return id, nil
}

// --- provider data -----------------------------------------------------

// SaveProviderData inserts or replaces the raw payload for (movie, provider).
func (s *Store) SaveProviderData(ctx context.Context, movieID, provider string, fetchedAt time.Time, payload []byte) error {
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO movie_provider_data (movie_id, provider, fetched_at, payload)
		VALUES (?, ?, ?, ?)
		ON CONFLICT (movie_id, provider) DO UPDATE SET fetched_at = excluded.fetched_at, payload = excluded.payload`),
		movieID, provider, fetchedAt.UnixMilli(), string(payload))
	if err != nil {
		return fmt.Errorf("catalog: save provider data: %w", err)
	}
	return nil
}

// ProviderData returns the stored payload; ErrNotFound when absent.
func (s *Store) ProviderData(ctx context.Context, movieID, provider string) ([]byte, time.Time, error) {
	var (
		payload string
		at      int64
	)
	err := s.conn.QueryRowContext(ctx, s.q(
		"SELECT payload, fetched_at FROM movie_provider_data WHERE movie_id = ? AND provider = ?"),
		movieID, provider).Scan(&payload, &at)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, time.Time{}, ErrNotFound
	}
	if err != nil {
		return nil, time.Time{}, fmt.Errorf("catalog: provider data: %w", err)
	}
	return []byte(payload), time.UnixMilli(at), nil
}

// --- images ------------------------------------------------------------

// ReplaceImages deletes the owner's images of imageKind and inserts images,
// in one transaction.
func (s *Store) ReplaceImages(ctx context.Context, ownerKind, ownerID, imageKind string, images []Image) error {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("catalog: replace images: %w", err)
	}
	defer tx.Rollback()
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM images WHERE owner_kind = ? AND owner_id = ? AND kind = ?"),
		ownerKind, ownerID, imageKind); err != nil {
		return fmt.Errorf("catalog: replace images: %w", err)
	}
	now := s.now().UnixMilli()
	for i, img := range images {
		// created_at is offset by 1ms per image so ListImages (ordered by
		// created_at, then random id) keeps the caller's order.
		_, err := tx.ExecContext(ctx, s.q(`INSERT INTO images
			(id, owner_kind, owner_id, kind, file_path, source_url, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)`),
			newID(), ownerKind, ownerID, imageKind, img.FilePath, strOrNil(img.SourceURL), now+int64(i))
		if err != nil {
			return fmt.Errorf("catalog: replace images: %w", err)
		}
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("catalog: replace images: %w", err)
	}
	return nil
}

// ListImages returns the owner's images ordered by kind, created_at, id.
func (s *Store) ListImages(ctx context.Context, ownerKind, ownerID string) ([]Image, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT id, owner_kind, owner_id, kind, file_path, source_url, created_at
		FROM images WHERE owner_kind = ? AND owner_id = ? ORDER BY kind, created_at, id`), ownerKind, ownerID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list images: %w", err)
	}
	defer rows.Close()
	var out []Image
	for rows.Next() {
		var (
			img     Image
			src     sql.NullString
			created int64
		)
		if err := rows.Scan(&img.ID, &img.OwnerKind, &img.OwnerID, &img.Kind, &img.FilePath, &src, &created); err != nil {
			return nil, fmt.Errorf("catalog: list images: %w", err)
		}
		img.SourceURL = src.String
		img.CreatedAt = time.UnixMilli(created)
		out = append(out, img)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list images: %w", err)
	}
	return out, nil
}

// --- provider sync -----------------------------------------------------

// ProviderSyncAt returns when scope of provider's changes feed was last read;
// ok is false when it never was.
func (s *Store) ProviderSyncAt(ctx context.Context, provider, scope string) (at time.Time, ok bool, err error) {
	var ms int64
	err = s.conn.QueryRowContext(ctx, s.q(
		"SELECT last_run_at FROM provider_sync WHERE provider = ? AND scope = ?"), provider, scope).Scan(&ms)
	if errors.Is(err, sql.ErrNoRows) {
		return time.Time{}, false, nil
	}
	if err != nil {
		return time.Time{}, false, fmt.Errorf("catalog: provider sync: %w", err)
	}
	return time.UnixMilli(ms), true, nil
}

// SetProviderSyncAt records when scope of provider's changes feed was read.
func (s *Store) SetProviderSyncAt(ctx context.Context, provider, scope string, at time.Time) error {
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO provider_sync (provider, scope, last_run_at)
		VALUES (?, ?, ?)
		ON CONFLICT (provider, scope) DO UPDATE SET last_run_at = excluded.last_run_at`),
		provider, scope, at.UnixMilli())
	if err != nil {
		return fmt.Errorf("catalog: set provider sync: %w", err)
	}
	return nil
}
