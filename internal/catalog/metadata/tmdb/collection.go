package tmdb

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
)

// collectionDetails is GET /collection/{id}. The movie details name the
// collection but carry no overview; this call adds it.
type collectionDetails struct {
	Overview string `json:"overview"`
}

// collectionOverview returns the overview of TMDB collection id. Every movie of
// a film series names the same collection, so the answer is kept for the life
// of the client. Callers treat an error as "no overview": the overview is
// optional and must not fail the movie.
func (c *Client) collectionOverview(ctx context.Context, id int) (string, error) {
	c.collMu.Lock()
	overview, ok := c.overviews[id]
	c.collMu.Unlock()
	if ok {
		return overview, nil
	}

	body, err := c.get(ctx, fmt.Sprintf("/collection/%d", id), url.Values{"language": {c.language}})
	if err != nil {
		return "", err
	}
	var d collectionDetails
	if err := json.Unmarshal(body, &d); err != nil {
		return "", fmt.Errorf("tmdb: decode collection %d: %w", id, err)
	}

	c.collMu.Lock()
	c.overviews[id] = d.Overview
	c.collMu.Unlock()
	return d.Overview, nil
}
