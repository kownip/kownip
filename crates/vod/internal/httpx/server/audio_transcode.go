// Audio transcode routes (backlog B7): the master, the media playlist, the init
// and the segments of a -qa URL. The video and subtitles of the master are the
// ordinary remux renditions; only the selected audio track is converted, served
// as its own fMP4 audio rendition on the fixed encoder grid.
//
// The video's media playlist and segments carry no token, so they never reach
// this file: only the audio rendition's own URLs do. The audio segments need
// not line up with the video's (HLS renditions are independent playlists), so
// the rendition uses the same fixed grid as a video transcode and a run
// restarted at segment K lands on the grid of one started at 0.
package server

import (
	"github.com/kownip/vod/internal/hls"
	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/transcode/session"
)

// streamPlan is the plan of whichever stream the route names: the audio
// rendition of a -qa URL, or the video transcode of a -q one.
func (s *Server) streamPlan(route *httpx.Route, asset *httpx.Asset) (*transcodePlan, error) {
	if route.AudioTranscode != nil {
		return s.audioTranscodePlan(route, asset)
	}
	return s.transcodePlan(route, asset)
}

// audioTranscodePlan resolves the one selected audio track and builds the
// session key. Only totalMS, segMS, token and key of the plan are meaningful:
// there is no video, burn-in or subtitle in an audio stream.
func (s *Server) audioTranscodePlan(route *httpx.Route, asset *httpx.Asset) (*transcodePlan, error) {
	sp := *route.AudioTranscode
	_, _, audio, hasAudio, _ := transcodeSelection(asset, route)
	if !hasAudio {
		return nil, httpx.NotFound("the selected audio stream does not exist")
	}
	totalMS := httpx.TrackSetDurationMillis([]media.Track{audio})
	if totalMS == 0 {
		return nil, httpx.NotFound("the selected audio stream has no duration")
	}
	segMS := uint64(s.engine.SegmentConf().SegmentDuration)
	return &transcodePlan{
		token:   sp.AudioToken(),
		totalMS: totalMS,
		segMS:   segMS,
		audio:   &audio,
		key: session.StreamKey{
			ID:         route.ID,
			Version:    httpx.AssetVersion(asset),
			Audio:      sp,
			VideoPos:   -1,
			AudioPos:   audio.ContainerIndex,
			BurnPos:    -1,
			SegmentMS:  segMS,
			DurationMS: totalMS,
			FMP4:       true,
		},
	}, nil
}

// audioRenditionTrack is the master's view of the converted track: the output
// codec and channels, not the source's, and the -qa token in its URLs.
func audioRenditionTrack(asset *httpx.Asset, plan *transcodePlan, route *httpx.Route) hls.Track {
	sp := route.AudioTranscode
	t := hls.TrackFromMediaInfo(&plan.audio.MediaInfo, plan.audio.Index, "mp4a.40.2", asset != nil && asset.Format == media.FormatIDMKV)
	t.CodecID, t.CodecName = media.CodecAAC, "mp4a.40.2"
	if sp.Codec == "eac3" {
		t.CodecID, t.CodecName = media.CodecEAC3, "ec-3"
	}
	t.Channels = uint16(sp.Channels)
	t.Bitrate, t.AvgBitrate = uint32(sp.BitrateBPS), 0
	t.TranscodeToken = plan.token
	return t
}

// handleAudioTranscodeMaster builds the master: the remux video variant and
// subtitle renditions as the request's other tokens select them, plus the
// converted audio as the AUDIO rendition.
func (s *Server) handleAudioTranscodeMaster(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	plan, err := s.audioTranscodePlan(route, asset)
	if err != nil {
		return nil, err
	}
	// The remux tracks come from the same request with the audio mask cleared:
	// the source audio (DTS, TrueHD) is replaced by the converted rendition, and
	// ServeTracks would otherwise refuse or list it.
	rest := *route
	rest.TracksMask[media.MediaTypeAudio] = media.TrackMask{}
	tracks, err := s.engine.ServeTracks(&rest, asset)
	if err != nil {
		return nil, err
	}
	hasVideo := false
	for i := range tracks {
		if tracks[i].MediaInfo.MediaType == media.MediaTypeVideo {
			hasVideo = true
		}
	}
	if !hasVideo {
		return nil, httpx.NotFound("no video stream was selected")
	}
	ht := hlsTracks(asset, tracks)
	audio := audioRenditionTrack(asset, plan, route)
	ht = append(ht, &audio)
	// The converted audio is its own playlist, so the master must not mux it
	// into the video variant: force the video-only variant plus AUDIO group.
	conf := hls.DefaultConfig()
	conf.ForceUnmuxed = true
	body, err := hls.BuildMasterPlaylist(&hls.MasterParams{
		Conf:            conf,
		BaseURL:         relativeBase,
		Tracks:          ht,
		Container:       hls.ContainerFMP4,
		MediaTypeVOD:    true,
		ClipCount:       1,
		DefaultSubtitle: route.DefaultSubtitle,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

// handleAudioTranscodeIndex builds the audio rendition's media playlist on the
// fixed grid.
func (s *Server) handleAudioTranscodeIndex(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	plan, err := s.audioTranscodePlan(route, asset)
	if err != nil {
		return nil, err
	}
	audio := audioRenditionTrack(asset, plan, route)
	body, err := hls.BuildIndexPlaylist(&hls.IndexParams{
		Conf:      hls.DefaultConfig(),
		Container: hls.ContainerFMP4,
		Set: hls.PlaylistSet{
			Tracks:          []*hls.Track{{MediaType: media.MediaTypeAudio, Index: audio.Index, CodecID: audio.CodecID, CodecName: audio.CodecName, TranscodeToken: plan.token}},
			MediaTypeVOD:    true,
			PresentationEnd: true,
		},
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
