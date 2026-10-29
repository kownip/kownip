package server

import (
	"fmt"
	"net/http"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

// mockStreams is the streams body for n open sessions: deterministic, newest
// first, and cycling through the three shapes the streams section shows, a
// direct play, a transcode with its reason, and an idle direct play of an
// episode. Only the relative times depend on the clock.
func mockStreams(n int, now time.Time) map[string]any {
	items := []any{}
	for i := 0; i < n && i < 50; i++ {
		started := now.Add(-time.Duration(i+1) * 7 * time.Minute)
		item := map[string]any{
			"id": fmt.Sprintf("mock-session-%02d", i+1), "user": map[string]any{"id": "local", "name": "local"},
			"started_at": started, "last_seen_at": now.Add(-2 * time.Second), "idle": false,
		}
		// Two of the three shapes name their client; the transcode does not,
		// so the streams section shows both cases.
		switch i % 3 {
		case 0:
			item["client"] = map[string]any{"name": "Living room TV"}
			item["item"] = map[string]any{"id": "mock-movie-alien", "kind": "movie", "title": "Alien", "year": 1979}
			item["mode"] = "remux"
			item["protocol"] = "hls"
			item["packager"] = "fmp4"
			item["duration_ms"] = 6960000
			item["video"] = map[string]any{"codec": "h264", "width": 1920, "height": 1080}
			item["audio"] = map[string]any{"codec": "aac", "channels": 2, "language": "eng"}
			item["bitrate_bps"] = 6200000
			// Saved after the session started, so the position is shown.
			item["position_ms"] = 2700000
		case 1:
			item["item"] = map[string]any{"id": "mock-movie-arrival", "kind": "movie", "title": "Arrival", "year": 2016}
			item["mode"] = "transcode"
			item["transcode_reason"] = "quality"
			item["protocol"] = "hls"
			item["packager"] = "mpegts"
			item["duration_ms"] = 6960000
			item["video"] = map[string]any{"codec": "hevc", "width": 3840, "height": 2160}
			item["audio"] = map[string]any{"codec": "ac3", "channels": 6, "language": "eng"}
			item["output"] = map[string]any{"video_codec": "h264", "max_height": 720, "bitrate_bps": 4000000}
			item["bitrate_bps"] = 3900000
		default:
			item["client"] = map[string]any{"name": "Bedroom laptop"}
			item["item"] = map[string]any{
				"id": "mock-episode-pilot", "kind": "episode", "title": "Dulcinea",
				"series_title": "The Expanse", "season": 1, "episode": 1, "year": 2015,
			}
			item["mode"] = "remux"
			item["idle"] = true
			item["last_seen_at"] = now.Add(-2 * time.Minute)
			item["protocol"] = "dash"
			item["packager"] = "fmp4"
			item["duration_ms"] = 2640000
			item["video"] = map[string]any{"codec": "h264", "width": 1920, "height": 1080}
			item["audio"] = map[string]any{"codec": "aac", "channels": 2, "language": "eng"}
		}
		items = append(items, item)
	}
	// Every third session, from the second, transcodes: (n+1)/3 of n.
	return map[string]any{"active": n, "transcodes": (n + 1) / 3, "items": items}
}

// getStreams serves GET /api/v1/admin/streams with the scenario's session count.
func (s *Server) getStreams(w http.ResponseWriter, r *http.Request) error {
	s.mu.RLock()
	n := s.view.streams
	s.mu.RUnlock()
	api.WriteJSON(w, http.StatusOK, mockStreams(n, time.Now().UTC()))
	return nil
}
