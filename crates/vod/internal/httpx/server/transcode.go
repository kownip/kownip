// Transcode routes (B6, plan §7.7 and §8; B6c for fMP4): the HLS master, the
// media playlist, the init segment and the media segment of a -q URL. The
// master and the playlist are built here from synthetic hls.Track values (the
// output codecs and geometry ffmpeg will produce); a segment is produced on
// demand by the session Manager and streamed from the segment cache, and the
// init comes from the Manager's init cache.
//
// The container follows the request's location: /hls/ transcodes to MPEG-TS,
// /hlsfmp4/ to fragmented MP4 (the same single-variant encoder output). A -q
// route selects its tracks explicitly (plan D13): the router clears the
// descriptor's default masks unless the request names them, so the selection
// helpers below read the masks as-is. They deliberately ignore the request
// descriptor's codec mask: transcoding exists to decode what a remux cannot
// carry (VP9/Opus into H.264/AAC), so the input codec set is "whatever vod
// probed".
package server

import (
	"bytes"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/hls"
	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
	"github.com/kownip/vod/internal/transcode/session"
	"github.com/kownip/vod/internal/transcode/spec"
)

// Content types of a transcoded artifact. The remux path spells MPEG-TS
// video/MP2T; a fragmented MP4 segment and init are video/mp4 on both the
// segment and the init route.
const (
	transcodeContentTypeTS   = "video/mp2t"
	transcodeContentTypeFMP4 = "video/mp4"
)

// transcodeContainer is the container a -q request produces: the location
// decides it, exactly as for remux (the fMP4 location forces fMP4). Both HLS
// locations exist in nginx.conf, and a transcoded stream serves one container
// per location, so a .ts and an .m4s of the same selection are different
// streams.
func transcodeContainer(route *httpx.Route) hls.ContainerFormat {
	if route.Proto == httpx.ProtoHLSFMP4 {
		return hls.ContainerFMP4
	}
	return hls.ContainerMPEGTS
}

// transcodeArtifactFor reports whether the route's kind is the artifact of the
// route's container. The router already refuses the other spellings; this is
// the handler's own guard, because a key's FMP4 flag decides which segments
// exist and one must never be served as the other artifact (a .ts answer from
// an fMP4 key would be a corrupt stream, not a 404).
func transcodeArtifactFor(route *httpx.Route) bool {
	switch route.Kind {
	case httpx.KindHLSTS:
		return transcodeContainer(route) == hls.ContainerMPEGTS
	case httpx.KindHLSFMP4:
		return transcodeContainer(route) == hls.ContainerFMP4
	case httpx.KindHLSInit:
		// Only fMP4 has an init segment; MPEG-TS has none.
		return transcodeContainer(route) == hls.ContainerFMP4
	}
	return true
}

// transcodeContentType is the Content-Type of a segment of this container.
func transcodeContentType(c hls.ContainerFormat) string {
	if c == hls.ContainerFMP4 {
		return transcodeContentTypeFMP4
	}
	return transcodeContentTypeTS
}

// transcodeAudioBitrate is the AAC-LC stereo bitrate the encoder always uses
// (plan D6). It is added to the master's BANDWIDTH.
const transcodeAudioBitrate = 160_000

// transcodePlan is everything one -q request needs: the selected tracks, the
// fixed segment grid and the session key every runner shares.
type transcodePlan struct {
	spec    spec.Spec
	token   string
	key     session.StreamKey
	totalMS uint64 // selected video duration, the grid's extent
	segMS   uint64
	video   media.Track
	audio   *media.Track
	burn    *media.Track
	subs    []media.Track // selected text subtitles, served as WebVTT renditions
}

// handleTranscodeMaster builds the one-variant master playlist. The variant
// advertises the encoder's band and codecs, not the source's; text subtitle
// renditions are listed exactly as in remux, with the -q token in their URIs.
func (s *Server) handleTranscodeMaster(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	plan, err := s.transcodePlan(route, asset)
	if err != nil {
		return nil, err
	}
	srcW := int(plan.video.MediaInfo.Video.Width)
	srcH := int(plan.video.MediaInfo.Video.Height)
	outW, outH := spec.OutputSize(srcW, srcH, plan.spec.MaxHeight)

	// BANDWIDTH is the video cap plus the fixed audio bitrate, scaled for
	// container overhead and rounded up (plan §7.7). The 10% headroom covers
	// MPEG-TS's worst case; fMP4's overhead is smaller, but the master keeps
	// the same formula so one selection advertises one band on both locations
	// (the encoder is the same, only the muxer differs).
	bandwidth := plan.spec.MaxBitrateBPS
	if bandwidth == 0 {
		bandwidth = spec.DefaultBitrate(outH)
	}
	if plan.audio != nil {
		bandwidth += transcodeAudioBitrate
	}
	bandwidth = (bandwidth*11 + 9) / 10

	video := hls.TrackFromMediaInfo(&plan.video.MediaInfo, plan.video.Index,
		spec.CodecsAttr(plan.spec.VideoCodec, outH, plan.audio != nil), false)
	video.Width, video.Height = uint16(outW), uint16(outH)
	video.Bitrate = uint32(bandwidth)
	video.AvgBitrate = 0
	video.KeyFrameBitrate = 0 // no I-frame variants for a transcoded stream
	video.BandwidthOverride = bandwidth
	video.CodecsOverride = spec.CodecsAttr(plan.spec.VideoCodec, outH, plan.audio != nil)
	video.TransferChr = 1 // SDR: HDR sources are refused above
	video.IsDovi = false
	video.TranscodeToken = plan.token
	tracks := []*hls.Track{&video}

	if plan.audio != nil {
		audio := hls.TrackFromMediaInfo(&plan.audio.MediaInfo, plan.audio.Index, "mp4a.40.2", false)
		audio.Bitrate = 0 // the variant's override carries the whole band
		audio.AvgBitrate = 0
		audio.TranscodeToken = plan.token
		tracks = append(tracks, &audio)
	}
	for i := range plan.subs {
		sub := hls.TrackFromMediaInfo(&plan.subs[i].MediaInfo, plan.subs[i].Index,
			plan.subs[i].MediaInfo.CodecName, embeddedSubtitleAsset(asset))
		sub.Forced = plan.subs[i].Forced
		sub.EmbeddedSubtitle = embeddedSubtitleAsset(asset)
		sub.TranscodeToken = plan.token
		tracks = append(tracks, &sub)
	}

	body, err := hls.BuildMasterPlaylist(&hls.MasterParams{
		Conf:         hls.DefaultConfig(),
		Tracks:       tracks,
		Container:    transcodeContainer(route),
		MediaTypeVOD: true,
		ClipCount:    1,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

// handleTranscodeIndex builds the media playlist for the fixed encoder grid,
// or a subtitle rendition's playlist when the request selects only subtitles.
func (s *Server) handleTranscodeIndex(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	_, hasVideo, _, hasAudio, _ := transcodeSelection(asset, route)
	if !hasVideo && !hasAudio {
		tracks, err := s.engine.ServeTracks(route, asset)
		if err != nil {
			return nil, err
		}
		if subtitleOnly(tracks) {
			return s.handleHLSSubtitleIndex(route, asset, tracks)
		}
		return nil, httpx.NotFound("no video stream was selected for transcoding")
	}
	plan, err := s.transcodePlan(route, asset)
	if err != nil {
		return nil, err
	}
	body, err := hls.BuildIndexPlaylist(&hls.IndexParams{
		Conf:               hls.DefaultConfig(),
		Container:          transcodeContainer(route),
		Set:                hls.PlaylistSet{Tracks: transcodePlaylistTracks(plan), MediaTypeVOD: true, PresentationEnd: true},
		Durations:          transcodeDurations(plan.totalMS, plan.segMS),
		MaxSegmentDuration: s.engine.SegmentConf().MaxSegmentDuration,
		Encryption:         hls.EncNone,
	})
	if err != nil {
		return nil, err
	}
	// Reading the playlist is watching: keep the stream's runs alive.
	s.config.Transcode.Touch(plan.key)
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

// handleTranscodeSegment produces segment N-1 and streams it. Errors map to
// the statuses of plan §8; a client that disconnects while waiting gets no
// response at all, only a request event carrying its context error.
func (s *Server) handleTranscodeSegment(w http.ResponseWriter, r *http.Request, route *httpx.Route, asset *httpx.Asset, emit func(status int, written int64, resp *response, err error)) {
	if !transcodeArtifactFor(route) {
		err := httpx.NotFound("transcode: %d is not this stream's segment kind", route.Kind)
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	plan, err := s.streamPlan(route, asset)
	if err != nil {
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	plan.key.Intent = intentOf(r)
	seg, err := s.config.Transcode.Segment(r.Context(), plan.key, s.engine.TranscodeOpener(route.ID), int(route.SegmentIndex))
	if err != nil {
		if cerr := r.Context().Err(); cerr != nil && errors.Is(err, cerr) {
			// The player cancelled (a seek, a closed tab): nothing is written.
			emit(0, 0, nil, err)
			return
		}
		err = transcodeHTTPError(err)
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	defer seg.Close()

	startMS, endMS, _ := httpx.TranscodeWindow(plan.totalMS, plan.segMS, route.SegmentIndex)
	cw := &countingWriter{ResponseWriter: w}
	h := cw.Header()
	h.Set("Content-Type", transcodeContentType(transcodeContainer(route)))
	h.Set("Access-Control-Allow-Origin", "*")
	// No ETag and no Last-Modified: x264 output is not byte-identical across
	// runs. The remux segment path sends no Cache-Control either.
	http.ServeContent(cw, r, "", time.Time{}, seg)
	emit(cw.statusCode(), cw.n, &response{startMS: startMS, endMS: endMS}, cw.writeErr)
}

// handleTranscodeInit answers init-….mp4: the fMP4 initialisation segment of
// the stream, from the Manager's init cache or from a run it starts for that
// purpose (plan T10). The bytes are small and complete, so http.ServeContent
// owns HEAD, Range and Content-Length; like a segment it sends CORS and no
// validator header, because the init is generated, not a versioned file.
func (s *Server) handleTranscodeInit(w http.ResponseWriter, r *http.Request, route *httpx.Route, asset *httpx.Asset, emit func(status int, written int64, resp *response, err error)) {
	if !transcodeArtifactFor(route) {
		err := httpx.NotFound("transcode: an MPEG-TS stream has no init segment")
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	plan, err := s.streamPlan(route, asset)
	if err != nil {
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	plan.key.Intent = intentOf(r)
	init, err := s.config.Transcode.Init(r.Context(), plan.key, s.engine.TranscodeOpener(route.ID))
	if err != nil {
		if cerr := r.Context().Err(); cerr != nil && errors.Is(err, cerr) {
			emit(0, 0, nil, err)
			return
		}
		err = transcodeHTTPError(err)
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	cw := &countingWriter{ResponseWriter: w}
	h := cw.Header()
	h.Set("Content-Type", transcodeContentTypeFMP4)
	h.Set("Access-Control-Allow-Origin", "*")
	http.ServeContent(cw, r, "", time.Time{}, bytes.NewReader(init))
	emit(cw.statusCode(), cw.n, nil, cw.writeErr)
}

// transcodeHTTPError maps the session Manager's sentinels onto plan §8.
func transcodeHTTPError(err error) error {
	switch {
	case errors.Is(err, session.ErrBusy):
		return httpx.Retryable(http.StatusServiceUnavailable, 5, "transcode: concurrency cap reached")
	case errors.Is(err, session.ErrTimeout):
		return httpx.Retryable(http.StatusServiceUnavailable, 2, "transcode: segment not ready in time")
	case errors.Is(err, session.ErrEncoder):
		return httpx.BadGateway("transcode: encoder failed: %v", err)
	case errors.Is(err, session.ErrPastEnd):
		return httpx.NotFound("transcode: segment is past the end of the output")
	case errors.Is(err, session.ErrHDRUnavailable):
		return httpx.UnsupportedCodecError(http.StatusNotFound, "transcode: no tone-mapping chain for the HDR source")
	case errors.Is(err, session.ErrCodecUnavailable):
		return httpx.NotFound("transcode: this server has no hardware encoder for the codec")
	case errors.Is(err, session.ErrClosed):
		return httpx.Unavailable("transcode: manager is closed")
	}
	return err
}

// transcodePlan resolves the selected tracks, refuses what v1 cannot encode,
// and builds the session key. Errors are the §8 rows: a missing track is a
// 404, a non-image burn subtitle or HDR video a 404 wrapping
// ErrUnsupportedCodec.
func (s *Server) transcodePlan(route *httpx.Route, asset *httpx.Asset) (*transcodePlan, error) {
	sp := *route.Transcode
	if spec.FMP4Only(sp.VideoCodec) && transcodeContainer(route) != hls.ContainerFMP4 {
		return nil, httpx.NotFound("%s is offered in fMP4 segments only", sp.VideoCodec)
	}
	video, hasVideo, audio, hasAudio, subs := transcodeSelection(asset, route)
	if !hasVideo || video.MediaInfo.Video == nil {
		return nil, httpx.NotFound("no video stream was selected for transcoding")
	}
	if trackMaskAny(&route.TracksMask[media.MediaTypeAudio]) && !hasAudio {
		return nil, httpx.NotFound("the selected audio stream does not exist")
	}
	if trackMaskAny(&route.TracksMask[media.MediaTypeSubtitle]) &&
		!trackMaskMatches(asset, &route.TracksMask[media.MediaTypeSubtitle], media.MediaTypeSubtitle) {
		return nil, httpx.NotFound("the selected subtitle stream does not exist")
	}
	hdr := transcodeHDR(asset, &video)
	if hdr && !s.config.Transcode.HDROK() {
		return nil, httpx.UnsupportedCodecError(http.StatusNotFound,
			"the video stream is HDR and no tone-mapping chain passed the probe")
	}
	burn, err := transcodeBurnTrack(asset, sp.BurnSubtitle)
	if err != nil {
		return nil, err
	}

	audioPos, burnPos := -1, -1
	if hasAudio {
		audioPos = audio.ContainerIndex
	}
	if burn != nil {
		burnPos = burn.ContainerIndex
	}
	totalMS := httpx.TrackSetDurationMillis([]media.Track{video})
	if totalMS == 0 {
		return nil, httpx.NotFound("the selected video stream has no duration")
	}
	segMS := uint64(s.engine.SegmentConf().SegmentDuration)
	plan := &transcodePlan{
		spec:    sp,
		token:   sp.Token(),
		totalMS: totalMS,
		segMS:   segMS,
		video:   video,
		burn:    burn,
		subs:    subs,
		key: session.StreamKey{
			ID:         route.ID,
			Version:    httpx.AssetVersion(asset),
			Spec:       sp,
			VideoPos:   video.ContainerIndex,
			AudioPos:   audioPos,
			BurnPos:    burnPos,
			SrcWidth:   int(video.MediaInfo.Video.Width),
			SrcHeight:  int(video.MediaInfo.Video.Height),
			SegmentMS:  segMS,
			DurationMS: totalMS,
			HDR:        hdr,
			// The container is part of the stream: ffmpeg writes .ts or .m4s
			// for it, and the init cache exists only for fMP4 (plan T10).
			FMP4: transcodeContainer(route) == hls.ContainerFMP4,
		},
	}
	if hasAudio {
		plan.audio = &audio
	}
	return plan, nil
}

// transcodeSelection reads the request's track masks over the asset's own
// tracks. Unlike ServeTracks it applies no codec mask: a transcode decodes
// VP9/Opus/whatever ffmpeg can read. A text subtitle is a rendition only when
// it has a converted document (image subtitles are burn-in or nothing).
func transcodeSelection(asset *httpx.Asset, route *httpx.Route) (video media.Track, hasVideo bool, audio media.Track, hasAudio bool, subs []media.Track) {
	for i := range asset.Tracks {
		t := &asset.Tracks[i]
		mt := t.MediaInfo.MediaType
		if mt >= media.MediaTypeCount || !media.TrackMaskIsBitSet(&route.TracksMask[mt], t.Index) {
			continue
		}
		switch mt {
		case media.MediaTypeVideo:
			if !hasVideo {
				video, hasVideo = *t, true
			}
		case media.MediaTypeAudio:
			if !hasAudio {
				audio, hasAudio = *t, true
			}
		case media.MediaTypeSubtitle:
			if transcodeTextSubtitle(asset, i) {
				subs = append(subs, *t)
			}
		}
	}
	return video, hasVideo, audio, hasAudio, subs
}

// transcodeTextSubtitle reports whether a subtitle track is served as a WebVTT
// rendition. An embedded track needs the converted document the engine built at
// parse time; a side-file WebVTT asset IS the document.
func transcodeTextSubtitle(asset *httpx.Asset, i int) bool {
	if asset.Tracks[i].MediaInfo.MediaType != media.MediaTypeSubtitle {
		return false
	}
	if asset.Subtitle != nil {
		return asset.Tracks[i].MediaInfo.CodecID == media.CodecWebVTT
	}
	return asset.SubDocs != nil && asset.SubDocs[i] != nil
}

// transcodeBurnTrack finds the -q token's burn-in subtitle: the Track.Number
// (Index+1) of an image-based subtitle. Anything else is refused, because a
// text subtitle is a rendition, never drawn into the picture (plan §1).
func transcodeBurnTrack(asset *httpx.Asset, number int) (*media.Track, error) {
	if number == 0 {
		return nil, nil
	}
	for i := range asset.Tracks {
		t := &asset.Tracks[i]
		if t.MediaInfo.MediaType != media.MediaTypeSubtitle || int(t.Index)+1 != number {
			continue
		}
		switch t.MediaInfo.CodecID {
		case media.CodecPGS, media.CodecVobSub:
			return t, nil
		}
		return nil, httpx.UnsupportedCodecError(http.StatusNotFound,
			"subtitle %d cannot be burned in; only pgs and vobsub are supported", number)
	}
	return nil, httpx.NotFound("the burn-in subtitle %d does not exist", number)
}

// transcodeHDR mirrors the public Probe's HDR detection (root probeHDR): Dolby
// Vision is PQ, otherwise the source transfer characteristics decide.
func transcodeHDR(asset *httpx.Asset, t *media.Track) bool {
	v := t.MediaInfo.Video
	if v == nil {
		return false
	}
	if isDoviVideo(v) {
		return true
	}
	chr := sourceTransferChr(asset, t)
	return chr == 16 || chr == 18
}

func isDoviVideo(v *media.VideoInfo) bool {
	return v.DoviProfile != 0 || v.DoviLevel != 0
}

// sourceTransferChr is the video track's transfer_characteristics: ISO BMFF
// reads the AVC/HEVC SPS, Matroska the container's Colour element.
func sourceTransferChr(asset *httpx.Asset, t *media.Track) uint8 {
	v := t.MediaInfo.Video
	if v == nil {
		return 0
	}
	var chr uint8
	switch asset.Format {
	case media.FormatIDMP4:
		switch t.MediaInfo.CodecID {
		case media.CodecAVC, media.CodecHEVC:
			if c, err := codec.TransferCharacteristics(t.MediaInfo.CodecID, t.MediaInfo.ExtraData); err == nil {
				chr = c
			}
		}
	case media.FormatIDMKV:
		chr = v.ColourTransfer
		if chr == 0 {
			chr = v.TransferChr
		}
	}
	return chr
}

// transcodePlaylistTracks is the media playlist's track view: the output
// video and (optional) audio, both carrying the -q token so the segment names
// match the URL the master advertises.
func transcodePlaylistTracks(plan *transcodePlan) []*hls.Track {
	out := []*hls.Track{{
		MediaType:      media.MediaTypeVideo,
		Index:          plan.video.Index,
		CodecID:        media.CodecAVC,
		CodecName:      "avc1",
		TranscodeToken: plan.token,
	}}
	if plan.audio != nil {
		out = append(out, &hls.Track{
			MediaType:      media.MediaTypeAudio,
			Index:          plan.audio.Index,
			CodecID:        media.CodecAAC,
			CodecName:      "mp4a.40.2",
			TranscodeToken: plan.token,
		})
	}
	return out
}

// transcodeDurations is the fixed encoder grid in the playlist's run-length
// form (plan D3): N-1 segments of D and a shorter last segment.
func transcodeDurations(totalMS, segMS uint64) *segment.SegmentDurations {
	n := int((totalMS-1)/segMS + 1)
	d := &segment.SegmentDurations{Timescale: 1000, SegmentCount: uint32(n), Duration: totalMS}
	if n > 1 {
		d.Items = append(d.Items, segment.SegmentDurationItem{
			SegmentIndex: 0, RepeatCount: uint32(n - 1), Duration: segMS,
		})
	}
	d.Items = append(d.Items, segment.SegmentDurationItem{
		SegmentIndex: uint32(n - 1), RepeatCount: 1, Duration: totalMS - uint64(n-1)*segMS,
	})
	return d
}

// transcodeVideoDuration is the selected output's timeline for the rendition
// grid: the first video track's duration. It matches what the media playlist
// uses for the same asset.
func transcodeVideoDuration(asset *httpx.Asset) uint64 {
	for i := range asset.Tracks {
		if asset.Tracks[i].MediaInfo.MediaType == media.MediaTypeVideo {
			return httpx.TrackSetDurationMillis(asset.Tracks[i : i+1])
		}
	}
	return 0
}

// setTranscodeToken stamps the -q token on every track of a rendition set, so
// the generated URLs name the transcode after the selection.
func setTranscodeToken(tracks []*hls.Track, token string) {
	for _, t := range tracks {
		if t != nil {
			t.TranscodeToken = token
		}
	}
}

// trackMaskAny reports that the request named at least one track of the type.
func trackMaskAny(m *media.TrackMask) bool {
	for _, word := range m {
		if word != 0 {
			return true
		}
	}
	return false
}

// trackMaskMatches reports whether a set bit of m names an existing track of
// the type (an image subtitle counts: it is a valid selection, just not a
// rendition).
func trackMaskMatches(asset *httpx.Asset, m *media.TrackMask, mt media.MediaType) bool {
	for i := range asset.Tracks {
		t := &asset.Tracks[i]
		if t.MediaInfo.MediaType == mt && media.TrackMaskIsBitSet(m, t.Index) {
			return true
		}
	}
	return false
}

// countingWriter records the status, bytes and first write error of a response
// written by http.ServeContent (which owns the status line).
type countingWriter struct {
	http.ResponseWriter
	status   int
	n        int64
	writeErr error
}

func (c *countingWriter) WriteHeader(code int) {
	if c.status == 0 {
		c.status = code
	}
	c.ResponseWriter.WriteHeader(code)
}

func (c *countingWriter) Write(p []byte) (int, error) {
	n, err := c.ResponseWriter.Write(p)
	c.n += int64(n)
	if err != nil && c.writeErr == nil {
		c.writeErr = err
	}
	return n, err
}

func (c *countingWriter) statusCode() int {
	if c.status == 0 {
		return http.StatusOK
	}
	return c.status
}

// IntentHeader marks a request as bulk work (a download or a prepared
// transcode): the first request of a stream decides its encoder, and a bulk
// stream is allowed the fastest one (backlog B8, plan §8.2). The header is not
// part of the stream's identity.
const IntentHeader = "X-Vod-Intent"

// intentOf reads the request's intent; anything but "bulk" is interactive.
func intentOf(r *http.Request) string {
	if strings.EqualFold(strings.TrimSpace(r.Header.Get(IntentHeader)), "bulk") {
		return "bulk"
	}
	return ""
}
