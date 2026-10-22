// Package stub provides a canned in-memory vodapi.Engine for tests and for
// development before vod stage 8 ships the real engine.
package stub

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"

	"github.com/kownip/moss/internal/vodapi"
)

var _ vodapi.Engine = (*Engine)(nil)

// Engine is a fake vodapi.Engine backed by canned MediaInfo values.
type Engine struct {
	mu          sync.Mutex
	probes      map[string]*vodapi.MediaInfo
	source      vodapi.Source
	invalidated []string
}

// Option configures an Engine.
type Option func(*Engine)

// WithSource attaches a Source; the stub does not read from it.
func WithSource(s vodapi.Source) Option {
	return func(e *Engine) { e.source = s }
}

// New returns an Engine serving the given MediaInfo keyed by item ID.
func New(probes map[string]*vodapi.MediaInfo, opts ...Option) *Engine {
	e := &Engine{probes: make(map[string]*vodapi.MediaInfo, len(probes))}
	for id, info := range probes {
		if info != nil {
			e.probes[id] = cloneInfo(info)
		}
	}
	for _, opt := range opts {
		opt(e)
	}
	return e
}

// LoadProbeDir reads *.json probe fixtures from dir into a map keyed by ID.
func LoadProbeDir(dir string) (map[string]*vodapi.MediaInfo, error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, fmt.Errorf("vodapi/stub: read probe dir: %w", err)
	}
	probes := make(map[string]*vodapi.MediaInfo, len(entries))
	for _, entry := range entries {
		if entry.IsDir() || filepath.Ext(entry.Name()) != ".json" {
			continue
		}
		data, err := os.ReadFile(filepath.Join(dir, entry.Name()))
		if err != nil {
			return nil, fmt.Errorf("vodapi/stub: read %s: %w", entry.Name(), err)
		}
		var info vodapi.MediaInfo
		if err := json.Unmarshal(data, &info); err != nil {
			return nil, fmt.Errorf("vodapi/stub: decode %s: %w", entry.Name(), err)
		}
		if info.ID == "" {
			return nil, fmt.Errorf("vodapi/stub: %s has no id", entry.Name())
		}
		if _, ok := probes[info.ID]; ok {
			return nil, fmt.Errorf("vodapi/stub: duplicate id %q in %s", info.ID, entry.Name())
		}
		probes[info.ID] = &info
	}
	return probes, nil
}

// Source returns the Source passed to New, if any.
func (e *Engine) Source() vodapi.Source { return e.source }

// Probe returns the canned MediaInfo for id or ErrNotFound.
func (e *Engine) Probe(ctx context.Context, id string) (*vodapi.MediaInfo, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	e.mu.Lock()
	info, ok := e.probes[id]
	e.mu.Unlock()
	if !ok {
		return nil, vodapi.ErrNotFound
	}
	return cloneInfo(info), nil
}

// Capabilities returns a fixed remux-only matrix.
func (e *Engine) Capabilities() vodapi.Capabilities {
	target := func(p vodapi.Protocol, k vodapi.Packager) vodapi.Target {
		return vodapi.Target{Protocol: p, Packager: k}
	}
	return vodapi.Capabilities{
		Version: 1,
		Entries: []vodapi.CapabilityEntry{
			{Target: target(vodapi.ProtocolHLS, vodapi.PackagerMPEGTS), Codec: "h264", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolHLS, vodapi.PackagerMPEGTS), Codec: "aac", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolHLS, vodapi.PackagerFMP4), Codec: "h264", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolHLS, vodapi.PackagerFMP4), Codec: "aac", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolHLS, vodapi.PackagerFMP4), Codec: "hevc", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolDASH, vodapi.PackagerFMP4), Codec: "h264", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolDASH, vodapi.PackagerFMP4), Codec: "aac", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolDASH, vodapi.PackagerWebM), Codec: "vp9", Mode: vodapi.ModeRemux},
			{Target: target(vodapi.ProtocolDASH, vodapi.PackagerWebM), Codec: "opus", Mode: vodapi.ModeRemux},
		},
	}
}

// CanServe reports which tracks would appear for t, refusing image-based
// subtitles and HEVC over HLS/MPEG-TS.
func (e *Engine) CanServe(info *vodapi.MediaInfo, t vodapi.Target) (vodapi.Verdict, error) {
	if info == nil {
		return vodapi.Verdict{}, fmt.Errorf("vodapi/stub: nil MediaInfo")
	}
	if _, _, err := locationParts(t); err != nil {
		return vodapi.Verdict{}, err
	}
	for _, sel := range []struct {
		typ    vodapi.TrackType
		number int
	}{
		{vodapi.TrackVideo, t.Video},
		{vodapi.TrackAudio, t.Audio},
		{vodapi.TrackSubtitle, t.Subtitle},
	} {
		if sel.number > 0 && !hasTrack(info, sel.typ, sel.number) {
			return vodapi.Verdict{}, fmt.Errorf("vodapi/stub: no %s track %d", sel.typ, sel.number)
		}
	}

	verdict := vodapi.Verdict{OK: true, Mode: vodapi.ModeRemux}
	avTracks, servedAV := 0, 0
	for _, track := range info.Tracks {
		if track.Type == vodapi.TrackVideo || track.Type == vodapi.TrackAudio {
			avTracks++
		}
		tv := vodapi.TrackVerdict{Index: track.Index, Served: true}
		switch {
		case track.Type == vodapi.TrackSubtitle && isImageSubtitle(track.SubtitleFormat):
			tv.Served, tv.Reason = false, vodapi.ReasonSubtitleImageBased
		case track.CodecName == "hevc" && t.Protocol == vodapi.ProtocolHLS && t.Packager == vodapi.PackagerMPEGTS:
			tv.Served, tv.Reason = false, vodapi.ReasonCodecUnsupportedForTarget
		case track.Type == vodapi.TrackVideo || track.Type == vodapi.TrackAudio:
			servedAV++
		}
		verdict.Tracks = append(verdict.Tracks, tv)
	}
	if servedAV == 0 {
		verdict.OK = false
		reason := vodapi.ReasonNoAVTracks
		if avTracks == 0 {
			reason = vodapi.ReasonSubtitleOnly
		}
		for i := range verdict.Tracks {
			if verdict.Tracks[i].Reason == "" {
				verdict.Tracks[i].Served = false
				verdict.Tracks[i].Reason = reason
			}
		}
	}
	return verdict, nil
}

// Location returns the relative manifest path for t.
func (e *Engine) Location(id string, t vodapi.Target) (string, error) {
	if id == "" {
		return "", vodapi.ErrNotFound
	}
	prefix, artifact, err := locationParts(t)
	if err != nil {
		return "", err
	}
	return prefix + "/" + url.PathEscape(id) + "/" + artifact, nil
}

// Invalidate records id for assertions by tests.
func (e *Engine) Invalidate(id string) {
	e.mu.Lock()
	e.invalidated = append(e.invalidated, id)
	e.mu.Unlock()
}

// Invalidated returns the IDs passed to Invalidate, in order.
func (e *Engine) Invalidated() []string {
	e.mu.Lock()
	defer e.mu.Unlock()
	return append([]string(nil), e.invalidated...)
}

// Close implements vodapi.Engine.
func (e *Engine) Close() error { return nil }

// Handler serves a fake master manifest per known item.
func (e *Engine) Handler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		parts := strings.Split(strings.Trim(r.URL.Path, "/"), "/")
		if len(parts) != 3 {
			http.NotFound(w, r)
			return
		}
		id, artifact := parts[1], parts[2]

		var body, contentType string
		switch parts[0] {
		case "hls", "hlsfmp4":
			if artifact != "master.m3u8" {
				http.NotFound(w, r)
				return
			}
			body = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-ENDLIST\n"
			contentType = "application/vnd.apple.mpegurl"
		case "dash":
			if artifact != "manifest.mpd" {
				http.NotFound(w, r)
				return
			}
			body = `<?xml version="1.0" encoding="UTF-8"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static"/>`
			contentType = "application/dash+xml"
		default:
			http.NotFound(w, r)
			return
		}

		e.mu.Lock()
		_, ok := e.probes[id]
		e.mu.Unlock()
		if !ok {
			http.NotFound(w, r)
			return
		}

		w.Header().Set("Content-Type", contentType)
		_, _ = io.WriteString(w, body)
	})
}

func cloneInfo(info *vodapi.MediaInfo) *vodapi.MediaInfo {
	cp := *info
	cp.Tracks = append([]vodapi.Track(nil), info.Tracks...)
	for i := range cp.Tracks {
		if info.Tracks[i].Video != nil {
			v := *info.Tracks[i].Video
			cp.Tracks[i].Video = &v
		}
		if info.Tracks[i].Audio != nil {
			a := *info.Tracks[i].Audio
			cp.Tracks[i].Audio = &a
		}
	}
	if info.Extra != nil {
		extra := *info.Extra
		cp.Extra = &extra
	}
	return &cp
}

func locationParts(t vodapi.Target) (prefix, artifact string, err error) {
	switch {
	case t.Protocol == vodapi.ProtocolHLS && t.Packager == vodapi.PackagerMPEGTS:
		return "hls", "master.m3u8", nil
	case t.Protocol == vodapi.ProtocolHLS && t.Packager == vodapi.PackagerFMP4:
		return "hlsfmp4", "master.m3u8", nil
	case t.Protocol == vodapi.ProtocolDASH && t.Packager == vodapi.PackagerFMP4:
		return "dash", "manifest.mpd", nil
	case t.Protocol == vodapi.ProtocolDASH && t.Packager == vodapi.PackagerWebM:
		return "dash", "manifest.mpd", nil
	default:
		return "", "", fmt.Errorf("vodapi/stub: target %s/%s: %w", t.Protocol, t.Packager, vodapi.ErrUnsupportedFormat)
	}
}

func hasTrack(info *vodapi.MediaInfo, typ vodapi.TrackType, number int) bool {
	for _, track := range info.Tracks {
		if track.Type == typ && track.Number == number {
			return true
		}
	}
	return false
}

func isImageSubtitle(format string) bool {
	switch strings.ToLower(format) {
	case "pgs", "pgssub", "hdmv_pgs_subtitle", "dvdsub", "dvd_subtitle", "vobsub", "dvb_subtitle", "xsub":
		return true
	default:
		return false
	}
}
