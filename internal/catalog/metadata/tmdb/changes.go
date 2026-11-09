package tmdb

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/catalog/metadata"
)

var _ metadata.ChangesProvider = (*Client)(nil)

// changesWindow is the longest range TMDB's changes endpoints accept (14 days).
const changesWindow = 14 * 24 * time.Hour

// maxChangePages bounds a feed read; at 100 ids a page this is far more than a
// two-week change list of TMDB ever holds for one call.
const maxChangePages = 500

// ChangesWindow implements metadata.ChangesProvider.
func (c *Client) ChangesWindow() time.Duration { return changesWindow }

// MovieChanges implements metadata.ChangesProvider with /movie/changes.
func (c *Client) MovieChanges(ctx context.Context, since, until time.Time) ([]string, error) {
	return c.changes(ctx, "/movie/changes", since, until)
}

// SeriesChanges implements metadata.ChangesProvider with /tv/changes.
func (c *Client) SeriesChanges(ctx context.Context, since, until time.Time) ([]string, error) {
	return c.changes(ctx, "/tv/changes", since, until)
}

func (c *Client) changes(ctx context.Context, path string, since, until time.Time) ([]string, error) {
	if earliest := until.Add(-changesWindow); since.Before(earliest) {
		since = earliest
	}
	var ids []string
	for page := 1; page <= maxChangePages; page++ {
		body, err := c.get(ctx, path, url.Values{
			"start_date": {since.UTC().Format(time.DateOnly)},
			"end_date":   {until.UTC().Format(time.DateOnly)},
			"page":       {strconv.Itoa(page)},
		})
		if err != nil {
			return nil, err
		}
		var r struct {
			Results []struct {
				ID int64 `json:"id"`
			} `json:"results"`
			TotalPages int `json:"total_pages"`
		}
		if err := json.Unmarshal(body, &r); err != nil {
			return nil, fmt.Errorf("tmdb: decode %s: %w", path, err)
		}
		for _, it := range r.Results {
			ids = append(ids, strconv.FormatInt(it.ID, 10))
		}
		if page >= r.TotalPages {
			break
		}
	}
	return ids, nil
}
