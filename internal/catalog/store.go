package catalog

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

// Store reads and writes the catalog tables.
type Store struct {
	conn  *sql.DB
	now   func() time.Time
	index Indexer // nil = no search index
}

func NewStore(database *sql.DB) *Store {
	return &Store{conn: database, now: time.Now}
}

func (s *Store) q(query string) string { return db.Rebind(s.conn, query) }

// sortCol is sort_title as ORDER BY and cursor comparisons need it. Postgres
// sorts text by the database's locale collation, which puts "Æon" among the
// As; SQLite sorts by bytes, which puts it after Z. COLLATE "C" gives Postgres
// byte order too, so the browse order and cursors agree on both.
func (s *Store) sortCol() string {
	if db.IsPostgres(s.conn) {
		return `sort_title COLLATE "C"`
	}
	return "sort_title"
}

// newID returns a random UUID (version 4).
func newID() string {
	var b [16]byte
	rand.Read(b[:]) // never fails since Go 1.24
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:])
}

func msOrNil(t time.Time) any {
	if t.IsZero() {
		return nil
	}
	return t.UnixMilli()
}

func fromMs(v sql.NullInt64) time.Time {
	if !v.Valid {
		return time.Time{}
	}
	return time.UnixMilli(v.Int64)
}

func strOrNil(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func intOrNil(n int) any {
	if n == 0 {
		return nil
	}
	return n
}

type scanner interface{ Scan(dest ...any) error }

// --- libraries ---------------------------------------------------------

const libraryCols = "id, name, kind, storage_type, root_path, scan_interval_s, last_scan_at, created_at, auto_metadata"

func scanLibrary(row scanner) (Library, error) {
	var (
		l       Library
		last    sql.NullInt64
		created int64
		auto    int
	)
	err := row.Scan(&l.ID, &l.Name, &l.Kind, &l.StorageType, &l.RootPath, &l.ScanIntervalS, &last, &created, &auto)
	l.AutoMetadata = auto != 0
	l.LastScanAt = fromMs(last)
	l.CreatedAt = time.UnixMilli(created)
	return l, err
}

// CreateLibrary inserts l, filling ID, StorageType and CreatedAt.
func (s *Store) CreateLibrary(ctx context.Context, l *Library) error {
	if l.ID == "" {
		l.ID = newID()
	}
	if l.StorageType == "" {
		l.StorageType = "local"
	}
	l.CreatedAt = s.now()
	l.AutoMetadata = true // the column's default
	err := s.inTx(ctx, func(tx *sql.Tx) error {
		_, err := tx.ExecContext(ctx, s.q(`INSERT INTO libraries
			(id, name, kind, storage_type, root_path, scan_interval_s, last_scan_at, created_at)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?)`),
			l.ID, l.Name, l.Kind, l.StorageType, l.RootPath, l.ScanIntervalS,
			msOrNil(l.LastScanAt), l.CreatedAt.UnixMilli())
		return err
	}, IndexRef{Kind: IndexLibrary, ID: l.ID})
	if err != nil {
		return fmt.Errorf("catalog: create library: %w", err)
	}
	return nil
}

func (s *Store) GetLibrary(ctx context.Context, id string) (Library, error) {
	l, err := scanLibrary(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+libraryCols+" FROM libraries WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Library{}, ErrNotFound
	}
	if err != nil {
		return Library{}, fmt.Errorf("catalog: get library: %w", err)
	}
	return l, nil
}

func (s *Store) ListLibraries(ctx context.Context) ([]Library, error) {
	rows, err := s.conn.QueryContext(ctx, "SELECT "+libraryCols+" FROM libraries ORDER BY name")
	if err != nil {
		return nil, fmt.Errorf("catalog: list libraries: %w", err)
	}
	defer rows.Close()
	var out []Library
	for rows.Next() {
		l, err := scanLibrary(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list libraries: %w", err)
		}
		out = append(out, l)
	}
	return out, rows.Err()
}

func (s *Store) TouchScan(ctx context.Context, id string, at time.Time) error {
	_, err := s.conn.ExecContext(ctx,
		s.q("UPDATE libraries SET last_scan_at = ? WHERE id = ?"), at.UnixMilli(), id)
	if err != nil {
		return fmt.Errorf("catalog: touch scan: %w", err)
	}
	return s.touchLibrary(ctx, s.conn, id)
}

// --- movies ------------------------------------------------------------

// movieCols lists the movies columns written with the movie row, in insert
// order. Reads use movieSelectCols.
const movieCols = "id, library_id, title, sort_title, year, match_status, added_at, updated_at, " +
	"original_title, original_language, release_date, runtime_s, status, overview, tagline, homepage, " +
	"content_rating, adult, ratings, genres, keywords, production_companies, production_countries, " +
	"spoken_languages, collection_name, locked_fields, metadata_updated_at"

// movieSelectCols is movieCols plus the columns that are never written with
// the movie row: collection_id is set by ApplyMovieMetadata.
const movieSelectCols = movieCols + ", collection_id, metadata_id"

// listJSON encodes a list for a TEXT column; an empty list is NULL.
func listJSON(l []string) any {
	if len(l) == 0 {
		return nil
	}
	b, _ := json.Marshal(l) // []string cannot fail to marshal
	return string(b)
}

// parseList decodes a TEXT column written by listJSON; NULL or empty is nil.
func parseList(v sql.NullString) ([]string, error) {
	if !v.Valid || v.String == "" {
		return nil, nil
	}
	var l []string
	if err := json.Unmarshal([]byte(v.String), &l); err != nil {
		return nil, err
	}
	if len(l) == 0 {
		return nil, nil
	}
	return l, nil
}

func ratingsOrNil(r json.RawMessage) any {
	if len(r) == 0 {
		return nil
	}
	return string(r)
}

// ratingScore is the number a title sorts by: the TMDB value when the list has
// one, else the first value. nil when there is no usable rating.
func ratingScore(r json.RawMessage) any {
	var ratings []struct {
		Source string  `json:"source"`
		Value  float64 `json:"value"`
	}
	if len(r) == 0 || json.Unmarshal(r, &ratings) != nil || len(ratings) == 0 {
		return nil
	}
	for _, x := range ratings {
		if x.Source == "tmdb" {
			return x.Value
		}
	}
	return ratings[0].Value
}

func scanMovie(row scanner) (Movie, error) {
	var (
		m                                            Movie
		year, runtime, meta                          sql.NullInt64
		added, updated                               int64
		origTitle, origLang, release, stat           sql.NullString
		overview, tagline, homepage                  sql.NullString
		rating, ratings, genres, keywords            sql.NullString
		companies, countries, languages              sql.NullString
		collection, locked, collectionID, metadataID sql.NullString
	)
	err := row.Scan(&m.ID, &m.LibraryID, &m.Title, &m.SortTitle, &year, &m.MatchStatus, &added, &updated,
		&origTitle, &origLang, &release, &runtime, &stat, &overview, &tagline, &homepage,
		&rating, &m.Adult, &ratings, &genres, &keywords, &companies, &countries,
		&languages, &collection, &locked, &meta, &collectionID, &metadataID)
	if err != nil {
		return m, err
	}
	m.Year = int(year.Int64)
	m.AddedAt = time.UnixMilli(added)
	m.UpdatedAt = time.UnixMilli(updated)
	m.OriginalTitle, m.OriginalLanguage, m.ReleaseDate = origTitle.String, origLang.String, release.String
	m.RuntimeS = int(runtime.Int64)
	m.Status, m.Overview, m.Tagline, m.Homepage = stat.String, overview.String, tagline.String, homepage.String
	m.ContentRating = rating.String
	if ratings.Valid && ratings.String != "" {
		m.Ratings = json.RawMessage(ratings.String)
	}
	m.CollectionName = collection.String
	m.CollectionID = collectionID.String
	m.MetadataID = metadataID.String
	m.MetadataUpdatedAt = fromMs(meta)
	for _, f := range []struct {
		src sql.NullString
		dst *[]string
	}{
		{genres, &m.Genres}, {keywords, &m.Keywords}, {companies, &m.ProductionCompanies},
		{countries, &m.ProductionCountries}, {languages, &m.SpokenLanguages}, {locked, &m.LockedFields},
	} {
		if *f.dst, err = parseList(f.src); err != nil {
			return m, fmt.Errorf("decode list: %w", err)
		}
	}
	return m, nil
}

// CreateMovie inserts m, filling ID, MatchStatus and the timestamps.
func (s *Store) CreateMovie(ctx context.Context, m *Movie) error {
	if m.ID == "" {
		m.ID = newID()
	}
	if m.MatchStatus == "" {
		m.MatchStatus = MatchUnmatched
	}
	m.AddedAt = s.now()
	m.UpdatedAt = m.AddedAt
	err := s.inTx(ctx, func(tx *sql.Tx) error {
		_, err := tx.ExecContext(ctx, s.q(`INSERT INTO movies
		(`+movieCols+`, rating) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`),
			m.ID, m.LibraryID, m.Title, m.SortTitle, intOrNil(m.Year), m.MatchStatus,
			m.AddedAt.UnixMilli(), m.UpdatedAt.UnixMilli(),
			strOrNil(m.OriginalTitle), strOrNil(m.OriginalLanguage), strOrNil(m.ReleaseDate), intOrNil(m.RuntimeS),
			strOrNil(m.Status), strOrNil(m.Overview), strOrNil(m.Tagline), strOrNil(m.Homepage),
			strOrNil(m.ContentRating), m.Adult, ratingsOrNil(m.Ratings), listJSON(m.Genres), listJSON(m.Keywords),
			listJSON(m.ProductionCompanies), listJSON(m.ProductionCountries), listJSON(m.SpokenLanguages),
			strOrNil(m.CollectionName), listJSON(m.LockedFields), msOrNil(m.MetadataUpdatedAt), ratingScore(m.Ratings))
		if err != nil {
			return err
		}
		return s.touchLibrary(ctx, tx, m.LibraryID)
	}, IndexRef{Kind: OwnerMovie, ID: m.ID})
	if err != nil {
		return fmt.Errorf("catalog: create movie: %w", err)
	}
	return nil
}

func (s *Store) GetMovie(ctx context.Context, id string) (Movie, error) {
	m, err := scanMovie(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+movieSelectCols+" FROM movies WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Movie{}, ErrNotFound
	}
	if err != nil {
		return Movie{}, fmt.Errorf("catalog: get movie: %w", err)
	}
	return m, nil
}

// FindMovie returns the oldest movie in the library with the same title
// (case-insensitive) and year; year 0 matches movies without a year.
func (s *Store) FindMovie(ctx context.Context, libraryID, title string, year int) (Movie, error) {
	query := "SELECT " + movieSelectCols + " FROM movies WHERE library_id = ? AND LOWER(title) = LOWER(?)"
	args := []any{libraryID, title}
	if year == 0 {
		query += " AND year IS NULL"
	} else {
		query += " AND year = ?"
		args = append(args, year)
	}
	query += " ORDER BY added_at, id LIMIT 1"
	m, err := scanMovie(s.conn.QueryRowContext(ctx, s.q(query), args...))
	if errors.Is(err, sql.ErrNoRows) {
		return Movie{}, ErrNotFound
	}
	if err != nil {
		return Movie{}, fmt.Errorf("catalog: find movie: %w", err)
	}
	return m, nil
}

// OwnerLibraryID returns the library that holds the movie, series, season or
// episode ownerID. A missing owner, or an unknown kind, reports ErrNotFound.
func (s *Store) OwnerLibraryID(ctx context.Context, ownerKind, ownerID string) (string, error) {
	var query string
	switch ownerKind {
	case OwnerMovie:
		query = "SELECT library_id FROM movies WHERE id = ?"
	case OwnerSeries:
		query = "SELECT library_id FROM series WHERE id = ?"
	case OwnerSeason:
		query = "SELECT s.library_id FROM seasons n JOIN series s ON s.id = n.series_id WHERE n.id = ?"
	case OwnerEpisode:
		query = "SELECT s.library_id FROM episodes e JOIN series s ON s.id = e.series_id WHERE e.id = ?"
	default:
		return "", ErrNotFound
	}
	var id string
	err := s.conn.QueryRowContext(ctx, s.q(query), ownerID).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return "", ErrNotFound
	}
	if err != nil {
		return "", fmt.Errorf("catalog: owner library: %w", err)
	}
	return id, nil
}
