package catalog

import (
	"context"
	"fmt"
)

func (s *Store) CreditsBackfillLibraries(ctx context.Context) ([]string, error) {
	rows, err := s.conn.QueryContext(ctx, `SELECT library_id FROM credits_backfill_pending ORDER BY library_id`)
	if err != nil {
		return nil, fmt.Errorf("catalog: list credits backfill: %w", err)
	}
	defer rows.Close()
	var ids []string
	for rows.Next() {
		var id string
		if err := rows.Scan(&id); err != nil {
			return nil, err
		}
		ids = append(ids, id)
	}
	return ids, rows.Err()
}

func (s *Store) CompleteCreditsBackfillEnqueue(ctx context.Context, id string) error {
	_, err := s.conn.ExecContext(ctx, s.q(`DELETE FROM credits_backfill_pending WHERE library_id = ?`), id)
	return err
}
