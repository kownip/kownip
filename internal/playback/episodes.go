package playback

import (
	"context"
	"errors"
	"fmt"

	"github.com/kownip/moss/internal/catalog"
)

// NextEpisode identifies the episode that follows another one. It is the shape
// both the playback start response and continue-watching expose.
type NextEpisode struct {
	ID           string `json:"id"`
	SeriesID     string `json:"series_id"`
	SeasonID     string `json:"season_id"`
	SeasonNumber int    `json:"season_number"`
	Number       int    `json:"number"`
	Title        string `json:"title"`
}

// FindNextEpisode returns the episode that follows episodeID in the series.
//
// The rule is ordering by season number, then episode number: within the same
// season the episode with the next higher number; at the end of a season the
// first episode of the next season by number, skipping seasons that have no
// episodes; after the last episode of the last season there is none. Specials
// are season 0 and therefore sort before season 1 rather than after it.
//
// A missing episode or season is reported as "no next episode" instead of an
// error, so a concurrent deletion cannot break playback.
func FindNextEpisode(ctx context.Context, store *catalog.Store, episodeID string) (NextEpisode, bool, error) {
	ep, err := store.GetEpisode(ctx, episodeID)
	if errors.Is(err, catalog.ErrNotFound) {
		return NextEpisode{}, false, nil
	}
	if err != nil {
		return NextEpisode{}, false, fmt.Errorf("playback: next episode: get episode %s: %w", episodeID, err)
	}
	season, err := store.GetSeason(ctx, ep.SeasonID)
	if errors.Is(err, catalog.ErrNotFound) {
		return NextEpisode{}, false, nil
	}
	if err != nil {
		return NextEpisode{}, false, fmt.Errorf("playback: next episode: get season %s: %w", ep.SeasonID, err)
	}

	episodes, err := store.ListEpisodes(ctx, ep.SeasonID)
	if err != nil {
		return NextEpisode{}, false, fmt.Errorf("playback: next episode: list season %s: %w", ep.SeasonID, err)
	}
	if next, ok := nextInSeason(episodes, ep.Number, season.Number); ok {
		return next, true, nil
	}

	seasons, err := store.ListSeasons(ctx, ep.SeriesID)
	if err != nil {
		return NextEpisode{}, false, fmt.Errorf("playback: next episode: list seasons of %s: %w", ep.SeriesID, err)
	}
	for _, candidate := range seasons {
		if candidate.Number <= season.Number {
			continue
		}
		episodes, err := store.ListEpisodes(ctx, candidate.ID)
		if err != nil {
			return NextEpisode{}, false, fmt.Errorf("playback: next episode: list season %s: %w", candidate.ID, err)
		}
		if next, ok := nextInSeason(episodes, -1, candidate.Number); ok {
			return next, true, nil
		}
	}
	return NextEpisode{}, false, nil
}

// nextInSeason returns the lowest-numbered episode above after in episodes,
// which must be ordered by number. after < 0 means "the first episode".
func nextInSeason(episodes []catalog.Episode, after, seasonNumber int) (NextEpisode, bool) {
	for _, ep := range episodes {
		if ep.Number <= after {
			continue
		}
		return NextEpisode{
			ID:           ep.ID,
			SeriesID:     ep.SeriesID,
			SeasonID:     ep.SeasonID,
			SeasonNumber: seasonNumber,
			Number:       ep.Number,
			Title:        ep.Title,
		}, true
	}
	return NextEpisode{}, false
}
