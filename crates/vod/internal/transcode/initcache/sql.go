package initcache

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"log/slog"
	"time"

	"github.com/kownip/vod/internal/indexstore"
)

const (
	// defaultTTL drops an init 30 days after it was pinned. A stream that
	// leaves the content library gets no requests, so its rows expire without
	// a second write; a stream still in use pins its init again, identical
	// for the same ffmpeg and args.
	defaultTTL = 30 * 24 * time.Hour

	// defaultMaxRows caps the table at 10000 inits (about 10 to 20 MB), well
	// above the number of transcoded streams a server keeps alive.
	defaultMaxRows = 10000

	// SchemaVersion is the table layout this build writes. A database with a
	// larger value is newer than the binary and is refused by NewSQL; a smaller
	// value is migrated forward.
	SchemaVersion = 1
)

var (
	// ErrSchemaTooNew reports a database schema newer than this build.
	ErrSchemaTooNew = errors.New("initcache: database schema is newer than this build")
	// ErrUnknownDialect reports an unsupported indexstore.Dialect.
	ErrUnknownDialect = errors.New("initcache: unknown SQL dialect")
)

// SQLConfig bounds the database tier. Rows are 1 to 2 KB, so they are bounded
// by age and by count rather than by the segment cache's byte budget.
type SQLConfig struct {
	// TTL is how long a row may go unused; an older row is a miss and is
	// deleted. 0 means 30 days.
	TTL time.Duration
	// MaxRows caps the row count; the oldest rows beyond the cap are deleted,
	// except the row a Pin has just written. 0 means 10000.
	MaxRows int
	// Now is the clock; nil means time.Now. Tests inject a fake so the TTL and
	// the row cap are deterministic.
	Now func() time.Time
	// Logger receives the sweep and corrupt-row lines; nil means slog.Default().
	Logger *slog.Logger
}

// SQL is the second tier: the pinned inits in the database behind
// Options.IndexDB, so a restart or a second vod process serves the same init
// instead of re-encoding one. It owns its tables and is safe for concurrent use
// (database/sql pools the connections; Pin is one atomic statement).
type SQL struct {
	db      *sql.DB
	dialect indexstore.Dialect
	ttl     time.Duration
	maxRows int
	now     func() time.Time
	logger  *slog.Logger
}

// NewSQL validates the dialect and the config, creates the tables when absent,
// checks or migrates the schema version and sweeps the table once. A nil db or
// an unknown dialect is an error; the tiered cache is what makes the database
// optional, not this constructor.
func NewSQL(db *sql.DB, d indexstore.Dialect, cfg SQLConfig) (*SQL, error) {
	if db == nil {
		return nil, errors.New("initcache: nil database handle")
	}
	if d != indexstore.SQLite && d != indexstore.Postgres {
		return nil, fmt.Errorf("%w: %s", ErrUnknownDialect, d)
	}
	if cfg.TTL < 0 {
		return nil, fmt.Errorf("initcache: negative TTL %s", cfg.TTL)
	}
	if cfg.MaxRows < 0 {
		return nil, fmt.Errorf("initcache: negative MaxRows %d", cfg.MaxRows)
	}
	s := &SQL{
		db:      db,
		dialect: d,
		ttl:     cfg.TTL,
		maxRows: cfg.MaxRows,
		now:     cfg.Now,
		logger:  cfg.Logger,
	}
	if s.ttl == 0 {
		s.ttl = defaultTTL
	}
	if s.maxRows == 0 {
		s.maxRows = defaultMaxRows
	}
	if s.now == nil {
		s.now = time.Now
	}
	if s.logger == nil {
		s.logger = slog.Default()
	}
	if err := s.initSchema(); err != nil {
		return nil, err
	}
	if err := s.sweep(context.Background(), ""); err != nil {
		return nil, fmt.Errorf("initcache: sweep on open: %w", err)
	}
	return s, nil
}

// initSchema creates the metadata table, then resolves the schema version:
// absent -> a fresh database at SchemaVersion; equal -> ensure the init table;
// older -> migrate; newer -> ErrSchemaTooNew.
func (s *SQL) initSchema() error {
	if _, err := s.db.Exec(createMetaTableSQL()); err != nil {
		return fmt.Errorf("initcache: create metadata table: %w", err)
	}
	var version int
	err := s.db.QueryRow(selectSchemaVersionSQL(s.dialect)).Scan(&version)
	switch {
	case errors.Is(err, sql.ErrNoRows):
		if _, err := s.db.Exec(insertSchemaVersionSQL(s.dialect), SchemaVersion); err != nil {
			return fmt.Errorf("initcache: record schema version: %w", err)
		}
		return s.createInitTable()
	case err != nil:
		return fmt.Errorf("initcache: read schema version: %w", err)
	}
	if version > SchemaVersion {
		return fmt.Errorf("%w: database %d, build %d", ErrSchemaTooNew, version, SchemaVersion)
	}
	if version < 0 {
		return fmt.Errorf("initcache: invalid schema version %d", version)
	}
	if version < SchemaVersion {
		for v := version; v < SchemaVersion; v++ {
			// Version 0 predates the init table; the step only has to create it.
			if v != 0 {
				return fmt.Errorf("initcache: no migration from schema %d", v)
			}
			if err := s.createInitTable(); err != nil {
				return fmt.Errorf("initcache: migrate schema %d: %w", v, err)
			}
		}
		if _, err := s.db.Exec(updateSchemaVersionSQL(s.dialect), SchemaVersion); err != nil {
			return fmt.Errorf("initcache: update schema version: %w", err)
		}
	}
	return s.createInitTable()
}

func (s *SQL) createInitTable() error {
	if _, err := s.db.Exec(createInitTableSQL(s.dialect)); err != nil {
		return fmt.Errorf("initcache: create init table: %w", err)
	}
	// The TTL and the row cap both order by created_at, so the sweep stays a
	// range scan as the table grows.
	if _, err := s.db.Exec(createCreatedIndexSQL()); err != nil {
		return fmt.Errorf("initcache: create created_at index: %w", err)
	}
	return nil
}

// Get returns the init pinned for k. A missing, expired or corrupt row is a
// miss with a nil error; a database failure is an error, which the tiered cache
// treats as a miss.
func (s *SQL) Get(ctx context.Context, k Key) ([]byte, bool, error) {
	var (
		init    []byte
		created int64
	)
	err := s.db.QueryRowContext(ctx, getSQL(s.dialect), k.String()).Scan(&init, &created)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, false, nil
	}
	if err != nil {
		return nil, false, err
	}
	cutoff := s.now().Add(-s.ttl).UnixNano()
	if created < cutoff {
		// Deleting here keeps a stream that is only read from growing rows
		// nobody pins again; a failure is not fatal, the row stays a miss.
		if _, derr := s.db.ExecContext(ctx, deleteExpiredKeySQL(s.dialect), k.String(), cutoff); derr != nil {
			s.logger.Debug("initcache: delete expired init", "err", derr)
		}
		return nil, false, nil
	}
	if len(init) == 0 || len(init) > maxInitSize {
		s.logger.Debug("initcache: corrupt init row", "key", k.String(), "bytes", len(init))
		return nil, false, nil
	}
	return clone(init), true, nil
}

// Pin stores init for k unless one is already pinned and returns the bytes
// pinned afterwards, so the caller can compare them. The insert is
// first-writer-wins in one statement (ON CONFLICT DO NOTHING); RowsAffected
// says whether this call won the race. The TTL and row-cap sweep rides along
// because it is cheap and indexed, and a failed sweep never fails the pin.
func (s *SQL) Pin(ctx context.Context, k Key, init []byte) ([]byte, bool, error) {
	if err := validateInit(init); err != nil {
		return nil, false, err
	}
	key := k.String()
	// An empty (or oversized) row is corruption, not a pinned init: it must not
	// win the first-writer-wins race.
	if _, err := s.db.ExecContext(ctx, deleteCorruptSQL(s.dialect), key, maxInitSize); err != nil {
		return nil, false, err
	}
	res, err := s.db.ExecContext(ctx, insertSQL(s.dialect), key, init, s.now().UnixNano())
	if err != nil {
		return nil, false, err
	}
	n, err := res.RowsAffected()
	if err != nil {
		return nil, false, err
	}
	var pinned []byte
	err = s.db.QueryRowContext(ctx, selectInitSQL(s.dialect), key).Scan(&pinned)
	if errors.Is(err, sql.ErrNoRows) {
		// Another writer's sweep removed the row between the insert and this
		// select; report it instead of guessing which init the caller holds.
		return nil, false, errors.New("initcache: pinned row disappeared")
	}
	if err != nil {
		return nil, false, err
	}
	if len(pinned) == 0 {
		return nil, false, errors.New("initcache: pinned row is empty")
	}
	if err := s.sweep(ctx, key); err != nil {
		s.logger.Warn("initcache: sweep after pin", "err", err)
	}
	return clone(pinned), n > 0, nil
}

// sweep deletes rows past the TTL, then the oldest rows beyond MaxRows. keep is
// the key a Pin has just written ("" when NewSQL sweeps at open): it is never
// deleted even if the clock makes another row look newer.
func (s *SQL) sweep(ctx context.Context, keep string) error {
	cutoff := s.now().Add(-s.ttl).UnixNano()
	if _, err := s.db.ExecContext(ctx, deleteExpiredSQL(s.dialect), cutoff); err != nil {
		return err
	}
	if keep == "" {
		_, err := s.db.ExecContext(ctx, capRowsSQL(s.dialect), s.maxRows)
		return err
	}
	_, err := s.db.ExecContext(ctx, capRowsKeepingSQL(s.dialect),
		capRowsKeepingArgs(s.dialect, keep, s.maxRows-1)...)
	return err
}

func placeholder(d indexstore.Dialect, n int) string {
	if d == indexstore.Postgres {
		return fmt.Sprintf("$%d", n)
	}
	return "?"
}

func blobType(d indexstore.Dialect) string {
	if d == indexstore.Postgres {
		return "BYTEA"
	}
	return "BLOB"
}

// createdAtType is an integer column and not a timestamp: created_at is written
// as UnixNano, which orders rows exactly under a fake clock in the tests and
// avoids the driver's time zone and precision differences. The sweep only
// compares and orders, so nothing reads it as a date.
func createdAtType(d indexstore.Dialect) string {
	if d == indexstore.Postgres {
		return "BIGINT"
	}
	return "INTEGER"
}

func createInitTableSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`CREATE TABLE IF NOT EXISTS vod_transcode_init (
	key TEXT PRIMARY KEY,
	init %s NOT NULL,
	created_at %s NOT NULL
)`, blobType(d), createdAtType(d))
}

func createMetaTableSQL() string {
	return `CREATE TABLE IF NOT EXISTS vod_transcode_init_meta (schema_version INTEGER NOT NULL)`
}

func createCreatedIndexSQL() string {
	return `CREATE INDEX IF NOT EXISTS vod_transcode_init_created_idx ON vod_transcode_init (created_at)`
}

func selectSchemaVersionSQL(d indexstore.Dialect) string {
	return `SELECT schema_version FROM vod_transcode_init_meta LIMIT 1`
}

func insertSchemaVersionSQL(d indexstore.Dialect) string {
	return "INSERT INTO vod_transcode_init_meta (schema_version) VALUES (" + placeholder(d, 1) + ")"
}

func updateSchemaVersionSQL(d indexstore.Dialect) string {
	return "UPDATE vod_transcode_init_meta SET schema_version = " + placeholder(d, 1)
}

func getSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`SELECT init, created_at FROM vod_transcode_init WHERE key = %s`, placeholder(d, 1))
}

func selectInitSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`SELECT init FROM vod_transcode_init WHERE key = %s`, placeholder(d, 1))
}

func insertSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`INSERT INTO vod_transcode_init (key, init, created_at) VALUES (%s, %s, %s)
ON CONFLICT (key) DO NOTHING`,
		placeholder(d, 1), placeholder(d, 2), placeholder(d, 3))
}

func deleteCorruptSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`DELETE FROM vod_transcode_init WHERE key = %s AND (length(init) = 0 OR length(init) > %s)`,
		placeholder(d, 1), placeholder(d, 2))
}

func deleteExpiredKeySQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`DELETE FROM vod_transcode_init WHERE key = %s AND created_at < %s`,
		placeholder(d, 1), placeholder(d, 2))
}

func deleteExpiredSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`DELETE FROM vod_transcode_init WHERE created_at < %s`, placeholder(d, 1))
}

func capRowsSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`DELETE FROM vod_transcode_init WHERE key NOT IN (
	SELECT key FROM vod_transcode_init ORDER BY created_at DESC, key DESC LIMIT %s)`,
		placeholder(d, 1))
}

func capRowsKeepingSQL(d indexstore.Dialect) string {
	return fmt.Sprintf(`DELETE FROM vod_transcode_init WHERE key <> %s AND key NOT IN (
	SELECT key FROM vod_transcode_init WHERE key <> %s ORDER BY created_at DESC, key DESC LIMIT %s)`,
		placeholder(d, 1), placeholder(d, 1), placeholder(d, 2))
}

// capRowsKeepingArgs binds the capRowsKeepingSQL statement. SQLite numbers every
// ? separately, so the kept key is passed twice; Postgres reuses $1.
func capRowsKeepingArgs(d indexstore.Dialect, keep string, limit int) []any {
	if d == indexstore.Postgres {
		return []any{keep, limit}
	}
	return []any{keep, keep, limit}
}
