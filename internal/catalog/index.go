package catalog

import (
	"context"
	"database/sql"
	"fmt"
)

// IndexLibrary is the IndexRef kind of a library; the other kinds are the
// owner kinds OwnerMovie, OwnerSeries and OwnerEpisode.
const IndexLibrary = "library"

// IndexRef names one catalog row whose search entry must be brought up to date.
type IndexRef struct {
	Kind string // IndexLibrary, OwnerMovie, OwnerSeries or OwnerEpisode
	ID   string
	// Tree also refreshes the series' episodes, whose entries carry the
	// series title. Only meaningful for OwnerSeries.
	Tree bool
}

// Indexer keeps a search index in step with the catalog. Every method runs in
// the caller's transaction, so the index never lags a write and a rolled back
// write leaves no trace in it.
type Indexer interface {
	// Reindex rewrites the entries of refs from the rows they name; a row that
	// no longer exists loses its entry.
	Reindex(ctx context.Context, tx *sql.Tx, refs ...IndexRef) error
	// DropLibrary deletes every entry of the library.
	DropLibrary(ctx context.Context, tx *sql.Tx, libraryID string) error
	// PruneLibrary deletes the library's entries whose rows are gone.
	PruneLibrary(ctx context.Context, tx *sql.Tx, libraryID string) error
	// TitleMatch returns a subquery selecting the ids of the library's titles
	// of ownerKind whose title matches search, for use as "id IN (...)". The
	// query must be rebound before it runs.
	TitleMatch(ownerKind, libraryID, search string) (query string, args []any)
}

// SetIndexer makes the store keep idx up to date on every catalog write, and
// answer title searches from it. A nil idx (the default) turns both off.
func (s *Store) SetIndexer(idx Indexer) { s.index = idx }

// reindex refreshes refs in tx when an indexer is set.
func (s *Store) reindex(ctx context.Context, tx *sql.Tx, refs ...IndexRef) error {
	if s.index == nil || len(refs) == 0 {
		return nil
	}
	if err := s.index.Reindex(ctx, tx, refs...); err != nil {
		return fmt.Errorf("catalog: search index: %w", err)
	}
	return nil
}

// inTx runs fn in a transaction followed by a reindex of refs. Without an
// indexer it still runs fn in a transaction, which is harmless.
func (s *Store) inTx(ctx context.Context, fn func(tx *sql.Tx) error, refs ...IndexRef) error {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := fn(tx); err != nil {
		return err
	}
	if err := s.reindex(ctx, tx, refs...); err != nil {
		return err
	}
	return tx.Commit()
}

// fileOwnerRefs is the reindex set for a change to a file owned by
// (ownerKind, ownerID): the owner itself, whose visibility depends on having
// a live file. An episode's entry refresh also refreshes its series.
func fileOwnerRefs(ownerKind, ownerID string) []IndexRef {
	if ownerKind == "" || ownerID == "" {
		return nil
	}
	return []IndexRef{{Kind: ownerKind, ID: ownerID}}
}
