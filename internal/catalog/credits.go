package catalog

import (
	"context"
	"database/sql"
	"fmt"
)

// Credit is one person's role or job for a title. ProviderID identifies the
// person at Provider; CreditID identifies the role at that provider.
type Credit struct {
	Provider, ProviderID, CreditID   string
	Name, OriginalName               string
	Gender                           int
	KnownForDepartment               string
	Popularity                       float64
	ProfilePath                      string
	Kind, Character, Department, Job string
	Order                            *int
	EpisodeCount                     int
}

// ReplaceCredits atomically replaces one provider's credits for one owner.
func (s *Store) ReplaceCredits(ctx context.Context, kind, id, provider string, credits []Credit) error {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("catalog: begin credits: %w", err)
	}
	defer tx.Rollback()
	if _, err = tx.ExecContext(ctx, s.q(`DELETE FROM credits WHERE owner_kind = ? AND owner_id = ? AND provider = ?`), kind, id, provider); err != nil {
		return fmt.Errorf("catalog: delete credits: %w", err)
	}
	for _, c := range credits {
		if c.ProviderID == "" || (c.Kind != "cast" && c.Kind != "crew") {
			return fmt.Errorf("catalog: invalid credit")
		}
		personID := newID()
		_, err = tx.ExecContext(ctx, s.q(`INSERT INTO people (id, provider, provider_id, name, original_name, gender, known_for_department, popularity, profile_path)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (provider, provider_id) DO UPDATE SET name = excluded.name, original_name = excluded.original_name, gender = excluded.gender, known_for_department = excluded.known_for_department, popularity = excluded.popularity, profile_path = excluded.profile_path`), personID, provider, c.ProviderID, c.Name, c.OriginalName, c.Gender, c.KnownForDepartment, c.Popularity, c.ProfilePath)
		if err != nil {
			return fmt.Errorf("catalog: upsert person: %w", err)
		}
		if err = tx.QueryRowContext(ctx, s.q(`SELECT id FROM people WHERE provider = ? AND provider_id = ?`), provider, c.ProviderID).Scan(&personID); err != nil {
			return fmt.Errorf("catalog: find person: %w", err)
		}
		_, err = tx.ExecContext(ctx, s.q(`INSERT INTO credits (id, owner_kind, owner_id, provider, person_id, provider_credit_id, kind, character_name, department, job, billing_order, episode_count) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`), newID(), kind, id, provider, personID, c.CreditID, c.Kind, c.Character, c.Department, c.Job, c.Order, c.EpisodeCount)
		if err != nil {
			return fmt.Errorf("catalog: insert credit: %w", err)
		}
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("catalog: commit credits: %w", err)
	}
	return nil
}

// ListCredits returns a bounded, deterministic list for one owner and kind.
func (s *Store) ListCredits(ctx context.Context, ownerKind, ownerID, kind string, limit int) ([]Credit, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT p.provider, p.provider_id, c.provider_credit_id, p.name, p.original_name, p.gender, p.known_for_department, p.popularity, p.profile_path, c.kind, c.character_name, c.department, c.job, c.billing_order, c.episode_count FROM credits c JOIN people p ON p.id = c.person_id WHERE c.owner_kind = ? AND c.owner_id = ? AND c.kind = ? ORDER BY CASE WHEN c.billing_order IS NULL THEN 1 ELSE 0 END, c.billing_order, p.name, p.provider, p.provider_id, c.provider_credit_id, c.character_name, c.department, c.job LIMIT ?`), ownerKind, ownerID, kind, limit)
	if err != nil {
		return nil, fmt.Errorf("catalog: list credits: %w", err)
	}
	defer rows.Close()
	out := []Credit{}
	for rows.Next() {
		var c Credit
		var order sql.NullInt64
		if err := rows.Scan(&c.Provider, &c.ProviderID, &c.CreditID, &c.Name, &c.OriginalName, &c.Gender, &c.KnownForDepartment, &c.Popularity, &c.ProfilePath, &c.Kind, &c.Character, &c.Department, &c.Job, &order, &c.EpisodeCount); err != nil {
			return nil, fmt.Errorf("catalog: scan credit: %w", err)
		}
		if order.Valid {
			n := int(order.Int64)
			c.Order = &n
		}
		out = append(out, c)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list credits: %w", err)
	}
	return out, nil
}
