package catalog

import (
	"context"
	"database/sql"
	"fmt"
	"strings"
)

// LibraryPatch describes the library fields to change. A nil field is left
// untouched.
type LibraryPatch struct {
	Name          *string
	ScanIntervalS *int
	AutoMetadata  *bool
}

// UpdateLibrary applies patch to the library with the given id and returns the
// updated row. It returns ErrNotFound when no such library exists.
func (s *Store) UpdateLibrary(ctx context.Context, id string, patch LibraryPatch) (Library, error) {
	var (
		sets []string
		args []any
	)
	if patch.Name != nil {
		sets = append(sets, "name = ?")
		args = append(args, *patch.Name)
	}
	if patch.ScanIntervalS != nil {
		sets = append(sets, "scan_interval_s = ?")
		args = append(args, *patch.ScanIntervalS)
	}
	if patch.AutoMetadata != nil {
		v := 0
		if *patch.AutoMetadata {
			v = 1
		}
		sets = append(sets, "auto_metadata = ?")
		args = append(args, v)
	}
	if len(sets) > 0 {
		args = append(args, id)
		err := s.inTx(ctx, func(tx *sql.Tx) error {
			if _, err := tx.ExecContext(ctx, s.q("UPDATE libraries SET "+strings.Join(sets, ", ")+" WHERE id = ?"), args...); err != nil {
				return err
			}
			return s.touchLibrary(ctx, tx, id)
		}, IndexRef{Kind: IndexLibrary, ID: id})
		if err != nil {
			return Library{}, fmt.Errorf("catalog: update library: %w", err)
		}
	}
	return s.GetLibrary(ctx, id)
}
