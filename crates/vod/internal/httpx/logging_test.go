package httpx

// Backlog C7: subtitle tracks dropped over a cue or byte cap must log through
// the embedder's logger at Warn, not the global log package.

import (
	"bytes"
	"context"
	"log"
	"log/slog"
	"sync"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// recordHandler keeps every record at or above its level.
type recordHandler struct {
	mu   sync.Mutex
	recs []slog.Record
}

func (h *recordHandler) Enabled(_ context.Context, l slog.Level) bool { return l >= slog.LevelDebug }
func (h *recordHandler) Handle(_ context.Context, r slog.Record) error {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.recs = append(h.recs, r.Clone())
	return nil
}
func (h *recordHandler) WithAttrs([]slog.Attr) slog.Handler { return h }
func (h *recordHandler) WithGroup(string) slog.Handler      { return h }

func (h *recordHandler) matching(msg string) []slog.Record {
	h.mu.Lock()
	defer h.mu.Unlock()
	var out []slog.Record
	for _, r := range h.recs {
		if r.Message == msg {
			out = append(out, r)
		}
	}
	return out
}

// TestGlobalLogSilentOnSubtitleCapDrop pins that dropping a subtitle track
// over the cue cap writes nothing to the global log and one Warn record to the
// engine's logger.
func TestGlobalLogSilentOnSubtitleCapDrop(t *testing.T) {
	var buf bytes.Buffer
	old := log.Writer()
	log.SetOutput(&buf)
	defer log.SetOutput(old)

	h := &recordHandler{}
	e := &Engine{}
	e.SetLogger(slog.New(h))

	tracks := []media.Track{{
		MediaInfo:      media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT, TrackID: 7},
		SubtitleBlocks: make([]media.SubtitleBlock, subtitles.MaxCues+1),
	}}
	e.extractSubtitleDocs(nil, "item.mkv", tracks)

	if buf.Len() != 0 {
		t.Fatalf("a cap drop wrote %d bytes to the global log:\n%s", buf.Len(), buf.String())
	}
	recs := h.matching("vod: subtitle track dropped")
	if len(recs) != 1 {
		t.Fatalf("dropped-track records = %d, want 1", len(recs))
	}
	if recs[0].Level != slog.LevelWarn {
		t.Errorf("dropped-track level = %v, want warn", recs[0].Level)
	}
}
