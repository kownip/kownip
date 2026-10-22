package catalog

import (
	"context"
	"crypto/rand"
	"database/sql"
	"errors"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

// Store reads and writes the catalog tables.
type Store struct {
	conn *sql.DB
	now  func() time.Time
}

func NewStore(database *sql.DB) *Store {
	return &Store{conn: database, now: time.Now}
}

func (s *Store) q(query string) string { return db.Rebind(s.conn, query) }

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

const libraryCols = "id, name, kind, storage_type, root_path, scan_interval_s, last_scan_at, created_at"

func scanLibrary(row scanner) (Library, error) {
	var (
		l       Library
		last    sql.NullInt64
		created int64
	)
	err := row.Scan(&l.ID, &l.Name, &l.Kind, &l.StorageType, &l.RootPath, &l.ScanIntervalS, &last, &created)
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
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO libraries
		(`+libraryCols+`) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`),
		l.ID, l.Name, l.Kind, l.StorageType, l.RootPath, l.ScanIntervalS,
		msOrNil(l.LastScanAt), l.CreatedAt.UnixMilli())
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
	return nil
}

// --- movies ------------------------------------------------------------

const movieCols = "id, library_id, title, sort_title, year, match_status, added_at, updated_at"

func scanMovie(row scanner) (Movie, error) {
	var (
		m              Movie
		year           sql.NullInt64
		added, updated int64
	)
	err := row.Scan(&m.ID, &m.LibraryID, &m.Title, &m.SortTitle, &year, &m.MatchStatus, &added, &updated)
	m.Year = int(year.Int64)
	m.AddedAt = time.UnixMilli(added)
	m.UpdatedAt = time.UnixMilli(updated)
	return m, err
}

// CreateMovie inserts m, filling ID, MatchStatus and the timestamps.
func (s *Store) CreateMovie(ctx context.Context, m *Movie) error {
	if m.ID == "" {
		m.ID = newID()
	}
	if m.MatchStatus == "" {
		m.MatchStatus = "unmatched"
	}
	m.AddedAt = s.now()
	m.UpdatedAt = m.AddedAt
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO movies
		(`+movieCols+`) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`),
		m.ID, m.LibraryID, m.Title, m.SortTitle, intOrNil(m.Year), m.MatchStatus,
		m.AddedAt.UnixMilli(), m.UpdatedAt.UnixMilli())
	if err != nil {
		return fmt.Errorf("catalog: create movie: %w", err)
	}
	return nil
}

func (s *Store) GetMovie(ctx context.Context, id string) (Movie, error) {
	m, err := scanMovie(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+movieCols+" FROM movies WHERE id = ?"), id))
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
	query := "SELECT " + movieCols + " FROM movies WHERE library_id = ? AND LOWER(title) = LOWER(?)"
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
