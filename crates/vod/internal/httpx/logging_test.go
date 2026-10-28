package httpx

// Backlog C7: subtitle tracks dropped over a cue or byte cap must log through
// the embedder's logger, not the global log package. The production path in
// engine.go still calls log.Printf and is fenced behind b2-index-followups, so
// the assertion is written and skipped until that conversion lands.

import (
	"bytes"
	"log"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// TestGlobalLogSilentOnSubtitleCapDrop pins that dropping a subtitle track
// over the cue cap writes nothing to the global log.
func TestGlobalLogSilentOnSubtitleCapDrop(t *testing.T) {
	t.Skip("internal/httpx/engine.go still logs a dropped subtitle track through the global log; fenced until b2-index-followups merges")

	var buf bytes.Buffer
	old := log.Writer()
	log.SetOutput(&buf)
	defer log.SetOutput(old)

	tracks := []media.Track{{
		MediaInfo:      media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT},
		SubtitleBlocks: make([]media.SubtitleBlock, subtitles.MaxCues+1),
	}}
	var e Engine
	e.extractSubtitleDocs(nil, "item.mkv", tracks)

	if buf.Len() != 0 {
		t.Fatalf("a cap drop wrote %d bytes to the global log:\n%s", buf.Len(), buf.String())
	}
}
