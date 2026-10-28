// Raw PGS for a client-side renderer (backlog B4b).
//
// sub-t<N>.sup serves an embedded S_HDMV/PGS track as a standard .sup stream,
// so a native player (mpv, VLC, ExoPlayer) or a browser renderer can draw the
// bitmap subtitles itself. The stream is built per request from the track's
// block table and the file the asset holds: nothing is cached, so the cached
// asset and its byte accounting do not change. The block table is already in
// the index blob, so a warm start serves the same bytes.
//
// The track stays refused as subtitle_image_based on the WebVTT and manifest
// paths; Probe advertises this route through Track.RawSubtitle.
package httpx

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// SubtitlePGSContentType is the content type of a served .sup body.
const SubtitlePGSContentType = "application/octet-stream"

// SubtitlePGSBody returns the .sup stream of the subtitle track the route
// names. It is NotFound for a non-Matroska asset, a track number with no
// subtitle track, a track that is not PGS, and a track over the cue or byte
// caps (the same caps that drop a track from the WebVTT path). A payload that
// cannot be read is a server error.
func (e *Engine) SubtitlePGSBody(route *Route, asset *Asset) ([]byte, string, error) {
	if asset.Format != media.FormatIDMKV || asset.file == nil {
		return nil, "", NotFound("no PGS subtitle track in %q", asset.ID)
	}
	t := subtitleTrackByNumber(asset, route.SubtitleIndex)
	if t == nil {
		return nil, "", NotFound("no subtitle track %d in %q", route.SubtitleIndex, asset.ID)
	}
	if t.MediaInfo.CodecID != media.CodecPGS {
		return nil, "", NotFound("subtitle track %d of %q is not PGS", route.SubtitleIndex, asset.ID)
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
			StartMs: int64(b.StartMS),
			Data:    data[i],
		}
	}
	return subtitles.BuildPGSFile(blocks), SubtitlePGSContentType, nil
}
