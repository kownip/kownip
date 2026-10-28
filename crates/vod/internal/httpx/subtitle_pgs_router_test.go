package httpx

// Task B4b: sub-t<N>.sup parses under all three prefixes, with N the 1-based
// per-type subtitle number, exactly like sub-t<N>.ass.

import (
	"net/http"
	"testing"
)

func TestParseSubtitlePGSRoute(t *testing.T) {
	for _, uri := range []string{
		"/hls/anime.mkv/sub-t3.sup",
		"/hlsfmp4/anime.mkv/sub-t3.sup",
		"/dash/anime.mkv/sub-t3.sup",
	} {
		r := mustRoute(t, uri)
		if r.Kind != KindSubtitlePGS || r.SubtitleIndex != 3 || r.ID != "anime.mkv" {
			t.Errorf("%s: kind=%v index=%d id=%q, want KindSubtitlePGS index 3 id anime.mkv",
				uri, r.Kind, r.SubtitleIndex, r.ID)
		}
	}

	// N is 1-based, like the t<N> token of the .vtt routes: sub-t1.sup is the
	// first subtitle track.
	if r := mustRoute(t, "/dash/anime.mkv/sub-t1.sup"); r.SubtitleIndex != 1 {
		t.Errorf("sub-t1.sup: SubtitleIndex = %d, want 1", r.SubtitleIndex)
	}

	// The .ass and .sup names share the N grammar but are distinct kinds, so
	// neither route can answer the other's artifact.
	if r := mustRoute(t, "/hls/anime.mkv/sub-t3.ass"); r.Kind != KindSubtitleASS {
		t.Errorf("sub-t3.ass: kind=%v, want KindSubtitleASS", r.Kind)
	}
}

// A .sup name that is not sub-t<N>.sup with a positive N is a 404; another
// extension is the router's unidentified request (400).
func TestParseSubtitlePGSRouteRejects(t *testing.T) {
	for _, name := range []string{
		"sub-t0.sup",
		"sub-t.sup",
		"sub-tx.sup",
		"sub-t-1.sup",
		"sub-3.sup",
		"sub-t99999999999999999999999.sup",
	} {
		mustStatus(t, "/hls/anime.mkv/"+name, http.StatusNotFound)
	}
	for _, name := range []string{"sub-t3.sup.bak", "sub-t3.SUP"} {
		mustStatus(t, "/hls/anime.mkv/"+name, http.StatusBadRequest)
	}
}
