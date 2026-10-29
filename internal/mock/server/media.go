package server

import (
	"bytes"
	"fmt"
	"hash/fnv"
	"image"
	"image/color"
	"image/png"
	"net/http"
	"strings"

	"github.com/kownip/moss/internal/platform/api"
)

func (s *Server) movieImage(kind string) api.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) error {
		id := r.PathValue("id")
		s.mu.RLock()
		_, ok := s.state.MovieByID[id]
		ok = ok && !s.hiddenLocked(r, id)
		s.mu.RUnlock()
		if !ok {
			return api.NotFound("image not found")
		}
		return writePlaceholder(w, id+":"+kind, 96, 144)
	}
}

func (s *Server) seriesImage(kind string) api.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) error {
		id := r.PathValue("id")
		s.mu.RLock()
		_, ok := s.state.SeriesByID[id]
		ok = ok && !s.hiddenLocked(r, id)
		s.mu.RUnlock()
		if !ok {
			return api.NotFound("image not found")
		}
		w.Header().Set("Cache-Control", "public, max-age=3600")
		return writePlaceholder(w, id+":"+kind, 192, 108)
	}
}

func (s *Server) seasonImage(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.RLock()
	_, ok := s.state.SeasonByID[id]
	ok = ok && !s.hiddenLocked(r, id)
	s.mu.RUnlock()
	if !ok {
		return api.NotFound("image not found")
	}
	return writePlaceholder(w, id+":poster", 96, 144)
}

func (s *Server) episodeImage(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	s.mu.RLock()
	_, ok := s.state.EpisodeByID[id]
	ok = ok && !s.hiddenLocked(r, id)
	s.mu.RUnlock()
	if !ok {
		return api.NotFound("image not found")
	}
	return writePlaceholder(w, id+":thumb", 160, 90)
}

// writePlaceholder paints a small deterministic PNG. The colour comes from the
// key, so the same artwork looks the same on every run.
func writePlaceholder(w http.ResponseWriter, key string, width, height int) error {
	seed := colorSeed(key)
	img := image.NewRGBA(image.Rect(0, 0, width, height))
	bg := color.RGBA{R: uint8(40 + seed%120), G: uint8(40 + (seed>>8)%120), B: uint8(40 + (seed>>16)%120), A: 255}
	accent := color.RGBA{R: uint8(120 + (seed>>4)%120), G: uint8(120 + (seed>>12)%120), B: uint8(120 + (seed>>20)%120), A: 255}
	for y := 0; y < height; y++ {
		for x := 0; x < width; x++ {
			c := bg
			if (x+y)/12%2 == 0 {
				c = accent
			}
			img.Set(x, y, c)
		}
	}
	var buf bytes.Buffer
	if err := png.Encode(&buf, img); err != nil {
		return fmt.Errorf("mock: encode placeholder: %w", err)
	}
	w.Header().Set("Content-Type", "image/png")
	w.Header().Set("ETag", fmt.Sprintf("%q", key))
	w.Header().Set("Cache-Control", "public, max-age=3600")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(buf.Bytes())
	return nil
}

func colorSeed(key string) uint32 {
	h := fnv.New32a()
	_, _ = h.Write([]byte(key))
	return h.Sum32()
}

// media serves the fake HLS stream. Playback responses point here, so a client
// opens the URL exactly as returned instead of building a /video path itself.
func (s *Server) media(w http.ResponseWriter, r *http.Request) error {
	path := r.PathValue("path")
	token := r.PathValue("token")
	if token == "" {
		return api.Errorf(http.StatusUnauthorized, "invalid_token", "missing media token")
	}
	if strings.HasSuffix(path, ".ts") {
		// A lone sync byte and padding: enough for a player to fetch a segment
		// without a transcoder behind the mock.
		segment := make([]byte, 188)
		segment[0] = 0x47
		w.Header().Set("Content-Type", "video/mp2t")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(segment)
		return nil
	}
	if strings.HasSuffix(path, ".m3u8") {
		w.Header().Set("Content-Type", "application/vnd.apple.mpegurl")
		_, _ = w.Write([]byte("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n" +
			"#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:2.0,\nsegment0.ts\n#EXT-X-ENDLIST\n"))
		return nil
	}
	w.Header().Set("Content-Type", "application/octet-stream")
	_, _ = w.Write([]byte("mock media\n"))
	return nil
}
