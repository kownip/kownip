// Backlog G8: a WebVTT side-file asset served over DASH.
//
// The subtitle track has no frame table (cue bodies come from the parsed
// document), so its duration must come from the document's max cue end:
// subs_en.vtt ends at 11.000 s and every manifest form reports PT11.000S.
// There is no ISO init segment for a subtitle-only asset, so init-*.mp4 is a
// client error (400, like every other unservable request shape), never the
// mp4 writer's 500.
package vod

import (
	"net/http"
	"os"
	"path/filepath"
	"testing"
)

func TestDASHSubtitleSideFileDurationAndInit(t *testing.T) {
	data, err := os.ReadFile(filepath.Join("tests", "corpus", "files", "subs_en.vtt"))
	if err != nil {
		t.Skipf("corpus fixture missing: %v", err)
	}
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "subs_en.vtt"), data, 0o644); err != nil {
		t.Fatal(err)
	}
	h := subtitleHandler(t, dir)

	// The cue table ends at 11.000 s. The side file ignores v/a track tokens
	// (subtitle tracks are filtered by codec only), so all three manifest
	// shapes list the same text set and carry the same duration.
	for _, artifact := range []string{"manifest.mpd", "manifest-v1.mpd", "manifest-a1.mpd"} {
		path := "/dash/subs_en.vtt/" + artifact
		status, contentType, body := fetchGET(t, h, path)
		if status != http.StatusOK {
			t.Fatalf("%s: status = %d, want 200\n%s", path, status, body)
		}
		if contentType != "application/dash+xml" {
			t.Errorf("%s: content type = %q", path, contentType)
		}
		if got := mpdDuration(string(body)); got != "PT11.000S" {
			t.Errorf("%s: mediaPresentationDuration = %q, want PT11.000S\n%s", path, got, body)
		}
	}

	// A subtitle-only asset advertises <BaseURL>sub-.vtt</BaseURL> and no
	// init segment. Every init URL is therefore unlisted and must be refused
	// as a client error; the MP4 writer cannot build an stsd for text.
	for _, artifact := range []string{
		"init-v1.mp4",
		"init-a1.mp4",
		"init-v1-x3.mp4",
		"init-s2-v1-x3.mp4",
	} {
		path := "/dash/subs_en.vtt/" + artifact
		status, _, body := fetchGET(t, h, path)
		if status != http.StatusBadRequest {
			t.Errorf("%s: status = %d, want 400\n%s", path, status, body)
		}
	}
}
