package browse

import (
	"context"
)

const creditLimit = 50

type creditJSON struct {
	Provider           string  `json:"provider"`
	ProviderID         string  `json:"provider_id"`
	CreditID           string  `json:"credit_id"`
	Name               string  `json:"name"`
	OriginalName       string  `json:"original_name"`
	Gender             int     `json:"gender"`
	KnownForDepartment string  `json:"known_for_department"`
	Popularity         float64 `json:"popularity"`
	ProfilePath        string  `json:"profile_path"`
	Character          string  `json:"character"`
	Department         string  `json:"department"`
	Job                string  `json:"job"`
	Order              *int    `json:"order"`
	EpisodeCount       int     `json:"episode_count"`
}

func (h *Handler) credits(ctx context.Context, ownerKind, id string) (cast, crew []creditJSON, err error) {
	convert := func(kind string) ([]creditJSON, error) {
		cs, err := h.store.ListCredits(ctx, ownerKind, id, kind, creditLimit)
		if err != nil {
			return nil, err
		}
		out := make([]creditJSON, 0, len(cs))
		for _, c := range cs {
			out = append(out, creditJSON{c.Provider, c.ProviderID, c.CreditID, c.Name, c.OriginalName, c.Gender, c.KnownForDepartment, c.Popularity, c.ProfilePath, c.Character, c.Department, c.Job, c.Order, c.EpisodeCount})
		}
		return out, nil
	}
	cast, err = convert("cast")
	if err != nil {
		return nil, nil, err
	}
	crew, err = convert("crew")
	return
}
