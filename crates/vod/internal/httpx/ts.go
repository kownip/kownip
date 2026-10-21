// MPEG-TS segment bodies: slice each track's frames for the segment window
// and mux through internal/mpegts (the W11 TS muxer, byte-targeted at the
// reference's hls_muxer + mpegts_encoder_filter under the location defaults:
// interleave off, align on).
//
// Selection semantics mirror FragmentBody (bodies.go): the same tracks, the
// same SegmentRange window over the request tracks' max duration, the same
// per-track frame slicing. Timestamps stay absolute (no initial-PTS-delay
// rebasing: the TS path's align_pts defaults to 0), so the muxer accumulates
// DTS from each track's first sliced DTS with PTS = DTS + rescaled PTSDelay.
package httpx

import (
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mpegts"
)

// TSContentType ports mpeg_ts_content_type
// (reference/nginx-vod-module/ngx_http_vod_hls.c:49). httpx cannot import
// internal/hls for the constant (hls imports httpx), so it is restated here;
// server.go serves it on every .ts response.
const TSContentType = "video/MP2T"

// maxKeyFrameBitrateTestSamples ports MAX_KEY_FRAME_BITRATE_TEST_SAMPLES
// (vod/mp4/mp4_parser.c:53).
const maxKeyFrameBitrateTestSamples = 1000

// TSBody builds an MPEG-TS segment for the request's tracks. It serves every
// .ts request on both HLS locations: segment selection is by filename
// extension, not by location (measured: seg-1-v1-a1.ts is 200 with identical
// bytes under /local/hls/ and /local/hlsfmp4/, and hevc_aac.mp4 serves
// HEVC-in-TS the same way).
func (e *Engine) TSBody(route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	startMs, endMs, ok := e.SegmentRange(initDurationMillis(tracks), route.SegmentIndex)
	if !ok {
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	startTick := startMs * uint64(route.Desc.Timescale) / 1000
	endTick := endMs * uint64(route.Desc.Timescale) / 1000
	groups := make([][]media.Frame, len(tracks))
	bases := make([]uint64, len(tracks))
	sliced := make([][]media.Frame, len(tracks))
	for i := range tracks {
		frames, first, _, _ := sliceFrames(&tracks[i], startTick, endTick)
		sliced[i], bases[i] = frames, first
		groups[i] = frames
	}
	// C1: one span read covers every selected sample (MP4); MKV slices the
	// retained window as before.
	src, base, err := e.sampleBuffer(asset, groups)
	if err != nil {
		return nil, "", err
	}
	reader := fileSampleReader{src: src, base: base}
	in := make([]mpegts.InTrack, len(tracks))
	for i := range tracks {
		in[i] = mpegts.InTrack{
			Info:   tracks[i].MediaInfo,
			Frames: sliced[i],
			Base:   bases[i],
			Read: func(f *media.Frame) ([]byte, error) {
				return reader.ReadFrame(f)
			},
		}
	}
	if len(in) == 0 {
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	body, err := mpegts.BuildSegment(in, route.SegmentIndex)
	if err != nil {
		return nil, "", err
	}
	return body, TSContentType, nil
}

// VideoKeyFrameBitrate ports the value side of
// mp4_parser_parse_stsz_atom_key_frame_bitrate
// (reference/nginx-vod-module/vod/mp4/mp4_parser.c:1615-1740) for the HLS
// master request (which parses PARSE_FLAG_KEY_FRAME_BITRATE): the
// #EXT-X-I-FRAME-STREAM-INF BANDWIDTH.
//
// Rules, exactly as the C:
//   - no stss atom (size 0, optional) or zero sync entries: bitrate stays 0,
//     so no I-frame variant. In particular an all-intra file WITHOUT stss
//     emits none (measured on avc_aac_allkey.mp4), while MKV never computes
//     it at all (CONTEXT.md §4.5). The frame table cannot show stss
//     presence (absent reads as all-key per D7), so MP4 presence is detected
//     by scanning the source moov for the atom (hasStss); non-MP4 assets
//     always yield 0.
//   - uniform stsz: uniform_size * stss_entries * timescale * 8 /
//     full_duration (closed form). Uniformity is read off the frame sizes;
//     stss_entries is the key count.
//   - otherwise: total(first <=1000 sync-sample sizes) * stss_entries *
//     timescale * 8 / (sampled * full_duration). stss entries ascend, so the
//     first key frames in decode order are the sample.
//
// t is the SERVED track (request timescale, here 90000): the C computes at
// master-request time in HLS_TIMESCALE, so timescale/fullDuration here are
// already the values the formula takes.
//
// C1: presence comes from the precomputed Asset.HasStss (Data is not
// retained for MP4); hasStss stays as the unit-tested probe.
func VideoKeyFrameBitrate(asset *Asset, t media.Track) uint32 {
	if t.MediaInfo.MediaType != media.MediaTypeVideo ||
		t.MediaInfo.Video == nil ||
		asset.Format != media.FormatIDMP4 ||
		!asset.HasStss {
		return 0
	}
	timescale := uint64(t.MediaInfo.Timescale)
	full := t.MediaInfo.FullDuration
	if full == 0 {
		return 0
	}
	var keys uint32
	uniform := true
	var first uint32
	for i := range t.Frames {
		if t.Frames[i].KeyFrame == 0 {
			continue
		}
		if keys == 0 {
			first = t.Frames[i].Size
		} else if t.Frames[i].Size != first {
			uniform = false
		}
		keys++
	}
	if keys == 0 {
		return 0
	}
	if uniform {
		return uint32(uint64(first) * uint64(keys) * timescale * 8 / full)
	}
	var total uint64
	var sampled uint32
	for i := range t.Frames {
		if t.Frames[i].KeyFrame == 0 {
			continue
		}
		if sampled >= maxKeyFrameBitrateTestSamples {
			break
		}
		total += uint64(t.Frames[i].Size)
		sampled++
	}
	if sampled == 0 {
		return 0
	}
	return uint32(total * uint64(keys) * timescale * 8 / (uint64(sampled) * full))
}

// hasStss reports whether the MP4 source's moov contains an stss atom. Port
// of the `stss->size == 0 → return VOD_OK (bitrate untouched)' preamble of
// mp4_parser_parse_stsz_atom_key_frame_bitrate (mp4_parser.c:1629-1642): only
// existence is needed, so this is a contained box walk (top-level atoms,
// then moov → trak → mdia → minf → stbl), not a demuxer. Sizes 1 (64-bit) and
// 0 (to EOF) are honoured; truncated walks report false.
func hasStss(data []byte) bool {
	// Top level: find moov.
	for _, b := range walkBoxes(data) {
		if b.typ == "moov" {
			return findBox(data[b.payload:b.payload+b.size], "stss", []string{"trak", "mdia", "minf", "stbl"}, 0)
		}
	}
	return false
}

// box is one MP4 box header: type, payload offset and size.
type box struct {
	typ     string
	payload int // offset of payload in the walked slice
	size    int // payload size
}

// walkBoxes splits buf into top-level boxes (the atom walker,
// vod/mp4/mp4_parser_base.c:mp4_parser_parse_atoms, reduced to splitting:
// 8-byte header, size 1 → 16-byte header, size 0 → rest of buffer).
func walkBoxes(buf []byte) []box {
	var out []box
	pos := 0
	for len(buf)-pos >= 8 {
		size := uint64(buf[pos])<<24 | uint64(buf[pos+1])<<16 | uint64(buf[pos+2])<<8 | uint64(buf[pos+3])
		typ := string(buf[pos+4 : pos+8])
		hdr := 8
		if size == 1 {
			if len(buf)-pos < 16 {
				return out
			}
			size = uint64(buf[pos+8])<<56 | uint64(buf[pos+9])<<48 | uint64(buf[pos+10])<<40 |
				uint64(buf[pos+11])<<32 | uint64(buf[pos+12])<<24 | uint64(buf[pos+13])<<16 |
				uint64(buf[pos+14])<<8 | uint64(buf[pos+15])
			hdr = 16
		} else if size == 0 {
			size = uint64(len(buf) - pos)
		}
		if size < uint64(hdr) || pos+int(size) > len(buf) {
			return out
		}
		out = append(out, box{typ: typ, payload: pos + hdr, size: int(size) - hdr})
		pos += int(size)
	}
	return out
}

// findBox searches buf (a container payload) for a box of type want,
// descending only through the listed container types in order. depth guards
// pathological nesting.
func findBox(buf []byte, want string, containers []string, depth int) bool {
	if depth > 8 {
		return false
	}
	for _, b := range walkBoxes(buf) {
		if b.typ == want {
			return true
		}
		for _, c := range containers {
			if b.typ == c {
				if findBox(buf[b.payload:b.payload+b.size], want, containers, depth+1) {
					return true
				}
				break
			}
		}
	}
	return false
}
