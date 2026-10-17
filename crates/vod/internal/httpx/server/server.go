// Package server is the HTTP front end over the httpx engine.
//
// It lives in a child package (rather than in httpx itself) for one reason:
// internal/hls imports internal/httpx (its request-descriptor table), so the
// parent package cannot import the HLS manifest builders without an import
// cycle. Everything here is still T8-owned (internal/httpx/**) and cmd/vod
// stays logic-free.
//
// Handler mapping (CONTEXT.md §3 Stage 0: descriptor -> handler):
//
//	HLS index/master -> internal/hls builders; DASH MPD -> internal/dash;
//	fMP4 init + media fragments -> the engine's local builders (v1; T4's
//	internal/mp4 writer API takes over when its bodies land).
//
// WebVTT/TTML/WebM/TS outputs are recognised by the router but not servable
// in v1: no subtitle tracks exist in the served assets (validate_streams
// rejects them first), TS segments get 501 (MPEG-TS muxer is M4/W11), WebM
// fragments get 501 (WebM writer is W7), the iframes playlist gets 404 (it
// needs the TS-muxer simulation sizes from W11).
package server

import (
	"bytes"
	"log"
	"net/http"
	"strings"
	"time"

	"vodserver/internal/dash"
	"vodserver/internal/hls"
	"vodserver/internal/httpx"
	"vodserver/internal/media"
)

// Server is the HTTP front end over an httpx Engine.
type Server struct {
	engine *httpx.Engine
	logger *log.Logger
}

// New wires an Engine to HTTP handling.
func New(engine *httpx.Engine, logger *log.Logger) *Server {
	if logger == nil {
		logger = log.Default()
	}
	return &Server{engine: engine, logger: logger}
}

const contentTypeMPD = "application/dash+xml"

// response is a fully rendered body with its content type. Bodies are
// assembled in memory so Content-Length is exact (analytic sizing); HEAD,
// Range (206 + Content-Range) and conditional requests are served by
// http.ServeContent below.
type response struct {
	body        []byte
	contentType string
	modTime     time.Time
}

// Mux assembles the route table: every /local/ location serves the same
// Server (the proto is part of the grammar, as with the reference's
// per-location submodule config).
func (s *Server) Mux() *http.ServeMux {
	mux := http.NewServeMux()
	mux.Handle("/local/", s)
	return mux
}

// ServeHTTP routes one request: method check, grammar, asset, filter,
// rescale, dispatch. HEAD is honoured via ServeContent (headers only, no
// body). Only GET and HEAD are served (405 otherwise, mirroring nginx's
// default for a GET-only location).
func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	route, err := httpx.ParseRoute(r.URL.Path)
	if err != nil {
		s.writeError(w, r, err)
		return
	}
	mapped, err := s.engine.MappedPath(route.File)
	if err != nil {
		s.writeError(w, r, err)
		return
	}
	asset, err := s.engine.LoadAsset(r.Host, mapped)
	if err != nil {
		s.writeError(w, r, err)
		return
	}
	resp, err := s.handle(route, r, asset)
	if err != nil {
		s.writeError(w, r, err)
		return
	}
	s.writeResponse(w, r, resp)
}

func (s *Server) writeError(w http.ResponseWriter, r *http.Request, err error) {
	code := httpx.StatusCode(err)
	s.logger.Printf("%s %s -> %d (%s)", r.Method, r.URL.Path, code, err.Error())
	http.Error(w, err.Error(), code)
}

func (s *Server) writeResponse(w http.ResponseWriter, r *http.Request, resp *response) {
	s.logger.Printf("%s %s -> 200 (%d bytes, %s)", r.Method, r.URL.Path, len(resp.body), resp.contentType)
	w.Header().Set("Content-Type", resp.contentType)
	w.Header().Set("Access-Control-Allow-Origin", "*")
	http.ServeContent(w, r, "", resp.modTime, bytes.NewReader(resp.body))
}

// baseURL ports ngx_http_vod_get_base_url for absolute_index_urls = 1 (the
// reference default): scheme://host + request directory + "/".
func baseURL(r *http.Request, dir string) string {
	scheme := "http"
	if r.TLS != nil {
		scheme = "https"
	}
	if !strings.HasSuffix(dir, "/") {
		dir += "/"
	}
	return scheme + "://" + r.Host + dir
}

// requestDir is the URI directory holding the manifest (.../<file>/).
func requestDir(uriPath string) string {
	if i := strings.LastIndex(uriPath, "/"); i >= 0 {
		return uriPath[:i+1]
	}
	return "/"
}

func (s *Server) handle(route *httpx.Route, r *http.Request, asset *httpx.Asset) (*response, error) {
	switch route.Kind {
	case httpx.KindHLSTS:
		return nil, httpx.NotImplemented("MPEG-TS output is not implemented yet (M4/W11); use the fMP4 location")
	case httpx.KindHLSEncKey:
		// No encryption is configured, so the key route never matches —
		// the reference reports "unidentified request" (400) here.
		return nil, httpx.BadRequest("unidentified request")
	case httpx.KindHLSIframes:
		// The iframe playlist needs the TS-muxer simulation sizes (W11).
		return nil, httpx.NotFound("iframe playlist is not implemented yet (M4/W11)")
	case httpx.KindHLSMaster:
		return s.handleHLSMaster(route, r, asset)
	case httpx.KindHLSIndex:
		return s.handleHLSIndex(route, r, asset)
	case httpx.KindHLSInit:
		return s.handleHLSInit(route, asset)
	case httpx.KindHLSFMP4:
		return s.handleHLSSegment(route, asset)
	case httpx.KindDASHManifest:
		return s.handleDASHManifest(route, r, asset)
	case httpx.KindDASHInit:
		return s.handleDASHInit(route, asset)
	case httpx.KindDASHFragment:
		return s.handleDASHFragment(route, asset)
	case httpx.KindDASHWebMInit, httpx.KindDASHWebMFragment:
		return nil, httpx.NotImplemented("WebM output is not implemented yet (W7)")
	case httpx.KindHLSVTT, httpx.KindDASHVTT, httpx.KindDASHTTML:
		// No subtitle tracks exist in the served assets; track validation
		// rejects these first (404 for segments, 400 for manifests).
		if _, err := s.engine.ServeTracks(route, asset); err != nil {
			return nil, err
		}
		return nil, httpx.NotFound("subtitles are not implemented yet (T9)")
	}
	return nil, httpx.NotFound("unhandled request")
}

// hlsTracks adapts rescaled media tracks to the hls builder view.
func hlsTracks(tracks []media.Track) []*hls.Track {
	out := make([]*hls.Track, len(tracks))
	for i := range tracks {
		t := hls.TrackFromMediaInfo(&tracks[i].MediaInfo, tracks[i].Index, tracks[i].MediaInfo.CodecName)
		out[i] = &t
	}
	return out
}

func (s *Server) handleHLSMaster(route *httpx.Route, r *http.Request, asset *httpx.Asset) (*response, error) {
	tracks, err := s.engine.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	conf := hls.DefaultConfig()
	base := baseURL(r, requestDir(r.URL.Path))
	// Both HLS locations serve fMP4 on this server (no TS muxer yet), so
	// the iframe gate (container != fMP4) never opens — matching what the
	// reference emits on its fmp4 location.
	body, err := hls.BuildMasterPlaylist(&hls.MasterParams{
		Conf:              conf,
		BaseURL:           base,
		Tracks:            hlsTracks(tracks),
		Container:         hls.ContainerFMP4,
		MediaTypeVOD:      true,
		ClipCount:         1,
		HasMultiSequences: false,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8, modTime: asset.ModTime}, nil
}

func (s *Server) handleHLSIndex(route *httpx.Route, r *http.Request, asset *httpx.Asset) (*response, error) {
	tracks, err := s.engine.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	durs, err := s.engine.ManifestDurations(asset)
	if err != nil {
		return nil, err
	}
	conf := hls.DefaultConfig()
	base := baseURL(r, requestDir(r.URL.Path))
	body, err := hls.BuildIndexPlaylist(&hls.IndexParams{
		Conf:            conf,
		BaseURL:         base,
		SegmentsBaseURL: base,
		Container:       hls.ContainerFMP4,
		Set: hls.PlaylistSet{
			Tracks:          hlsTracks(tracks),
			MediaTypeVOD:    true,
			PresentationEnd: true,
		},
		Durations:          durs,
		MaxSegmentDuration: s.engine.SegmentConf().MaxSegmentDuration,
		Encryption:         hls.EncNone,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8, modTime: asset.ModTime}, nil
}

func (s *Server) handleHLSInit(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.InitBody(httpx.InitModeHLS, route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType, modTime: asset.ModTime}, nil
}

func (s *Server) handleHLSSegment(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.FragmentBody(false, route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType, modTime: asset.ModTime}, nil
}

func (s *Server) handleDASHInit(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.InitBody(httpx.InitModeDASH, route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType, modTime: asset.ModTime}, nil
}

func (s *Server) handleDASHFragment(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.FragmentBody(true, route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType, modTime: asset.ModTime}, nil
}

func (s *Server) handleDASHManifest(route *httpx.Route, r *http.Request, asset *httpx.Asset) (*response, error) {
	tracks, err := s.engine.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	dt := make([]dash.Track, len(tracks))
	for i := range tracks {
		dt[i] = dash.Track{
			Info:                tracks[i].MediaInfo,
			Index:               tracks[i].Index,
			RFC5646Lang:         tracks[i].MediaInfo.Tags.LangStr,
			Frames:              tracks[i].Frames,
			TotalFramesDuration: tracks[i].TotalFramesDuration,
		}
	}
	cfg := dash.DefaultConfig()
	base := baseURL(r, requestDir(r.URL.Path))
	// Timing carries no clip timeline (nil Durations) for local files —
	// exactly like the reference's media_set (segmenter_get_segment_durations
	// then derives per-type totals via segmenter_get_total_duration, so
	// video gets 3 segments and audio 4 on avc_aac.mp4). TotalDuration feeds
	// only the MPD mediaPresentationDuration header.
	out, err := dash.BuildMPD(cfg, s.engine.SegmentConf(), base, dash.Input{
		Type:   media.MediaSetVOD,
		Timing: media.ClipTiming{TotalDuration: asset.DurationMillis},
		Clips:  [][]dash.Track{dt},
	})
	if err != nil {
		return nil, err
	}
	return &response{body: []byte(out), contentType: contentTypeMPD, modTime: asset.ModTime}, nil
}
