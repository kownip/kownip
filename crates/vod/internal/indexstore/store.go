// Package indexstore persists parsed MKV index blobs (stage 4b step 3, backlog
// B2, docs/plans/implementation-plan.md "Stage 4b").
//
// The package owns its table and imports no database driver: the caller passes
// a *sql.DB it opened with whichever driver its application uses. Two dialects
// are supported, SQLite and Postgres, because they cover the intended
// deployments; the differences are confined to the generated SQL strings
// (placeholder style, BLOB vs BYTEA, upsert syntax).
//
// Table contract:
//
//	vod_index(id, version, format, blob, created_at)  PRIMARY KEY (id, version)
//	vod_index_meta(schema_version)
//
// Put replaces every other version of the same id in one transaction, so the
// database holds at most one blob per item. There is deliberately no size cap
// and no eviction (owner decision, backlog B2); the memory LRU in front is the
// only bounded tier.
package indexstore

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"time"
)

// Dialect selects the SQL flavour. Only the generated statements differ.
type Dialect int

const (
	SQLite Dialect = iota
	Postgres
)

func (d Dialect) String() string {
	switch d {
	case SQLite:
		return "sqlite"
	case Postgres:
		return "postgres"
	}
	return fmt.Sprintf("dialect(%d)", int(d))
}

// SchemaVersion is the table layout this build writes. A database with a
// larger value is newer than the binary and is refused by New; a smaller value
// is migrated forward.
const SchemaVersion = 1

// ErrSchemaTooNew reports a database schema newer than this build.
var ErrSchemaTooNew = errors.New("indexstore: database schema is newer than this build")

// ErrUnknownDialect reports an unsupported Dialect.
var ErrUnknownDialect = errors.New("indexstore: unknown SQL dialect")

// Store reads and writes index blobs in an existing *sql.DB. It creates its
// tables on first use and is safe for concurrent use (database/sql handles
// connection pooling; Put uses a transaction).
type Store struct {
	db      *sql.DB
	dialect Dialect
}

// New validates the dialect, creates the tables when absent, and checks or
// migrates the schema version.
func New(db *sql.DB, dialect Dialect) (*Store, error) {
	if dialect != SQLite && dialect != Postgres {
		return nil, fmt.Errorf("%w: %s", ErrUnknownDialect, dialect)
	}
	if db == nil {
		return nil, errors.New("indexstore: nil database handle")
	}
	s := &Store{db: db, dialect: dialect}
	if err := s.init(); err != nil {
		return nil, err
	}
	return s, nil
}

// init creates the metadata table, then resolves the schema version:
// absent -> fresh database at SchemaVersion; equal -> ensure the blob table;
// older -> migrate; newer -> ErrSchemaTooNew.
func (s *Store) init() error {
	if _, err := s.db.Exec(createMetaTableSQL(s.dialect)); err != nil {
		return fmt.Errorf("indexstore: create metadata table: %w", err)
	}
	var version int
	err := s.db.QueryRow(selectSchemaVersionSQL(s.dialect)).Scan(&version)
	switch {
	case errors.Is(err, sql.ErrNoRows):
		if _, err := s.db.Exec(insertSchemaVersionSQL(s.dialect), SchemaVersion); err != nil {
			return fmt.Errorf("indexstore: record schema version: %w", err)
		}
		if _, err := s.db.Exec(createIndexTableSQL(s.dialect)); err != nil {
			return fmt.Errorf("indexstore: create index table: %w", err)
		}
		return nil
	case err != nil:
		return fmt.Errorf("indexstore: read schema version: %w", err)
	}
	if version > SchemaVersion {
		return fmt.Errorf("%w: database %d, build %d", ErrSchemaTooNew, version, SchemaVersion)
	}
	if version < 0 {
		return fmt.Errorf("indexstore: invalid schema version %d", version)
	}
	if version < SchemaVersion {
		if err := s.migrate(version); err != nil {
			return err
		}
		if _, err := s.db.Exec(updateSchemaVersionSQL(s.dialect), SchemaVersion); err != nil {
			return fmt.Errorf("indexstore: update schema version: %w", err)
		}
	}
	if _, err := s.db.Exec(createIndexTableSQL(s.dialect)); err != nil {
		return fmt.Errorf("indexstore: create index table: %w", err)
	}
	return nil
}

// migrate applies every step from version to SchemaVersion. Version 0 is a
// database created before the blob table existed; the step only has to create
// it (the caller then records SchemaVersion).
func (s *Store) migrate(version int) error {
	for v := version; v < SchemaVersion; v++ {
		switch v {
		case 0:
			if _, err := s.db.Exec(createIndexTableSQL(s.dialect)); err != nil {
				return fmt.Errorf("indexstore: migrate schema %d: %w", v, err)
			}
		default:
			return fmt.Errorf("indexstore: no migration from schema %d", v)
		}
	}
	return nil
}

// Get returns the blob stored for (id, version). A missing row is (nil, false,
// nil); any database failure is an error.
func (s *Store) Get(ctx context.Context, id, version string) (blob []byte, ok bool, err error) {
	err = s.db.QueryRowContext(ctx, getSQL(s.dialect), id, version).Scan(&blob)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, false, nil
	}
	if err != nil {
		return nil, false, err
	}
	return blob, true, nil
}

// Put stores blob for (id, version, format) and, in the same transaction,
// deletes every other version of id. Re-putting the same (id, version)
// overwrites in place.
func (s *Store) Put(ctx context.Context, id, version, format string, blob []byte) error {
	// A nil []byte binds as SQL NULL and violates NOT NULL; an empty blob is
	// a legitimate value (an encoded asset is never empty, but Get/Put are a
	// generic byte store).
	if blob == nil {
		blob = []byte{}
	}
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback() }()
	if _, err := tx.ExecContext(ctx, deleteOtherVersionsSQL(s.dialect), id, version); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, putSQL(s.dialect), id, version, format, blob, time.Now().Unix()); err != nil {
		return err
	}
	return tx.Commit()
}

func placeholder(d Dialect, n int) string {
	if d == Postgres {
		return fmt.Sprintf("$%d", n)
	}
	return "?"
}

func blobType(d Dialect) string {
	if d == Postgres {
		return "BYTEA"
	}
	return "BLOB"
}

func createdAtType(d Dialect) string {
	if d == Postgres {
		return "BIGINT"
	}
	return "INTEGER"
}

func createIndexTableSQL(d Dialect) string {
	return fmt.Sprintf(`CREATE TABLE IF NOT EXISTS vod_index (
	id TEXT NOT NULL,
	version TEXT NOT NULL,
	format TEXT NOT NULL,
	blob %s NOT NULL,
	created_at %s NOT NULL,
	PRIMARY KEY (id, version)
)`, blobType(d), createdAtType(d))
}

func createMetaTableSQL(d Dialect) string {
	return `CREATE TABLE IF NOT EXISTS vod_index_meta (schema_version INTEGER NOT NULL)`
}

func selectSchemaVersionSQL(d Dialect) string {
	return `SELECT schema_version FROM vod_index_meta LIMIT 1`
}

func insertSchemaVersionSQL(d Dialect) string {
	return "INSERT INTO vod_index_meta (schema_version) VALUES (" + placeholder(d, 1) + ")"
}

func updateSchemaVersionSQL(d Dialect) string {
	return "UPDATE vod_index_meta SET schema_version = " + placeholder(d, 1)
}

func getSQL(d Dialect) string {
	return fmt.Sprintf(`SELECT blob FROM vod_index WHERE id = %s AND version = %s`,
		placeholder(d, 1), placeholder(d, 2))
}

func deleteOtherVersionsSQL(d Dialect) string {
	return fmt.Sprintf(`DELETE FROM vod_index WHERE id = %s AND version <> %s`,
		placeholder(d, 1), placeholder(d, 2))
}

func putSQL(d Dialect) string {
	var excluded string
	if d == Postgres {
		excluded = "EXCLUDED"
	} else {
		excluded = "excluded"
	}
	return fmt.Sprintf(`INSERT INTO vod_index (id, version, format, blob, created_at) VALUES (%s, %s, %s, %s, %s)
ON CONFLICT (id, version) DO UPDATE SET format = %s.format, blob = %s.blob, created_at = %s.created_at`,
		placeholder(d, 1), placeholder(d, 2), placeholder(d, 3), placeholder(d, 4), placeholder(d, 5),
		excluded, excluded, excluded)
}
