package webm

import (
	"encoding/binary"
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// FragmentParams are the inputs to AssembleFragment: one request track with
// the frames selected for the segment window (decode order), in the request
// timescale (90000).
type FragmentParams struct {
	Track media.Track
	// Frames is the window's frame table (a subslice of Track.Frames).
	Frames []media.Frame
	// FirstDTS is the decode time of Frames[0] in Timescale units — the
	// tfdt-equivalent the Cluster timecode derives from (the C reads the
	// window's first_frame_time_offset, mkv_builder.c:608).
	FirstDTS uint64
	// Timescale is the request timescale (90000 for DASH).
	Timescale uint32
	// Read returns the payload bytes of one frame (MP4: file slice;
	// MKV: cluster-window slice — see httpx.sampleSource).
	Read func(f *media.Frame) ([]byte, error)
}

// clusterTimecode ports the cluster_timecode computation in
// mkv_builder_frame_writer_init (vod/mkv/mkv_builder.c:596-610): the
// window's first frame time offset plus its PTS delay, rescaled to
// milliseconds, plus the clip start time (0 for a single-file asset).
//
// NOTE (faithful port, slight wart): the per-block timecodes below are ALSO
// relative PTS values starting from the window's own relative_dts = 0, so
// for a nonzero first-frame PTS delay the absolute first-frame PTS is
// counted twice (cluster + block). The DASH-WebM codec set carries no
// composition offsets (verified: pts == dts on every oracle and reference
// fragment), so the wart never fires on this path; changing the formula
// would diverge from the C for no measurable gain.
func clusterTimecode(firstDTS uint64, firstPTSDelay uint32, timescale uint32) uint64 { // port of mkv_builder.c:608-610
	return media.RescaleTime(firstDTS+uint64(firstPTSDelay), timescale, 1000)
}

// blockTimecode ports the per-frame timecode in mkv_builder_write_frame_header
// (vod/mkv/mkv_builder.c:730-735): relative_pts = relative_dts + pts_delay,
// rescaled to milliseconds, stored as a signed int16 relative to the
// Cluster timecode. relativeDTS is the window-relative decode offset of the
// frame (0 for the first frame of the fragment).
func blockTimecode(relativeDTS uint64, ptsDelay uint32, timescale uint32) int16 { // port of mkv_builder.c:734-735
	return int16(media.RescaleTime(relativeDTS+uint64(ptsDelay), timescale, 1000))
}

// simpleBlockHeader ports mkv_builder_write_clear_frame_header
// (vod/mkv/mkv_builder.c:712-727): SimpleBlock ID, minimal data-size VInt
// over the 4-byte block header plus payload, track number 1 (0x81), the
// int16 timecode, and the flags byte (0x80 for a key frame — audio counts
// as key via the writer state's key_frame init,
// mkv_builder_init_track, mkv_builder.c:528 — 0x00 otherwise). No lacing
// bits are ever set, and the encrypted/signal-byte forms are not ported
// (no DRM in this server).
func simpleBlockHeader(payloadSize uint32, timecode int16, key bool) []byte { // port of mkv_builder_write_clear_frame_header (vod/mkv/mkv_builder.c:712)
	dataSize := uint64(4 + payloadSize)
	h := make([]byte, 0, 8)
	h = appendID(h, idSimpleBlock)
	h = appendNum(h, dataSize, 0)
	h = append(h, 0x81) // track number 1, port of ebml_write_num_1(p, 1)
	var tc [2]byte
	binary.BigEndian.PutUint16(tc[:], uint16(timecode))
	h = append(h, tc[:]...)
	if key {
		h = append(h, 0x80)
	} else {
		h = append(h, 0x00)
	}
	return h
}

// AssembleFragment ports the clear (unencrypted) output of
// mkv_builder_frame_writer_init + mkv_builder_frame_writer_process
// (vod/mkv/mkv_builder.c:537-931): one Cluster with the Cluster timecode
// element followed by one SimpleBlock per frame, each block header
// immediately followed by its payload. Sizes are analytic (the C sizes the
// response header up front, mkv_builder.c:612-624), so the returned length
// is the exact Content-Length.
//
// An empty frame selection emits a Cluster carrying only the timecode,
// exactly as the C does when a window holds no frames (frame_headers_size
// 0, cluster with timecode only).
func AssembleFragment(p FragmentParams) ([]byte, error) { // port of mkv_builder_frame_writer_init/process (vod/mkv/mkv_builder.c:537)
	if p.Timescale == 0 {
		return nil, fmt.Errorf("webm: fragment needs a nonzero timescale")
	}
	if p.Read == nil {
		return nil, fmt.Errorf("webm: fragment needs a frame reader")
	}
	audio := p.Track.MediaInfo.MediaType == media.MediaTypeAudio

	// Block headers first (analytic sizing, like the C's header pass).
	headers := make([][]byte, len(p.Frames))
	var relDTS uint64
	for i := range p.Frames {
		f := &p.Frames[i]
		headers[i] = simpleBlockHeader(f.Size, blockTimecode(relDTS, f.PTSDelay, p.Timescale), f.KeyFrame != 0 || audio)
		relDTS += uint64(f.Duration)
	}

	var clusterTC uint64
	if len(p.Frames) > 0 {
		clusterTC = clusterTimecode(p.FirstDTS, p.Frames[0].PTSDelay, p.Timescale)
	} else {
		clusterTC = clusterTimecode(p.FirstDTS, 0, p.Timescale)
	}

	// Cluster payload size: timecode element (1 + 1 + uint bytes) plus
	// every block header and payload.
	clusterSize := uint64(1 + 1 + uintPayloadSize(clusterTC))
	for i := range p.Frames {
		clusterSize += uint64(len(headers[i])) + uint64(p.Frames[i].Size)
	}

	out := make([]byte, 0, 4+uint64(numSize(clusterSize))+clusterSize)
	out = appendID(out, idCluster)
	out = appendNum(out, clusterSize, 0)
	out = uintElement(out, idClusterTC, clusterTC)
	for i := range p.Frames {
		out = append(out, headers[i]...)
		payload, err := p.Read(&p.Frames[i])
		if err != nil {
			return nil, err
		}
		if uint64(len(payload)) != uint64(p.Frames[i].Size) {
			return nil, fmt.Errorf("webm: frame %d payload is %d bytes, table says %d", i, len(payload), p.Frames[i].Size)
		}
		out = append(out, payload...)
	}
	return out, nil
}
