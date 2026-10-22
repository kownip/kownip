// Synthesised stsd: used when the parse did not carry
// PARSE_FLAG_SAVE_RAW_ATOMS (non-MP4 sources, or MP4 without the flag).
//
// Port of mp4_init_segment_build_stsd_atom and its helpers
// (vod/mp4/mp4_init_segment.c:481-691).
package mp4

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// esdsBoxSize ports mp4_esds_atom_size (vod/mp4/mp4_init_segment.c:9):
// ATOM_HEADER_SIZE + 29 + extra_data_len.
//
// Deviation (task A3): when there is no DecSpecificInfo payload there is no
// descriptor either. The reference always emits `05 00` (a zero-length
// descriptor), which ffmpeg's MP4 header parser rejects outright ("error
// reading header"). DTS-in-Matroska and MP3-in-Matroska are the codecs that
// reach this path with no extra data.
func esdsBoxSize(extraLen int) uint64 { return 8 + 27 + uint64(esdsDecSpecificSize(extraLen)) }

// esdsDecSpecificSize is the DecSpecificInfo descriptor's tag+length+payload,
// or zero when there is no payload.
func esdsDecSpecificSize(extraLen int) int {
	if extraLen == 0 {
		return 0
	}
	return 2 + extraLen
}

// synthStsdSize ports mp4_init_segment_get_stsd_atom_size
// (vod/mp4/mp4_init_segment.c:654).
func synthStsdSize(info *media.MediaInfo) (uint64, error) {
	size := uint64(8 + 8) // stsd header + version/flags/entries
	switch info.MediaType {
	case media.MediaTypeVideo:
		// port of mp4_init_segment.c:662: header + sample_entry + 70-byte
		// video body + codec box, for EVERY video codec — even ones the
		// writer below cannot emit (see synthStsd).
		size += 8 + 8 + 70 + 8 + uint64(len(info.ExtraData))
	case media.MediaTypeAudio:
		size += audioEntrySize(info)
	default:
		return 0, fmt.Errorf("mp4: cannot synthesise stsd for media type %d", info.MediaType)
	}
	return size, nil
}

// audioEntrySize ports mp4_init_segment_get_stsd_audio_entry_size
// (vod/mp4/mp4_init_segment.c:581).
func audioEntrySize(info *media.MediaInfo) uint64 {
	size := uint64(8 + 8 + 20) // entry header + sample_entry + stsd_audio_t
	if info.Format == fmtMP4A {
		size += esdsBoxSize(len(info.ExtraData))
	} else if info.CodecID == media.CodecFLAC {
		// ISO/IEC 14496-3: the fLaC entry carries a dfLa box holding
		// version/flags followed by FLAC metadata blocks. Matroska's
		// CodecPrivate starts with the stream marker "fLaC", which is not
		// part of dfLa; MP4 sources (unparsed by the C, see A4) would carry
		// the dfLa payload already.
		_, blocks := flacDFLaParts(info.ExtraData)
		size += 8 + 4 + uint64(len(blocks))
	} else {
		size += 8 + uint64(len(info.ExtraData))
	}
	return size
}

// flacDFLaParts splits the stored FLAC extradata into the dfLa version/flags
// word and the metadata blocks. Matroska CodecPrivate is "fLaC" + blocks; an
// MP4 source would already be version/flags + blocks. The allocation and the
// writer both go through this function, so they cannot disagree.
func flacDFLaParts(extra []byte) (vf, blocks []byte) {
	if len(extra) >= 4 && string(extra[:4]) == "fLaC" {
		return []byte{0, 0, 0, 0}, extra[4:]
	}
	if len(extra) >= 4 {
		return extra[:4], extra[4:]
	}
	return []byte{0, 0, 0, 0}, nil
}

// synthStsd ports mp4_init_segment_write_stsd_atom
// (vod/mp4/mp4_init_segment.c:674).
func synthStsd(info *media.MediaInfo) ([]byte, error) {
	size, err := synthStsdSize(info)
	if err != nil {
		return nil, err
	}
	w := &boxWriter{buf: make([]byte, 0, size)}
	at := len(w.buf)
	w.u32(0) // patched below
	w.bytes([]byte{'s', 't', 's', 'd'})
	w.u32(0)
	w.u32(1)
	var err2 error
	switch info.MediaType {
	case media.MediaTypeVideo:
		err2 = writeVideoEntry(w, info)
	case media.MediaTypeAudio:
		err2 = writeAudioEntry(w, info)
	default:
		err2 = fmt.Errorf("mp4: cannot synthesise stsd for media type %d", info.MediaType)
	}
	if err2 != nil {
		return nil, err2
	}
	putHeader(w.buf, at, uint32(len(w.buf)-at), "stsd")
	if uint64(len(w.buf)) != size {
		// The C fails the build here (VOD_UNEXPECTED when the written
		// length differs from the allocation, mp4_init_segment.c:930);
		// e.g. a VP9 track with extradata reserves a codec box the writer
		// never emits.
		return nil, fmt.Errorf("mp4: synthesised stsd length %d differs from allocated %d", len(w.buf), size)
	}
	return w.buf, nil
}

// writeVideoEntry ports mp4_init_segment_write_stsd_video_entry
// (vod/mp4/mp4_init_segment.c:501). The video body is the 70-byte
// sizeof(stsd_video_t), NOT the 78-byte ISO visual sample entry: the C
// struct lacks the 8 trailing bytes and the writer follows the struct.
// Only AVC (avcC) and HEVC (hvcC) get a codec box; anything else writes no
// box, which trips the length check in synthStsd exactly like the C's
// allocation check.
func writeVideoEntry(w *boxWriter, info *media.MediaInfo) error { // port of mp4_init_segment_write_stsd_video_entry (vod/mp4/mp4_init_segment.c:501)
	var width, height uint16
	if info.Video != nil {
		width, height = info.Video.Width, info.Video.Height
	}
	at := len(w.buf)
	w.u32(0) // entry size, patched below
	// format is copied from memory (LE word), not byte-swapped.
	var f [4]byte
	f[0], f[1], f[2], f[3] = byte(info.Format), byte(info.Format>>8), byte(info.Format>>16), byte(info.Format>>24)
	w.bytes(f[:])
	// sample_entry_t
	w.u32(0)
	w.u16(0)
	w.u16(1)
	// stsd_video_t (70 bytes)
	w.u16(0)
	w.u16(0)
	w.u32(0)
	w.u32(0)
	w.u32(0)
	w.u16(width)
	w.u16(height)
	w.u32(0x00480000)
	w.u32(0x00480000)
	w.u32(0)
	w.u16(1)
	w.zero(32)
	w.u16(0x18)
	w.u16(0xffff)
	switch info.CodecID {
	case media.CodecAVC: // port of mp4_init_segment_write_avcc_atom (vod/mp4/mp4_init_segment.c:481)
		w.u32(uint32(8 + len(info.ExtraData)))
		w.bytes([]byte{'a', 'v', 'c', 'C'})
		w.bytes(info.ExtraData)
	case media.CodecHEVC: // port of mp4_init_segment_write_hvcc_atom (vod/mp4/mp4_init_segment.c:491)
		w.u32(uint32(8 + len(info.ExtraData)))
		w.bytes([]byte{'h', 'v', 'c', 'C'})
		w.bytes(info.ExtraData)
	}
	putHeader(w.buf, at, uint32(len(w.buf)-at), string(f[:]))
	return nil
}

// writeAudioEntry ports mp4_init_segment_write_stsd_audio_entry
// (vod/mp4/mp4_init_segment.c:600).
func writeAudioEntry(w *boxWriter, info *media.MediaInfo) error { // port of mp4_init_segment_write_stsd_audio_entry (vod/mp4/mp4_init_segment.c:600)
	var channels, bits uint16
	var sampleRate uint32
	if info.Audio != nil {
		channels, bits, sampleRate = info.Audio.Channels, info.Audio.BitsPerSample, info.Audio.SampleRate
	}
	at := len(w.buf)
	w.u32(0) // entry size, patched below
	var f [4]byte
	f[0], f[1], f[2], f[3] = byte(info.Format), byte(info.Format>>8), byte(info.Format>>16), byte(info.Format>>24)
	w.bytes(f[:])
	// sample_entry_t
	w.u32(0)
	w.u16(0)
	w.u16(1)
	// stsd_audio_t (20 bytes)
	w.u32(0)
	w.u32(0)
	w.u16(channels)
	w.u16(bits)
	w.u16(0)
	w.u16(0)
	w.u16(uint16(sampleRate))
	w.u16(0)
	if info.Format == fmtMP4A {
		writeEsds(w, info)
	} else if info.CodecID == media.CodecFLAC {
		// fLaC sample entry + dfLa box (ISO/IEC 14496-3). The C writes no box
		// at all and lets the extradata overlap the next atom (A4); a real
		// dfLa is both correct and accepted by ffmpeg.
		vf, blocks := flacDFLaParts(info.ExtraData)
		w.u32(uint32(8 + 4 + len(blocks)))
		w.bytes([]byte{'d', 'f', 'L', 'a'})
		w.bytes(vf)
		w.bytes(blocks)
	} else {
		var name []byte
		switch info.CodecID {
		case media.CodecAC3:
			name = []byte{'d', 'a', 'c', '3'}
		case media.CodecEAC3:
			name = []byte{'d', 'e', 'c', '3'}
		case media.CodecOpus:
			name = []byte{'d', 'O', 'p', 's'}
		default:
			// The C writes no box here either, tripping its length
			// check; synthStsd reports the same mismatch.
			putHeader(w.buf, at, uint32(len(w.buf)-at), string(f[:]))
			return nil
		}
		w.u32(uint32(8 + len(info.ExtraData)))
		w.bytes(name)
		w.bytes(info.ExtraData)
	}
	putHeader(w.buf, at, uint32(len(w.buf)-at), string(f[:]))
	return nil
}

// writeEsds ports mp4_init_segment_write_esds_atom
// (vod/mp4/mp4_init_segment.c:546). Descriptor lengths are single bytes,
// not varints; avg and max bitrate are both media_info->bitrate.
//
// The DecSpecificInfo descriptor is omitted when ExtraData is empty (task A3);
// a zero-length one is rejected by ffmpeg's MP4 header parser. esdsBoxSize
// makes the same choice, so the allocation and the write cannot disagree.
func writeEsds(w *boxWriter, info *media.MediaInfo) { // port of mp4_init_segment_write_esds_atom (vod/mp4/mp4_init_segment.c:546)
	extraLen := len(info.ExtraData)
	var objectType uint8
	if info.Audio != nil {
		objectType = info.Audio.ObjectTypeID
	}
	esLen := 21 // ES_ID + flags + DecConfig + SL, no DecSpecificInfo
	configLen := 13
	if extraLen > 0 {
		esLen = 23 + extraLen
		configLen = 15 + extraLen
	}
	w.u32(uint32(esdsBoxSize(extraLen)))
	w.bytes([]byte{'e', 's', 'd', 's'})
	w.u32(0)
	w.bytes([]byte{0x03, byte(esLen)})     // ES descr tag + len
	w.u16(1)                               // track id
	w.bytes([]byte{0x00})                  // flags
	w.bytes([]byte{0x04, byte(configLen)}) // DecConfig descr tag + len
	w.bytes([]byte{objectType})
	w.bytes([]byte{0x15}) // stream type
	w.bytes([]byte{0x00, 0x00, 0x00})
	w.u32(info.Bitrate)
	w.u32(info.Bitrate)
	if extraLen > 0 {
		w.bytes([]byte{0x05, byte(extraLen)}) // DecSpecific descr tag + len
		w.bytes(info.ExtraData)
	}
	w.bytes([]byte{0x06, 0x01, 0x02}) // SL descr
}
