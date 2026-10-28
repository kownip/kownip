// Raw ASS for a client-side renderer (backlog B4a, part 3).
//
// sub-t<N>.ass serves an embedded ASS/SSA track as a complete .ass document, so
// a player can run libass (JASSUB) on it. The document is built per request from
// the track's block table and the file the asset holds: nothing is cached, so
// the cached asset and its byte accounting do not change. The block table is
// already in the index blob, so a warm start serves the same bytes.
package httpx

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// SubtitleASSContentType is the content type of a served .ass body.
const SubtitleASSContentType = "text/x-ssa"

// SubtitleASSBody returns the .ass document of the subtitle track the route
// names. It is NotFound for a non-Matroska asset, a track number with no
// subtitle track, a track that is not ASS or SSA, and a track over the cue or
// byte caps (the same caps that drop a track from the WebVTT path). A payload
// that cannot be read is a server error.
func (e *Engine) SubtitleASSBody(route *Route, asset *Asset) ([]byte, string, error) {
	if asset.Format != media.FormatIDMKV || asset.file == nil {
		return nil, "", NotFound("no ASS subtitle track in %q", asset.ID)
	}
	t := subtitleTrackByNumber(asset, route.SubtitleIndex)
	if t == nil {
		return nil, "", NotFound("no subtitle track %d in %q", route.SubtitleIndex, asset.ID)
	}
	if c := t.MediaInfo.CodecID; c != media.CodecASS && c != media.CodecSSA {
		return nil, "", NotFound("subtitle track %d of %q is not ASS or SSA", route.SubtitleIndex, asset.ID)
	}
	if err := checkRawSubtitleCaps(t); err != nil {
		return nil, "", err
	}
	data, ok := e.subtitleBlockData(asset.file, t)
	if !ok {
		return nil, "", fmt.Errorf("subtitle track %d of %q: reading its payloads failed", route.SubtitleIndex, asset.ID)
	}
	blocks := make([]subtitles.Block, len(t.SubtitleBlocks))
	for i, b := range t.SubtitleBlocks {
		blocks[i] = subtitles.Block{
			StartMs:    int64(b.StartMS),
			DurationMs: int64(b.DurationMS),
			Data:       data[i],
		}
	}
	return subtitles.BuildASSFile(t.MediaInfo.ExtraData, blocks), SubtitleASSContentType, nil
}

// subtitleTrackByNumber returns the subtitle track with 1-based per-type number
// n, or nil. Track.Index is the 0-based position among subtitle tracks.
func subtitleTrackByNumber(asset *Asset, n int) *media.Track {
	for i := range asset.Tracks {
		t := &asset.Tracks[i]
		if t.MediaInfo.MediaType == media.MediaTypeSubtitle && int(t.Index) == n-1 {
			return t
		}
	}
	return nil
}

// checkRawSubtitleCaps applies the WebVTT path's limits to a raw subtitle
// track (ASS or PGS): the same cue count, the same payload bytes, and a
// truncated block table is refused.
func checkRawSubtitleCaps(t *media.Track) error {
	if t.SubtitleTruncated || len(t.SubtitleBlocks) > subtitleDocMaxCues {
		return NotFound("subtitle track %d is over the %d-cue cap", t.Index+1, subtitleDocMaxCues)
	}
	var total uint64
	for _, b := range t.SubtitleBlocks {
		total += uint64(b.Size)
	}
	if total > subtitleDocMaxBytes {
		return NotFound("subtitle track %d is over the %d-byte cap", t.Index+1, subtitleDocMaxBytes)
	}
	return nil
}
