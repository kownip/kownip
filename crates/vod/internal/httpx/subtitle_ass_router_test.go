package httpx

// Task B4a, part 3: sub-t<N>.ass parses under all three prefixes, with N the
// 1-based per-type subtitle number.

import (
	"net/http"
	"testing"
)

func TestParseSubtitleASSRoute(t *testing.T) {
	for _, uri := range []string{
		"/hls/anime.mkv/sub-t3.ass",
		"/hlsfmp4/anime.mkv/sub-t3.ass",
		"/dash/anime.mkv/sub-t3.ass",
	} {
		r := mustRoute(t, uri)
		if r.Kind != KindSubtitleASS || r.SubtitleIndex != 3 || r.ID != "anime.mkv" {
			t.Errorf("%s: kind=%v index=%d id=%q, want KindSubtitleASS index 3 id anime.mkv",
				uri, r.Kind, r.SubtitleIndex, r.ID)
		}
	}

	// N is 1-based, like the t<N> token of the .vtt routes: sub-t1.ass is the
	// first subtitle track.
	if r := mustRoute(t, "/dash/anime.mkv/sub-t1.ass"); r.SubtitleIndex != 1 {
		t.Errorf("sub-t1.ass: SubtitleIndex = %d, want 1", r.SubtitleIndex)
	}
}

// A .ass name that is not sub-t<N>.ass with a positive N is a 404. A name with
// no route at all (another extension) is the router's unidentified request, a
// 400, as for any name it does not know.
func TestParseSubtitleASSRouteRejects(t *testing.T) {
	for _, name := range []string{
		"sub-t0.ass",
		"sub-t.ass",
		"sub-tx.ass",
		"sub-t-1.ass",
		"sub-3.ass",
		"sub-t99999999999999999999999.ass",
	} {
		mustStatus(t, "/hls/anime.mkv/"+name, http.StatusNotFound)
	}
	for _, name := range []string{"sub-t3.ssa", "sub-t3.ass.bak"} {
		mustStatus(t, "/hls/anime.mkv/"+name, http.StatusBadRequest)
	}
}
