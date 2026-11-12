package progress

import (
	"context"
	"errors"
	"fmt"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/playback"
)

// Summary is the item data continue-watching needs to render a card. For an
// episode it is the series title and year, because the card represents the
// show; the episode itself is identified by ID and the next episode object.
type Summary struct {
	ID       string
	SeriesID string
	Title    string
	Year     int
}

// Items is the catalog view the progress handler needs. It is deliberately
// consumer-defined so HTTP tests do not need a database. Kind is one of
// KindMovie or KindEpisode.
type Items interface {
	// ItemKind reports which kind of owner id names.
	ItemKind(ctx context.Context, id string) (kind string, ok bool, err error)
	// FileExists reports whether fileID belongs to the item.
	FileExists(ctx context.Context, kind, itemID, fileID string) (bool, error)
	// Summary returns the card data for an item.
	Summary(ctx context.Context, kind, id string) (Summary, error)
	// NextEpisode returns the episode that follows episodeID.
	NextEpisode(ctx context.Context, episodeID string) (playback.NextEpisode, bool, error)
	// SeriesEpisodes returns the ids of every episode of a series in watch
	// order: seasons by number, then episodes by number. ok is false when the
	// series does not exist.
	SeriesEpisodes(ctx context.Context, seriesID string) (ids []string, ok bool, err error)
}

// CatalogItems adapts the catalog store to Items.
func CatalogItems(store *catalog.Store) Items {
	return catalogItems{store: store}
}

type catalogItems struct {
	store *catalog.Store
}

func (c catalogItems) ItemKind(ctx context.Context, id string) (string, bool, error) {
	if _, err := c.store.GetMovie(ctx, id); err == nil {
		return KindMovie, true, nil
	} else if !errors.Is(err, catalog.ErrNotFound) {
		return "", false, fmt.Errorf("progress: item kind: %w", err)
	}
	if _, err := c.store.GetEpisode(ctx, id); err == nil {
		return KindEpisode, true, nil
	} else if !errors.Is(err, catalog.ErrNotFound) {
		return "", false, fmt.Errorf("progress: item kind: %w", err)
	}
	return "", false, nil
}

func (c catalogItems) FileExists(ctx context.Context, kind, itemID, fileID string) (bool, error) {
	var (
		files []catalog.VideoFile
		err   error
	)
	switch kind {
	case KindMovie:
		files, err = c.store.ListMovieFiles(ctx, itemID)
	case KindEpisode:
		files, err = c.store.ListEpisodeFiles(ctx, itemID)
	default:
		return false, nil
	}
	if err != nil {
		return false, fmt.Errorf("progress: item file exists: %w", err)
	}
	for _, f := range files {
		if f.ID == fileID {
			return true, nil
		}
	}
	return false, nil
}

func (c catalogItems) Summary(ctx context.Context, kind, id string) (Summary, error) {
	switch kind {
	case KindMovie:
		m, err := c.store.GetMovie(ctx, id)
		if err != nil {
			return Summary{}, fmt.Errorf("progress: movie summary: %w", err)
		}
		return Summary{ID: m.ID, Title: m.Title, Year: m.Year}, nil
	case KindEpisode:
		ep, err := c.store.GetEpisode(ctx, id)
		if err != nil {
			return Summary{}, fmt.Errorf("progress: episode summary: %w", err)
		}
		series, err := c.store.GetSeries(ctx, ep.SeriesID)
		if err != nil {
			return Summary{}, fmt.Errorf("progress: episode summary: %w", err)
		}
		return Summary{ID: ep.ID, SeriesID: series.ID, Title: series.Title, Year: series.Year}, nil
	default:
		return Summary{}, fmt.Errorf("progress: summary: unknown owner kind %q", kind)
	}
}

func (c catalogItems) NextEpisode(ctx context.Context, episodeID string) (playback.NextEpisode, bool, error) {
	return playback.FindNextEpisode(ctx, c.store, episodeID)
}

func (c catalogItems) SeriesEpisodes(ctx context.Context, seriesID string) ([]string, bool, error) {
	if _, err := c.store.GetSeries(ctx, seriesID); errors.Is(err, catalog.ErrNotFound) {
		return nil, false, nil
	} else if err != nil {
		return nil, false, fmt.Errorf("progress: series episodes: %w", err)
	}
	seasons, err := c.store.ListSeasons(ctx, seriesID)
	if err != nil {
		return nil, false, fmt.Errorf("progress: series episodes: %w", err)
	}
	ids := make([]string, 0)
	for _, season := range seasons {
		episodes, err := c.store.ListEpisodes(ctx, season.ID)
		if err != nil {
			return nil, false, fmt.Errorf("progress: series episodes: %w", err)
		}
		for _, ep := range episodes {
			ids = append(ids, ep.ID)
		}
	}
	return ids, true, nil
}
