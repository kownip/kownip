package server

import (
	"context"
	"net/http"
	"testing"

	"github.com/kownip/moss/internal/catalog"
)

// TestSeriesProgressThroughTheStore runs the series progress route on the real
// catalog: episodes are read in season then episode order from the database.
func TestSeriesProgressThroughTheStore(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	f := e.fixture()
	ctx := context.Background()

	// A second episode, and a special (season 0) that must come first.
	second := catalog.Episode{SeriesID: f.series, SeasonID: f.season, Number: 2, Title: "Two"}
	if err := e.app.Store.SaveEpisode(ctx, &second); err != nil {
		t.Fatal(err)
	}
	special := catalog.Season{SeriesID: f.series, Number: 0}
	if err := e.app.Store.CreateSeason(ctx, &special); err != nil {
		t.Fatal(err)
	}
	sp := catalog.Episode{SeriesID: f.series, SeasonID: special.ID, Number: 1, Title: "Special"}
	if err := e.app.Store.SaveEpisode(ctx, &sp); err != nil {
		t.Fatal(err)
	}

	path := "/api/v1/series/" + f.series + "/progress"
	status, body, _ := e.call("GET", path, nil)
	if status != http.StatusOK {
		t.Fatalf("GET %s = %d %v", path, status, body)
	}
	if items := body["items"].([]any); len(items) != 0 || body["next_episode_id"] != sp.ID {
		t.Errorf("nothing watched: items %v, next %v; want none and the special %s", items, body["next_episode_id"], sp.ID)
	}

	status, _, _ = e.call("PUT", "/api/v1/items/"+sp.ID+"/progress", obj{"position_ms": 1000, "duration_ms": 1000})
	if status != http.StatusOK {
		t.Fatalf("heartbeat = %d", status)
	}
	status, body, _ = e.call("GET", path, nil)
	if status != http.StatusOK {
		t.Fatalf("GET %s = %d %v", path, status, body)
	}
	items := body["items"].([]any)
	if len(items) != 1 || items[0].(obj)["episode_id"] != sp.ID || items[0].(obj)["watched"] != true {
		t.Errorf("items = %v, want the watched special", items)
	}
	if body["next_episode_id"] != f.episode {
		t.Errorf("next_episode_id = %v, want %s (episode 1 of season 1)", body["next_episode_id"], f.episode)
	}

	if status, body, _ := e.call("GET", "/api/v1/series/nope/progress", nil); status != http.StatusNotFound || str(body, "error", "code") != "not_found" {
		t.Errorf("missing series = %d %v", status, body)
	}
}
