package progress

import (
	"context"
	"net/http"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/playback"
)

// seriesProgressItem is the progress of one episode of a series. Episodes with
// no progress are left out of the list.
type seriesProgressItem struct {
	EpisodeID  string `json:"episode_id"`
	PositionMS int64  `json:"position_ms"`
	DurationMS int64  `json:"duration_ms"`
	Watched    bool   `json:"watched"`
}

type seriesProgressResponse struct {
	Items []seriesProgressItem `json:"items"`
	// NextEpisodeID is absent when the series has no episodes or every episode
	// is watched.
	NextEpisodeID string `json:"next_episode_id,omitempty"`
}

// seriesProgress answers GET /api/v1/series/{id}/progress: the signed-in user's
// progress for every episode of the series, in season and episode order, and
// the episode to watch next.
func (h *Handler) seriesProgress(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	ctx := r.Context()
	episodes, ok, err := h.items.SeriesEpisodes(ctx, id)
	if err != nil {
		return err
	}
	if !ok {
		return api.NotFound("series %q not found", id)
	}
	if err := h.guardSeries(ctx, id); err != nil {
		return err
	}
	user := playback.UserID(ctx)
	revision, err := h.store.revision(ctx, user)
	if err != nil {
		return err
	}
	// The ordered episode IDs are also a dependency: catalog changes can alter
	// the next episode without changing this user's progress.
	version := struct {
		Format   string
		User     string
		Revision int64
		Episodes []string
	}{"series-progress-v1", user, revision, episodes}
	if done, err := api.RevalidateVersion(w, r, version); done || err != nil {
		return err
	}
	entries, err := h.store.ListForOwners(ctx, user, KindEpisode, episodes)
	if err != nil {
		return err
	}
	byEpisode := make(map[string]Entry, len(entries))
	for _, e := range entries {
		byEpisode[e.OwnerID] = e
	}

	items := make([]seriesProgressItem, 0, len(entries))
	for _, episodeID := range episodes {
		e, ok := byEpisode[episodeID]
		if !ok {
			continue
		}
		items = append(items, seriesProgressItem{
			EpisodeID:  e.OwnerID,
			PositionMS: e.PositionMS,
			DurationMS: e.DurationMS,
			Watched:    e.Watched,
		})
	}
	next := nextEpisodeID(episodes, func(episodeID string) bool {
		return byEpisode[episodeID].Watched
	})
	api.WriteJSON(w, http.StatusOK, seriesProgressResponse{Items: items, NextEpisodeID: next})
	return nil
}

// nextEpisodeID picks the episode to watch next from the episode ids in watch
// order. It is the first unwatched episode after the last watched one. When
// nothing follows the last watched episode, it is the first unwatched episode
// of the series, so an episode skipped earlier is not lost. With nothing
// watched that is the first episode; "" means every episode is watched.
func nextEpisodeID(episodes []string, watched func(episodeID string) bool) string {
	last := -1
	for i, id := range episodes {
		if watched(id) {
			last = i
		}
	}
	for _, id := range episodes[last+1:] {
		if !watched(id) {
			return id
		}
	}
	for _, id := range episodes {
		if !watched(id) {
			return id
		}
	}
	return ""
}

// guardSeries answers not found for a series in a library the user may not see.
func (h *Handler) guardSeries(ctx context.Context, id string) error {
	if h.access == nil {
		return nil
	}
	visible, err := identity.Visible(ctx, h.access)
	if err != nil {
		return err
	}
	ok, err := h.canSeeItem(ctx, visible, catalog.OwnerSeries, id)
	if err != nil {
		return err
	}
	if !ok {
		return api.NotFound("series %q not found", id)
	}
	return nil
}
