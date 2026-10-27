// Package stub provides a canned in-memory vodengine.Engine for tests and for
// development before vod stage 8 ships the real engine.
package stub

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"

	"github.com/kownip/moss/internal/vodengine"
)

var _ vodengine.Engine = (*Engine)(nil)

// Engine is a fake vodengine.Engine backed by canned MediaInfo values.
type Engine struct {
	mu          sync.Mutex
	probes      map[string]*vodengine.MediaInfo
	source      vodengine.Source
	invalidated []string
}

// Option configures an Engine.
type Option func(*Engine)

// WithSource attaches a Source; the stub does not read from it.
func WithSource(s vodengine.Source) Option {
	return func(e *Engine) { e.source = s }
}

// New returns an Engine serving the given MediaInfo keyed by item ID.
func New(probes map[string]*vodengine.MediaInfo, opts ...Option) *Engine {
	e := &Engine{probes: make(map[string]*vodengine.MediaInfo, len(probes))}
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
func LoadProbeDir(dir string) (map[string]*vodengine.MediaInfo, error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, fmt.Errorf("vodengine/stub: read probe dir: %w", err)
	}
	probes := make(map[string]*vodengine.MediaInfo, len(entries))
	for _, entry := range entries {
		if entry.IsDir() || filepath.Ext(entry.Name()) != ".json" {
			continue
		}
		data, err := os.ReadFile(filepath.Join(dir, entry.Name()))
		if err != nil {
			return nil, fmt.Errorf("vodengine/stub: read %s: %w", entry.Name(), err)
		}
		var info vodengine.MediaInfo
		if err := json.Unmarshal(data, &info); err != nil {
			return nil, fmt.Errorf("vodengine/stub: decode %s: %w", entry.Name(), err)
		}
		if info.ID == "" {
			return nil, fmt.Errorf("vodengine/stub: %s has no id", entry.Name())
		}
		if _, ok := probes[info.ID]; ok {
			return nil, fmt.Errorf("vodengine/stub: duplicate id %q in %s", info.ID, entry.Name())
		}
		probes[info.ID] = &info
	}
	return probes, nil
}

// Source returns the Source passed to New, if any.
func (e *Engine) Source() vodengine.Source { return e.source }

// Probe returns the canned MediaInfo for id or ErrNotFound.
func (e *Engine) Probe(ctx context.Context, id string) (*vodengine.MediaInfo, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	e.mu.Lock()
	info, ok := e.probes[id]
	e.mu.Unlock()
	if !ok {
		return nil, vodengine.ErrNotFound
	}
	return cloneInfo(info), nil
}

// Capabilities returns a fixed matrix: remux everywhere, plus the HLS
// transcodes a real ffmpeg-backed engine advertises.
func (e *Engine) Capabilities() vodengine.Capabilities {
	target := func(p vodengine.Protocol, k vodengine.Packager) vodengine.Target {
		return vodengine.Target{Protocol: p, Packager: k}
	}
	entries := []vodengine.CapabilityEntry{
		{Target: target(vodengine.ProtocolHLS, vodengine.PackagerMPEGTS), Codec: "h264", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolHLS, vodengine.PackagerMPEGTS), Codec: "aac", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolHLS, vodengine.PackagerFMP4), Codec: "h264", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolHLS, vodengine.PackagerFMP4), Codec: "aac", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolHLS, vodengine.PackagerFMP4), Codec: "hevc", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolDASH, vodengine.PackagerFMP4), Codec: "h264", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolDASH, vodengine.PackagerFMP4), Codec: "aac", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolDASH, vodengine.PackagerWebM), Codec: "vp9", Mode: vodengine.ModeRemux},
		{Target: target(vodengine.ProtocolDASH, vodengine.PackagerWebM), Codec: "opus", Mode: vodengine.ModeRemux},
	}
	for _, t := range transcodeTargets() {
		entries = append(entries,
			vodengine.CapabilityEntry{Target: t, Codec: "h264", Mode: vodengine.ModeTranscode},
			vodengine.CapabilityEntry{Target: t, Codec: "aac", Mode: vodengine.ModeTranscode},
		)
	}
	return vodengine.Capabilities{
		Version: 2,
		Entries: entries,
		Transcode: &vodengine.TranscodeCapabilities{
			Targets:     transcodeTargets(),
			VideoCodecs: []string{"h264"},
			AudioCodecs: []string{"aac"},
			BurnIn:      []string{"pgs", "vobsub"},
			MaxHeight:   2160,
			HDR:         false,
			HWAccel:     "",
			FFmpeg:      "stub",
		},
	}
}

// transcodeTargets are the HLS locations a transcode Target can name.
func transcodeTargets() []vodengine.Target {
	return []vodengine.Target{
		{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
		{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
	}
}

// CanServe reports which tracks would appear for t, refusing image-based
// subtitles and HEVC over HLS/MPEG-TS. A Target with a TranscodeSpec answers
// in ModeTranscode, like a real ffmpeg-backed engine.
func (e *Engine) CanServe(info *vodengine.MediaInfo, t vodengine.Target) (vodengine.Verdict, error) {
	if info == nil {
		return vodengine.Verdict{}, fmt.Errorf("vodengine/stub: nil MediaInfo")
	}
	if _, _, err := locationParts(t); err != nil {
		return vodengine.Verdict{}, err
	}
	if t.Transcode != nil {
		if err := checkTranscodeTarget(t); err != nil {
			return vodengine.Verdict{}, err
		}
	}
	for _, sel := range []struct {
		typ    vodengine.TrackType
		number int
	}{
		{vodengine.TrackVideo, t.Video},
		{vodengine.TrackAudio, t.Audio},
		{vodengine.TrackSubtitle, t.Subtitle},
	} {
		if sel.number > 0 && !hasTrack(info, sel.typ, sel.number) {
			return vodengine.Verdict{}, fmt.Errorf("vodengine/stub: no %s track %d", sel.typ, sel.number)
		}
	}
	if burn := t.Transcode; burn != nil && burn.BurnSubtitle > 0 {
		if !hasTrack(info, vodengine.TrackSubtitle, burn.BurnSubtitle) {
			return vodengine.Verdict{}, fmt.Errorf("vodengine/stub: no subtitle track %d to burn in", burn.BurnSubtitle)
		}
		if burn.BurnSubtitle == t.Subtitle {
			return vodengine.Verdict{}, fmt.Errorf("vodengine/stub: burn subtitle %d is also selected", burn.BurnSubtitle)
		}
	}
	if t.Transcode != nil {
		return transcodeVerdict(info, t), nil
	}

	verdict := vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}
	avTracks, servedAV := 0, 0
	for _, track := range info.Tracks {
		if track.Type == vodengine.TrackVideo || track.Type == vodengine.TrackAudio {
			avTracks++
		}
		tv := vodengine.TrackVerdict{Index: track.Index, Served: true}
		switch {
		case track.Type == vodengine.TrackSubtitle && isImageSubtitle(track.SubtitleFormat):
			tv.Served, tv.Reason = false, vodengine.ReasonSubtitleImageBased
		case track.CodecName == "hevc" && t.Protocol == vodengine.ProtocolHLS && t.Packager == vodengine.PackagerMPEGTS:
			tv.Served, tv.Reason = false, vodengine.ReasonCodecUnsupportedForTarget
		case track.Type == vodengine.TrackVideo || track.Type == vodengine.TrackAudio:
			servedAV++
		}
		verdict.Tracks = append(verdict.Tracks, tv)
	}
	if servedAV == 0 {
		verdict.OK = false
		reason := vodengine.ReasonNoAVTracks
		if avTracks == 0 {
			reason = vodengine.ReasonSubtitleOnly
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

// checkTranscodeTarget holds the transcode input rules that need no MediaInfo,
// so CanServe and Location refuse the same Targets.
func checkTranscodeTarget(t vodengine.Target) error {
	if t.Protocol != vodengine.ProtocolHLS ||
		(t.Packager != vodengine.PackagerMPEGTS && t.Packager != vodengine.PackagerFMP4) {
		return fmt.Errorf("vodengine/stub: transcode needs hls+mpegts or hls+fmp4, not %s+%s: %w",
			t.Protocol, t.Packager, vodengine.ErrUnsupportedFormat)
	}
	if t.Video == 0 {
		return errors.New("vodengine/stub: transcode needs a video track")
	}
	if codec := t.Transcode.VideoCodec; codec != "h264" {
		return fmt.Errorf("vodengine/stub: transcode video codec %q: only h264 is supported", codec)
	}
	return nil
}

// transcodeVerdict is the transcode half of CanServe: only the selected video,
// the selected audio and the burn-in subtitle are re-encoded; other A/V tracks
// are not_selected and text subtitles keep the remux rules.
func transcodeVerdict(info *vodengine.MediaInfo, t vodengine.Target) vodengine.Verdict {
	videoIdx := trackIndex(info, vodengine.TrackVideo, t.Video)
	audioIdx := -1
	if t.Audio > 0 {
		audioIdx = trackIndex(info, vodengine.TrackAudio, t.Audio)
	}
	burnIdx := -1
	if t.Transcode.BurnSubtitle > 0 {
		burnIdx = trackIndex(info, vodengine.TrackSubtitle, t.Transcode.BurnSubtitle)
	}

	verdict := vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}
	for i := range info.Tracks {
		track := &info.Tracks[i]
		tv := vodengine.TrackVerdict{Index: track.Index}
		switch {
		case i == videoIdx:
			tv.Served = transcodeInput(track.CodecName) && (track.Video == nil || track.Video.HDR == "")
			switch {
			case tv.Served:
				tv.Mode = vodengine.ModeTranscode
			case track.Video != nil && track.Video.HDR != "":
				tv.Reason = vodengine.ReasonHDRUnsupported
			default:
				tv.Reason = vodengine.ReasonCodecUnsupportedForTarget
			}
			if !tv.Served {
				verdict.OK = false
			}
		case i == audioIdx:
			tv.Served, tv.Mode = true, vodengine.ModeTranscode
		case track.Type == vodengine.TrackVideo || track.Type == vodengine.TrackAudio:
			tv.Reason = vodengine.ReasonNotSelected
		case i == burnIdx:
			switch subtitleFormat(track) {
			case "pgs", "vobsub":
				tv.Served, tv.BurnIn, tv.Mode = true, true, vodengine.ModeTranscode
			default:
				tv.Reason = vodengine.ReasonBurnInUnsupported
				verdict.OK = false
			}
		case track.Type == vodengine.TrackSubtitle && isImageSubtitle(subtitleFormat(track)):
			tv.Reason = vodengine.ReasonSubtitleImageBased
		default:
			tv.Served, tv.Mode = true, vodengine.ModeRemux
		}
		verdict.Tracks = append(verdict.Tracks, tv)
	}
	return verdict
}

// Location returns the relative manifest path for t.
func (e *Engine) Location(id string, t vodengine.Target) (string, error) {
	if id == "" {
		return "", vodengine.ErrNotFound
	}
	prefix, artifact, err := locationParts(t)
	if err != nil {
		return "", err
	}
	if t.Transcode != nil {
		if err := checkTranscodeTarget(t); err != nil {
			return "", err
		}
		artifact = "master-" + transcodeToken(t.Transcode) + ".m3u8"
	}
	return prefix + "/" + url.PathEscape(id) + "/" + artifact, nil
}

// transcodeToken mirrors the -q part of vod's URL grammar.
func transcodeToken(s *vodengine.TranscodeSpec) string {
	token := fmt.Sprintf("qh%dr%d", s.MaxHeight, s.MaxBitrateBPS/1000)
	if s.BurnSubtitle != 0 {
		token += fmt.Sprintf("b%d", s.BurnSubtitle)
	}
	return token
}

func transcodeInput(codec string) bool {
	switch codec {
	case "h264", "hevc", "av1", "vp8", "vp9":
		return true
	default:
		return false
	}
}

func trackIndex(info *vodengine.MediaInfo, typ vodengine.TrackType, number int) int {
	for i := range info.Tracks {
		if info.Tracks[i].Type == typ && info.Tracks[i].Number == number {
			return i
		}
	}
	return -1
}

func subtitleFormat(track *vodengine.Track) string {
	format := track.SubtitleFormat
	if format == "" {
		format = track.CodecName
	}
	return strings.ToLower(format)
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

// Close implements vodengine.Engine.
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
			if !strings.HasPrefix(artifact, "master") || !strings.HasSuffix(artifact, ".m3u8") {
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

func cloneInfo(info *vodengine.MediaInfo) *vodengine.MediaInfo {
	cp := *info
	cp.Tracks = append([]vodengine.Track(nil), info.Tracks...)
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

func locationParts(t vodengine.Target) (prefix, artifact string, err error) {
	switch {
	case t.Protocol == vodengine.ProtocolHLS && t.Packager == vodengine.PackagerMPEGTS:
		return "hls", "master.m3u8", nil
	case t.Protocol == vodengine.ProtocolHLS && t.Packager == vodengine.PackagerFMP4:
		return "hlsfmp4", "master.m3u8", nil
	case t.Protocol == vodengine.ProtocolDASH && t.Packager == vodengine.PackagerFMP4:
		return "dash", "manifest.mpd", nil
	case t.Protocol == vodengine.ProtocolDASH && t.Packager == vodengine.PackagerWebM:
		return "dash", "manifest.mpd", nil
	default:
		return "", "", fmt.Errorf("vodengine/stub: target %s/%s: %w", t.Protocol, t.Packager, vodengine.ErrUnsupportedFormat)
	}
}

func hasTrack(info *vodengine.MediaInfo, typ vodengine.TrackType, number int) bool {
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
