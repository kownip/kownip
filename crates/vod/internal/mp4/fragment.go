// Fragment writer: styp + sidx + moof + mdat header (single-track DASH/HLS
// path) or moof + mdat header with interleaved multi-trun trafs (multi-track
// muxer path), then the streamed sample bytes.
//
// Ports:
//   - dash_packager_build_fragment_header (vod/dash/dash_packager.c:1764)
//     with styp (dash_packager.c:264), sidx (dash_packager.c:1681,1702) and
//     the sidx params (dash_packager.c:1723);
//   - the moof/trun atoms of vod/mp4/mp4_fragment.c (mfhd :8, tfhd :19,
//     tfdt :43, tfdt64 :54, trun sizes :65, video trun :82, audio trun :145,
//     flags vod/mp4/mp4_fragment.h:10-11);
//   - the multi-track interleaving of vod/mp4/mp4_muxer.c (run splitting
//     :380-455, trun writers :108-281, header :574-744).
package mp4

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// styp blobs, port of styp_atom / styp_atom_v2 (vod/dash/dash_packager.c:264,274).
var (
	// port of styp_atom (vod/dash/dash_packager.c:264): 28 bytes, v<2.
	stypV1 = []byte{
		0x00, 0x00, 0x00, 0x1c, 's', 't', 'y', 'p',
		'i', 's', 'o', '6', 0x00, 0x00, 0x00, 0x01,
		'i', 's', 'o', 'm', 'i', 's', 'o', '6',
		'd', 'a', 's', 'h',
	}
	// port of styp_atom_v2 (vod/dash/dash_packager.c:274): 24 bytes, v>=2.
	stypV2 = []byte{
		0x00, 0x00, 0x00, 0x18, 's', 't', 'y', 'p',
		'm', 's', 'd', 'h', 0x00, 0x00, 0x00, 0x00,
		'm', 's', 'd', 'h', 'm', 's', 'i', 'x',
	}
)

// trun flags, port of TRUN_VIDEO_FLAGS / TRUN_AUDIO_FLAGS
// (vod/mp4/mp4_fragment.h:10-11).
const (
	trunVideoFlags = 0xF01 // data offset, duration, size, key, delay
	trunAudioFlags = 0x301 // data offset, duration, size
)

// Muxer sample flags, port of mp4_muxer_write_video_trun_frame
// (vod/mp4/mp4_muxer.c:81): the muxer writes richer flags than the
// single-track path (0/0x00010000 in mp4_fragment.c:130-137) —
// 0x02000000 for key frames, 0x01010000 otherwise.
const (
	muxerVideoKeyFlag    = 0x02000000 // port of mp4_muxer.c:90
	muxerVideoNonKeyFlag = 0x01010000 // port of mp4_muxer.c:94
	singleVideoNonKey    = 0x00010000 // port of mp4_fragment.c:136
)

// sidx sizes: v0 is 44 bytes, v1 (earliest_pres_time > UINT_MAX) is 52.
// (CONTEXT.md 5.1; dash_packager_write_sidx_atom/sidx64_atom,
// vod/dash/dash_packager.c:1681,1702.)
const (
	sidxV0Size = 8 + 36
	sidxV1Size = 8 + 44
)

// trackKind classifies a fragment track for trun layout.
func trackKind(info *media.MediaInfo) (video bool) {
	return info.MediaType == media.MediaTypeVideo
}

// trunEntrySize returns the per-sample trun entry size: 16 bytes for video,
// 8 for audio (sizeof(trun_video_frame_t/audio_frame_t),
// vod/mp4/mp4_fragment.h:21-31).
func trunEntrySize(video bool) uint64 {
	if video {
		return 16
	}
	return 8
}

// writeSidx ports dash_packager_write_sidx_atom / _sidx64_atom
// (vod/dash/dash_packager.c:1681,1702). timescale is hardcoded
// DASH_TIMESCALE (90000); reference_size covers moof+mdat.
func writeSidx(w *boxWriter, earliestPresTime, totalDuration uint64, refSize uint32) {
	if earliestPresTime > 0xffffffff { // port of dash_packager_write_sidx64_atom (vod/dash/dash_packager.c:1702)
		w.u32(sidxV1Size)
		w.bytes([]byte{'s', 'i', 'd', 'x'})
		w.u32(0x01000000)
		w.u32(1)
		w.u32(media.DASHTimescale)
		w.u64(earliestPresTime)
		w.u64(0)
		w.u32(1)
		w.u32(refSize)
		w.u32(uint32(totalDuration))
		w.u32(0x90000000)
		return
	} // port of dash_packager_write_sidx_atom (vod/dash/dash_packager.c:1681)
	w.u32(sidxV0Size)
	w.bytes([]byte{'s', 'i', 'd', 'x'})
	w.u32(0)
	w.u32(1)
	w.u32(media.DASHTimescale)
	w.u32(uint32(earliestPresTime))
	w.u32(0)
	w.u32(1)
	w.u32(refSize)
	w.u32(uint32(totalDuration))
	w.u32(0x90000000)
}

// writeMfhd ports mp4_fragment_write_mfhd_atom (vod/mp4/mp4_fragment.c:8):
// sequence_number == segment_index.
func writeMfhd(w *boxWriter, segmentIndex uint32) { // port of mp4_fragment_write_mfhd_atom (vod/mp4/mp4_fragment.c:8)
	w.u32(8 + 8)
	w.bytes([]byte{'m', 'f', 'h', 'd'})
	w.u32(0)
	w.u32(segmentIndex)
}

// writeTfhd ports mp4_fragment_write_tfhd_atom (vod/mp4/mp4_fragment.c:19):
// default-base-is-moof always; the sample-description-index field only when
// SampleDescriptionIndex > 0.
func writeTfhd(w *boxWriter, trackID, sampleDescriptionIndex uint32) { // port of mp4_fragment_write_tfhd_atom (vod/mp4/mp4_fragment.c:19)
	flags := uint32(0x020000)
	size := uint32(8 + 8)
	if sampleDescriptionIndex > 0 {
		flags |= 0x02
		size += 4
	}
	w.u32(size)
	w.bytes([]byte{'t', 'f', 'h', 'd'})
	w.u32(flags)
	w.u32(trackID)
	if sampleDescriptionIndex > 0 {
		w.u32(sampleDescriptionIndex)
	}
}

// writeTfdt ports mp4_fragment_write_tfdt_atom / _tfdt64_atom
// (vod/mp4/mp4_fragment.c:43,54).
func writeTfdt(w *boxWriter, ept uint64, force64 bool) {
	if force64 || ept > 0xffffffff { // port of mp4_fragment_write_tfdt64_atom (vod/mp4/mp4_fragment.c:54)
		w.u32(8 + 12)
		w.bytes([]byte{'t', 'f', 'd', 't'})
		w.u32(0x01000000)
		w.u64(ept)
		return
	} // port of mp4_fragment_write_tfdt_atom (vod/mp4/mp4_fragment.c:43)
	w.u32(8 + 8)
	w.bytes([]byte{'t', 'f', 'd', 't'})
	w.u32(0)
	w.u32(uint32(ept))
}

// frameRef identifies one emitted sample in global mdat order.
type frameRef struct {
	track int
	index int
}

// run is one contiguous trun: frames[start:start+count] of one track,
// starting at mdatOffset within the mdat payload.
type run struct {
	track      int
	start      int
	count      int
	mdatOffset uint64
}

// interleave ports mp4_calculate_output_offsets + mp4_muxer_choose_stream
// (vod/mp4/mp4_muxer.c:380,326): frames are assigned sequential mdat offsets
// in DTS order with a 0.25s (timescale/4) hysteresis favouring the last
// selected stream; a new trun starts whenever the stream's next frame is not
// contiguous with its previous one.
//
// IMPLEMENTATION-DEFINED CHOICE (documented): the C seeds each stream's clock
// with rescale(clip_start_time) + first_frame_time_offset, i.e. absolute
// segment times, but the frozen FragmentTrack carries no absolute base
// (no clip_start_time / first_frame_time_offset fields), so every stream
// starts at 0 here — window-relative times. The mdat stays ordered and the
// timing stays correct (offsets are relative within the fragment); only the
// exact run boundaries may differ from the reference for segments past the
// first. Single-track output is unaffected (one run by construction).
func interleave(tracks []FragmentTrack) (runs []run, order []frameRef, totalSize uint64) {
	n := len(tracks)
	pos := make([]int, n)
	next := make([]uint64, n)
	timescale := make([]uint64, n)
	for i := range tracks {
		timescale[i] = uint64(tracks[i].Info.Timescale)
	}
	offsets := make([][]uint64, n)
	for i := range tracks {
		offsets[i] = make([]uint64, len(tracks[i].Frames))
	}
	// lastEnd tracks each stream's previous frame end for the contiguity
	// test (the C reads cur_frame_output_offset[-1] + last_frame_size,
	// mp4_muxer.c:410); lastSize == ^uint64(0) marks "no previous frame"
	// (the C's last_frame_size = UINT_MAX initial, mp4_muxer.c:530).
	lastEnd := make([]uint64, n)
	lastSize := make([]uint64, n)
	for i := range lastSize {
		lastSize[i] = ^uint64(0)
	}
	// runIdx remembers the open run per track so contiguous frames extend it.
	openRun := make([]int, n)
	for i := range openRun {
		openRun[i] = -1
	}
	var cur uint64
	selected := -1
	for {
		// port of mp4_muxer_choose_stream (vod/mp4/mp4_muxer.c:326):
		// sequential scan; the bar carries the current best's bonus, so
		// a later candidate must beat best.next (+ timescale/4 unless
		// best is the selected stream). Ties favour the earlier stream,
		// except that the first scan sets a bonused bar the second
		// stream beats with a strict < (so audio, evaluated second,
		// wins the opening tie and the mdat starts with audio).
		best := -1
		var bar uint64
		for i := range tracks {
			if pos[i] >= len(tracks[i].Frames) {
				continue
			}
			if best == -1 || next[i] < bar {
				best = i
				bar = next[i]
				if i != selected {
					bar += timescale[i] / 4 // prefer the last selected stream
				}
			}
		}
		if best == -1 {
			break
		}
		selected = best
		f := tracks[best].Frames[pos[best]]
		offsets[best][pos[best]] = cur
		if lastSize[best] == ^uint64(0) || cur != lastEnd[best] {
			runs = append(runs, run{track: best, start: pos[best], count: 0, mdatOffset: cur})
			openRun[best] = len(runs) - 1
		}
		runs[openRun[best]].count++
		order = append(order, frameRef{track: best, index: pos[best]})
		lastSize[best] = uint64(f.Size)
		lastEnd[best] = cur + uint64(f.Size)
		cur += uint64(f.Size)
		next[best] += uint64(f.Duration)
		pos[best]++
	}
	return runs, order, cur
}

// trafSize computes one traf box size for the given runs.
func trafSize(trackID, sdi uint32, tfdt64 bool, runs []run, video bool) uint64 {
	size := uint64(8) // traf header
	size += 8 + 8     // tfhd without sdi
	if sdi > 0 {
		size += 4
	}
	if tfdt64 {
		size += 8 + 12
	} else {
		size += 8 + 8
	}
	for _, r := range runs {
		size += 8 + 12 + uint64(r.count)*trunEntrySize(video)
	}
	return size
}

// writeTrunHeader ports mp4_muxer_write_trun_header
// (vod/mp4/mp4_muxer.c:61): data_offset is relative to the START of moof
// (default-base-is-moof), pointing at the run's first byte in the mdat.
func writeTrunHeader(w *boxWriter, dataOffset uint64, count int, video bool, version uint32) {
	var flags uint32
	if video {
		if version > 0 {
			flags = (1 << 24) | trunVideoFlags
		} else {
			flags = trunVideoFlags
		}
	} else {
		flags = trunAudioFlags
	}
	w.u32(uint32(8 + 12 + uint64(count)*trunEntrySize(video)))
	w.bytes([]byte{'t', 'r', 'u', 'n'})
	w.u32(flags)
	w.u32(uint32(count))
	w.u32(uint32(dataOffset))
}

// BuildFragmentHeader builds the fragment header: styp, sidx, moof (mfhd,
// one traf per track with tfhd/tfdt/trun*), and the 8-byte mdat size header.
//
// Single track (len(Tracks) == 1) is the dash_packager path
// (vod/dash/dash_packager.c:1764): styp + sidx + one traf with ONE trun,
// tfhd track_ID hardcoded 1, trun version (Version >= 2 ? 1 : 0) for video.
// Multi-track is the muxer path (vod/mp4/mp4_muxer.c:574): moof + mdat
// header only (no styp/sidx), tfhd track_ID = index+1, tfdt always 64-bit,
// video truns always version 1, interleaved runs from interleave.
func BuildFragmentHeader(p FragmentParams) (header []byte, mdatSize uint64, err error) {
	if len(p.Tracks) == 0 {
		return nil, 0, fmt.Errorf("mp4: fragment needs at least one track")
	}
	if len(p.Tracks) == 1 {
		return singleTrackHeader(p)
	}
	return multiTrackHeader(p)
}

// singleTrackHeader ports dash_packager_build_fragment_header
// (vod/dash/dash_packager.c:1764) without the encryption extensions.
func singleTrackHeader(p FragmentParams) ([]byte, uint64, error) {
	t := &p.Tracks[0]
	video := trackKind(&t.Info)
	count := len(t.Frames)
	var frameBytes, frameDur uint64
	for i := range t.Frames {
		frameBytes += uint64(t.Frames[i].Size)
		frameDur += uint64(t.Frames[i].Duration)
	}
	var styp []byte
	if p.Version >= 2 {
		styp = stypV2
	} else {
		styp = stypV1
	}
	sidx64 := p.EarliestPresentationTime > 0xffffffff
	var sidxSize uint64 = sidxV0Size
	if sidx64 {
		sidxSize = sidxV1Size
	}
	// tfdt is the first sample's decode time and the SIDX value is its
	// presentation time, so the two use the 64-bit forms independently.
	tfdt64 := t.EarliestPresentationTime > 0xffffffff
	tfhdSize := uint64(8 + 8)
	if p.SampleDescriptionIndex > 0 {
		tfhdSize += 4
	}
	var tfdtSize uint64 = 8 + 8
	if tfdt64 {
		tfdtSize = 8 + 12
	}
	trunSize := uint64(8+12) + uint64(count)*trunEntrySize(video)
	trafSize := uint64(8) + tfhdSize + tfdtSize + trunSize
	moofSize := uint64(8) + uint64(8+8) + trafSize // moof header + mfhd + traf
	mdatBoxSize := uint64(8) + frameBytes

	w := &boxWriter{buf: make([]byte, 0, uint64(len(styp))+sidxSize+moofSize+8)}
	w.bytes(styp)
	writeSidx(w, p.EarliestPresentationTime, frameDur, uint32(moofSize+mdatBoxSize))
	moofAt := len(w.buf)
	w.u32(0)
	w.bytes([]byte{'m', 'o', 'o', 'f'})
	writeMfhd(w, p.SegmentIndex)
	trafAt := len(w.buf)
	w.u32(0)
	w.bytes([]byte{'t', 'r', 'a', 'f'})
	// port of dash_packager.c:1869: tfhd track_ID hardcoded 1.
	writeTfhd(w, 1, p.SampleDescriptionIndex)
	// Single track: tfdt is THIS track's decode time (FragmentTrack.
	// EarliestPresentationTime); p.EarliestPresentationTime is only the SIDX
	// presentation time (dash_packager.c:1871 writes the same value in the
	// reference, but the two are different clocks whenever the fragment's
	// first sample is not at the stream's initial composition offset - G10).
	writeTfdt(w, t.EarliestPresentationTime, tfdt64)
	var trunVersion uint32
	if video && p.Version >= 2 {
		trunVersion = 1
	}
	// port of dash_packager.c:1882: first_frame_offset = moof_size + 8.
	writeTrunHeader(w, moofSize+8, count, video, trunVersion)
	if video {
		for i := range t.Frames {
			f := &t.Frames[i]
			w.u32(f.Duration)
			w.u32(f.Size)
			if f.KeyFrame != 0 {
				w.u32(0)
			} else {
				w.u32(singleVideoNonKey)
			}
			// port of mp4_fragment.c:138: rebased composition offset.
			w.u32(f.PTSDelay - p.InitialPTSDelay)
		}
	} else {
		for i := range t.Frames {
			f := &t.Frames[i]
			w.u32(f.Duration)
			w.u32(f.Size)
		}
	}
	putHeader(w.buf, trafAt, uint32(len(w.buf)-trafAt), "traf")
	putHeader(w.buf, moofAt, uint32(len(w.buf)-moofAt), "moof")
	w.u32(uint32(mdatBoxSize))
	w.bytes([]byte{'m', 'd', 'a', 't'})
	return w.buf, mdatBoxSize, nil
}

// multiTrackHeader ports mp4_muxer_init_fragment
// (vod/mp4/mp4_muxer.c:574): moof (mfhd + one traf per track with tfdt64 and
// the interleaved truns) + the mdat size header. No styp/sidx.
//
// tfdt: the frozen FragmentParams carries a single EarliestPresentationTime
// ("the sidx earliest_presentation_time and the tfdt value"), so every traf
// shares it. The reference computes per-track tfdt values that differ by the
// tracks' A/V start skew (e.g. seg1 video 360000 vs audio 360960); that skew
// is unrepresentable here and segment 0 (all zero) is unaffected. Sharing
// the fragment EPT keeps tfdt continuous across segments, which a
// per-segment restart would break.
func multiTrackHeader(p FragmentParams) ([]byte, uint64, error) {
	runs, _, totalBytes := interleave(p.Tracks)
	byTrack := make([][]run, len(p.Tracks))
	for _, r := range runs {
		byTrack[r.track] = append(byTrack[r.track], r)
	}
	// Sizes first (analytic, like mp4_muxer.c:622-646).
	var moofSize uint64 = 8 + uint64(8+8) // moof header + mfhd
	trafSizes := make([]uint64, len(p.Tracks))
	haveTraf := make([]bool, len(p.Tracks))
	for i := range p.Tracks {
		if len(byTrack[i]) == 0 {
			// A track with no samples in this window gets no traf at all.
			// A tfhd+tfdt-only traf (or a zero-sample trun) makes hls.js's
			// passthrough remuxer reject the fragment ("audio and video
			// sample timestamps do not overlap", "Duration parsed from mp4
			// should be greater than zero") and fall back to playlist
			// timing, which sets timestampOffset to the fragment start and
			// doubles the reported duration (hevc_aac.mp4: 24.02 s for a
			// 12.02 s file). tfdt would also be 0 for such a track - a
			// backwards jump.
			continue
		}
		haveTraf[i] = true
		video := trackKind(&p.Tracks[i].Info)
		trafSizes[i] = trafSize(uint32(i+1), 0, true, byTrack[i], video)
		moofSize += trafSizes[i]
	}
	mdatBoxSize := uint64(8) + totalBytes
	base := moofSize + 8 // trun data_offset base: moof start + mdat header

	w := &boxWriter{buf: make([]byte, 0, moofSize+8)}
	moofAt := len(w.buf)
	w.u32(0)
	w.bytes([]byte{'m', 'o', 'o', 'f'})
	writeMfhd(w, p.SegmentIndex)
	for i := range p.Tracks {
		if !haveTraf[i] {
			continue
		}
		t := &p.Tracks[i]
		video := trackKind(&t.Info)
		var initial uint32
		if video && t.Info.Video != nil {
			initial = t.Info.Video.InitialPTSDelay
		}
		trafAt := len(w.buf)
		w.u32(0)
		w.bytes([]byte{'t', 'r', 'a', 'f'})
		// port of mp4_muxer.c:682: tfhd track_ID = index+1, sdi 0.
		writeTfhd(w, uint32(i+1), 0)
		// The C writes one tfdt per traf from that traf's own earliest
		// presentation time (mp4_muxer.c; dash_packager.c:1871), and tracks
		// differ by their A/V start skew. A shared value taken from a track
		// that has no samples in this segment silently puts tfdt=0 on the
		// others - a backwards jump the harness caught on a tail segment.
		writeTfdt(w, t.EarliestPresentationTime, true)
		for _, r := range byTrack[i] {
			var ver uint32
			if video {
				ver = 1 // muxer video truns are always v1 (mp4_muxer.c:158)
			}
			writeTrunHeader(w, base+r.mdatOffset, r.count, video, ver)
			for k := 0; k < r.count; k++ {
				f := &t.Frames[r.start+k]
				w.u32(f.Duration)
				w.u32(f.Size)
				if video {
					// port of mp4_muxer_write_video_trun_frame
					// (vod/mp4/mp4_muxer.c:81).
					if f.KeyFrame != 0 {
						w.u32(muxerVideoKeyFlag)
					} else {
						w.u32(muxerVideoNonKeyFlag)
					}
					w.u32(f.PTSDelay - initial)
				}
			}
		}
		putHeader(w.buf, trafAt, uint32(len(w.buf)-trafAt), "traf")
	}
	putHeader(w.buf, moofAt, uint32(len(w.buf)-moofAt), "moof")
	w.u32(uint32(mdatBoxSize))
	w.bytes([]byte{'m', 'd', 'a', 't'})
	return w.buf, mdatBoxSize, nil
}

// WriteFragment writes header then each track's sample bytes into w.
// Port of the mp4_fragment_frame_writer_process / mp4_muxer_process_frames
// emit order (vod/mp4/mp4_fragment.c:283, vod/mp4/mp4_muxer.c:802): single
// track in frame order, multi-track in the interleave order, so the bytes
// land exactly where the header's data_offsets point. It streams (no
// full-fragment buffering).
func WriteFragment(w *media.SegmentWriter, p FragmentParams, r SampleReader) error {
	header, _, err := BuildFragmentHeader(p)
	if err != nil {
		return err
	}
	if err := w.Write(header); err != nil {
		return err
	}
	if len(p.Tracks) == 1 {
		for i := range p.Tracks[0].Frames {
			data, err := r.ReadFrame(&p.Tracks[0].Frames[i])
			if err != nil {
				return err
			}
			if err := w.Write(data); err != nil {
				return err
			}
		}
		return nil
	}
	_, order, _ := interleave(p.Tracks)
	for _, ref := range order {
		f := &p.Tracks[ref.track].Frames[ref.index]
		data, err := r.ReadFrame(f)
		if err != nil {
			return err
		}
		if err := w.Write(data); err != nil {
			return err
		}
	}
	return nil
}
