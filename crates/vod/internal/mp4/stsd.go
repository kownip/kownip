package mp4

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// parseStsd ports mp4_parser_parse_stsd_atom (vod/mp4/mp4_parser.c:2424-2517).
// port of mp4_parser_parse_stsd_atom (vod/mp4/mp4_parser.c:2424)
// Entry header is 8 bytes (size BE32, format LE32 — the endianness trap),
// plus 8 more bytes when size >= 16; then a fixed 78-byte video
// (stsd_video_t) or 20-byte audio (stsd_audio_t) body is skipped, and whatever
// remains before the next entry is parsed for codec atoms. Multiple entries
// are walked; the last one wins, like the C's loop.
func parseStsd(mp *metaParse, a atomInfo) error {
	if mp.info.MediaType != media.MediaTypeVideo && mp.info.MediaType != media.MediaTypeAudio &&
		mp.info.MediaType != media.MediaTypeSubtitle {
		return nil
	}
	if !a.present() || len(a.payload) < 8 {
		return fmt.Errorf("%w: stsd atom size %d too small", ErrBadData, len(a.payload))
	}
	entries := be32(a.payload[4:8])
	cur := a.payload[8:]
	for ; entries > 0; entries-- {
		if len(cur) < 8 {
			return fmt.Errorf("%w: stsd not enough room for stsd entry", ErrBadData)
		}
		size := be32(cur[:4])
		mp.info.Format = le32(cur[4:8])
		if size < 8 {
			return fmt.Errorf("%w: stsd entry size %d is smaller than its header", ErrBadData, size)
		}
		if uint64(size) > uint64(len(cur)) {
			return fmt.Errorf("%w: stsd entry overflow the stream", ErrBadData)
		}
		entry := cur[:size]
		cur = cur[size:]
		if mp.info.MediaType == media.MediaTypeSubtitle {
			// 3GPP timed-text (tx3g) and the other text entries carry their
			// payload format in the 4CC only; the entry body (display flags,
			// justification, style, ftab) and any child boxes (vttC, etc.)
			// carry nothing the WebVTT conversion needs (task B1c).
			continue
		}
		pos := 8
		if size >= 16 {
			pos += 8 // stsd_large_entry_header_t
		}
		var err error
		if mp.info.MediaType == media.MediaTypeVideo {
			pos, err = skipStsdVideo(mp, entry, pos)
		} else {
			pos, err = skipStsdAudio(mp, entry, pos)
		}
		if err != nil {
			return err
		}
		if pos > len(entry) {
			return fmt.Errorf("%w: stsd stream overflow before reaching extra data", ErrBadData)
		}
		if pos+8 < len(entry) {
			var dispatch func(ctx *metaParse, child atomInfo) error
			if mp.info.MediaType == media.MediaTypeVideo {
				dispatch = parseVideoExtraAtom
			} else {
				dispatch = parseAudioExtraAtom
			}
			if err := walkAtoms(entry[pos:], true, func(child atomInfo) error {
				return dispatch(mp, child)
			}); err != nil {
				return err
			}
		}
	}
	return nil
}

// skipStsdVideo ports mp4_parser_skip_stsd_atom_video
// (vod/mp4/mp4_parser.c:2338-2387): 70-byte stsd_video_t body (mp4_defs.h:
// width/height at +16/+18) plus the optional QuickTime palette.
// port of mp4_parser_skip_stsd_atom_video (vod/mp4/mp4_parser.c:2338)
func skipStsdVideo(mp *metaParse, entry []byte, pos int) (int, error) {
	if pos+70 > len(entry) {
		return 0, fmt.Errorf("%w: stsd failed to skip audio/video data", ErrBadData)
	}
	video := entry[pos : pos+70]
	// width/height at +16/+18 (mp4_defs.h:289-299 stsd_video_t).
	if mp.info.Video == nil {
		mp.info.Video = &media.VideoInfo{}
	}
	mp.info.Video.Width = be16(video[16:18])
	mp.info.Video.Height = be16(video[18:20])
	bits := be16(video[66:68])
	colorTable := be16(video[68:70])
	depth := bits & 0x1F
	grey := bits & 0x20
	pos += 70
	if depth == 2 || depth == 4 || depth == 8 {
		if grey == 0 && colorTable == 0 {
			if pos+8 > len(entry) {
				return 0, fmt.Errorf("%w: stsd failed to skip audio/video data", ErrBadData)
			}
			start := be32(entry[pos : pos+4])
			end := be16(entry[pos+6 : pos+8])
			pos += 8
			if start <= 255 && end <= 255 && end >= uint16(start) {
				pos += int(end-uint16(start)+1) * 8 // palette entries
			}
		}
	}
	return pos, nil
}

// skipStsdAudio ports mp4_parser_skip_stsd_atom_audio
// (vod/mp4/mp4_parser.c:2390-2421): 20-byte body; channels, bits,
// packet size, sample rate as 16.16 fixed >> 16; version 1/2 extras.
// port of mp4_parser_skip_stsd_atom_audio (vod/mp4/mp4_parser.c:2390)
func skipStsdAudio(mp *metaParse, entry []byte, pos int) (int, error) {
	if pos+20 > len(entry) {
		return 0, fmt.Errorf("%w: stsd failed to skip audio/video data", ErrBadData)
	}
	audio := entry[pos : pos+20]
	if mp.info.Audio == nil {
		mp.info.Audio = &media.AudioInfo{}
	}
	mp.info.Audio.Channels = be16(audio[8:10])
	mp.info.Audio.BitsPerSample = be16(audio[10:12])
	mp.info.Audio.PacketSize = be16(audio[14:16])
	mp.info.Audio.SampleRate = be32(audio[16:20]) >> 16
	version := be16(audio[:2])
	pos += 20
	switch version {
	case 1:
		pos += 16 // stsd_audio_qt_version_1_t
	case 2:
		pos += 36 // stsd_audio_qt_version_2_t
	}
	return pos, nil
}

// parseVideoExtraAtom ports mp4_parser_parse_video_extra_data_atom
// (vod/mp4/mp4_parser.c:2001-2037): avcc/hvcc/vpcc/av1c verbatim become
// extra_data; dvcc/dvvc feed the DOVI profile/level; sinf reveals the
// original (encrypted) format via frma.
// port of mp4_parser_parse_video_extra_data_atom (vod/mp4/mp4_parser.c:2001)
func parseVideoExtraAtom(mp *metaParse, child atomInfo) error {
	switch child.name {
	case "sinf":
		return parseSinf(mp, child)
	case "dvcc", "dvvc":
		if len(child.payload) <= 3 {
			return nil
		}
		if mp.info.Video == nil {
			mp.info.Video = &media.VideoInfo{}
		}
		mp.info.Video.DoviProfile = child.payload[2] >> 1
		mp.info.Video.DoviLevel = ((child.payload[2] & 1) << 5) | (child.payload[3] >> 3)
		return nil
	case "avcC", "hvcC", "vpcC", "av1C":
		mp.info.ExtraData = append([]byte(nil), child.payload...)
		return nil
	}
	return nil
}

// parseSinf ports mp4_parser_parse_sinf_atom + mp4_parser_parse_sinf_atoms
// (vod/mp4/mp4_parser.c:1965-1998): retain the sinf box (the writer strips it
// from RawStsd later) and read the original format out of frma.
// port of mp4_parser_parse_sinf_atom (vod/mp4/mp4_parser.c:1987)
func parseSinf(mp *metaParse, child atomInfo) error {
	mp.sinf = child
	return walkAtoms(child.payload, true, func(grand atomInfo) error {
		if grand.name != "frma" {
			return nil
		}
		if len(grand.payload) < 4 {
			return fmt.Errorf("%w: sinf frma atom size %d too small", ErrBadData, len(grand.payload))
		}
		mp.info.Format = le32(grand.payload[:4])
		return nil
	})
}

// Channel-layout bits, aligned with ffmpeg AV_CH_*
// (vod/media_format.h:85-109).
const (
	chFrontLeft          = 0x00000001
	chFrontRight         = 0x00000002
	chFrontCenter        = 0x00000004
	chLowFrequency       = 0x00000008
	chBackLeft           = 0x00000010
	chBackRight          = 0x00000020
	chFrontLeftOfCenter  = 0x00000040
	chFrontRightOfCenter = 0x00000080
	chBackCenter         = 0x00000100
	chSideLeft           = 0x00000200
	chSideRight          = 0x00000400
	chTopCenter          = 0x00000800
	chTopFrontLeft       = 0x00001000
	chTopFrontCenter     = 0x00002000
	chTopFrontRight      = 0x00004000
	chWideLeft           = 0x0000000080000000
	chWideRight          = 0x0000000100000000
	chSurroundDirectL    = 0x0000000200000000
	chSurroundDirectR    = 0x0000000400000000
	chLowFrequency2      = 0x0000000800000000
)

// ac3ChannelLayout ports mp4_parser_get_ac3_channel_layout
// (vod/mp4/mp4_parser.c:2124-2168).
// port of mp4_parser_get_ac3_channel_layout (vod/mp4/mp4_parser.c:2124)
func ac3ChannelLayout(acmod, lfeon uint8, chanLoc uint16) uint64 {
	acmodLayouts := []uint64{
		chFrontLeft | chFrontRight,                                            // stereo
		chFrontCenter,                                                         // mono
		chFrontLeft | chFrontRight,                                            // stereo
		chFrontLeft | chFrontRight | chFrontCenter,                            // surround
		chFrontLeft | chFrontRight | chBackCenter,                             // 2.1
		chFrontLeft | chFrontRight | chFrontCenter | chBackCenter,             // 4.0
		chFrontLeft | chFrontRight | chSideLeft | chSideRight,                 // 2.2
		chFrontLeft | chFrontRight | chFrontCenter | chSideLeft | chSideRight, // 5.0
	}
	lfeLayouts := []uint64{0, chLowFrequency}
	locLayouts := []uint64{
		chFrontLeftOfCenter | chFrontRightOfCenter,
		chBackLeft | chBackRight,
		chBackCenter,
		chTopCenter,
		chSurroundDirectL | chSurroundDirectR,
		chWideLeft | chWideRight,
		chTopFrontLeft | chTopFrontRight,
		chTopFrontCenter,
		chLowFrequency2,
	}
	result := acmodLayouts[acmod] | lfeLayouts[lfeon]
	for i, bit := range locLayouts {
		if chanLoc&(1<<uint(i)) != 0 {
			result |= bit
		}
	}
	return result
}

func popcount64(x uint64) int {
	n := 0
	for x != 0 {
		n += int(x & 1)
		x >>= 1
	}
	return n
}

// parseAudioExtraAtom ports mp4_parser_parse_audio_extra_data_atom
// (vod/mp4/mp4_parser.c:2314-2335): a wave box re-dispatches its children;
// everything else goes straight to parseAudioAtoms.
func parseAudioExtraAtom(mp *metaParse, child atomInfo) error {
	if child.name == "wave" && len(child.payload) > 8 {
		return walkAtoms(child.payload, true, func(grand atomInfo) error {
			return parseAudioAtoms(mp, grand)
		})
	}
	return parseAudioAtoms(mp, child)
}

// parseAudioAtoms ports mp4_parser_parse_audio_atoms
// (vod/mp4/mp4_parser.c:2216-2311): esds descriptor walk, dac3/dec3 channel
// layouts (dec3 bytes become extra_data for SAMPLE-AES setup), dOps ->
// OpusHead conversion, sinf like video.
// port of mp4_parser_parse_audio_atoms (vod/mp4/mp4_parser.c:2216)
func parseAudioAtoms(mp *metaParse, child atomInfo) error {
	if mp.info.Audio == nil {
		mp.info.Audio = &media.AudioInfo{}
	}
	switch child.name {
	case "sinf":
		return parseSinf(mp, child)
	case "dOps":
		return parseDops(mp, child)
	case "esds":
		break // handled below the switch, like the C
	case "dac3":
		if len(child.payload) <= 1 {
			return nil
		}
		acmod := (child.payload[1] >> 3) & 0x7
		lfeon := (child.payload[1] >> 2) & 0x1
		layout := ac3ChannelLayout(acmod, lfeon, 0)
		mp.info.Audio.Channels = uint16(popcount64(layout))
		mp.info.Audio.ChannelLayout = layout
		return nil
	case "dec3":
		if len(child.payload) <= 3 {
			return nil
		}
		acmod := (child.payload[3] >> 1) & 0x7
		lfeon := child.payload[3] & 0x1
		var chanLoc uint16
		if len(child.payload) > 5 && (child.payload[4]>>1)&0xf != 0 { // num_dep_sub
			chanLoc = uint16(child.payload[4]&0x1)<<8 | uint16(child.payload[5])
		}
		layout := ac3ChannelLayout(acmod, lfeon, chanLoc)
		mp.info.Audio.Channels = uint16(popcount64(layout))
		mp.info.Audio.ChannelLayout = layout
		// The dec3 bytes become extra_data (SAMPLE-AES setup info).
		mp.info.ExtraData = append([]byte(nil), child.payload...)
		return nil
	default:
		return nil
	}
	return parseEsds(mp, child.payload)
}

// Descriptor tags, ported from ffmpeg via mp4_defs.h:94-100.
const (
	descrES          = 0x03
	descrDecConfig   = 0x04
	descrDecSpecific = 0x05
)

type readStream struct {
	pos []byte
}

func (s *readStream) byte() (byte, bool) {
	if len(s.pos) < 1 {
		return 0, false
	}
	b := s.pos[0]
	s.pos = s.pos[1:]
	return b, true
}
func (s *readStream) skip(n int) bool {
	if len(s.pos) < n {
		return false
	}
	s.pos = s.pos[n:]
	return true
}
func (s *readStream) be32() (uint32, bool) {
	if len(s.pos) < 4 {
		return 0, false
	}
	v := be32(s.pos[:4])
	s.pos = s.pos[4:]
	return v, true
}

// readDescriptorLength ports mp4_parser_read_descriptor_length
// (vod/mp4/mp4_parser.c:2042-2056, ff_mp4_read_descr_len): 7-bits-per-byte
// varint, up to 4 bytes.
func readDescriptorLength(s *readStream) (int, bool) {
	length := 0
	for count := 4; count > 0; count-- {
		c, ok := s.byte()
		if !ok {
			return 0, false
		}
		length = (length << 7) | int(c&0x7f)
		if c&0x80 == 0 {
			break
		}
	}
	return length, true
}

// parseEsds ports the esds half of mp4_parser_parse_audio_atoms plus
// mp4_parser_parse_es_descriptor / mp4_parser_read_config_descriptor
// (vod/mp4/mp4_parser.c:2066-2121, ff_mp4_parse_es_descr /
// ff_mp4_read_dec_config_descr): ES descriptor -> DecoderConfig descriptor
// (object_type_id selects the codec split; avg bitrate) -> DecSpecific
// descriptor (the AudioSpecificConfig blob becomes extra_data).
//
// The inner AudioSpecificConfig parse (codec_config_mp4a_config_parse) is
// owned by T-CODEC (internal/codec.ParseAudioSpecificConfig, still stubbed);
// the blob is captured opaquely here so identification never blocks on it.
// port of mp4_parser_parse_audio_atoms esds half (vod/mp4/mp4_parser.c:2235)
func parseEsds(mp *metaParse, payload []byte) error {
	s := &readStream{pos: payload}
	if !s.skip(4) { // version + flags
		return nil // short esds tolerated
	}
	tag, ok := s.byte()
	if !ok {
		return nil
	}
	if _, ok := readDescriptorLength(s); !ok {
		return nil
	}
	if tag == descrES {
		// port of mp4_parser_parse_es_descriptor: skip ES_ID(2), flags(1),
		// then streamDependence / URL / OCR branches.
		if !s.skip(2) {
			return nil
		}
		flags, ok := s.byte()
		if !ok {
			return nil
		}
		if flags&0x80 != 0 && !s.skip(2) {
			return nil
		}
		if flags&0x40 != 0 {
			n, ok := s.byte()
			if !ok || !s.skip(int(n)) {
				return nil
			}
		}
		if flags&0x20 != 0 && !s.skip(2) {
			return nil
		}
	} else if !s.skip(2) { // ID
		return nil
	}
	tag, ok = s.byte()
	if !ok {
		return nil
	}
	length, ok := readDescriptorLength(s)
	if !ok {
		return nil
	}
	_ = length
	if tag != descrDecConfig {
		return nil
	}
	otype, ok := s.byte()
	if !ok {
		return nil
	}
	mp.info.Audio.ObjectTypeID = otype
	// stream_type(1) + buffer_size(3) + max_bitrate(4) skipped, then
	// avg bitrate (mp4_parser.c:2095-2096).
	if !s.skip(1 + 3 + 4) {
		return nil
	}
	bitrate, ok := s.be32()
	if !ok {
		return nil
	}
	mp.info.Bitrate = bitrate
	tag, ok = s.byte()
	if !ok {
		return nil
	}
	length, ok = readDescriptorLength(s)
	if !ok {
		return nil
	}
	if tag != descrDecSpecific {
		return nil
	}
	if length > len(s.pos) {
		return fmt.Errorf("%w: esds tag length %d too big", ErrBadData, length)
	}
	mp.info.ExtraData = append([]byte(nil), s.pos[:length]...)
	return nil
}

// opusHeadMagic heads the converted blob (mp4_parser.c:55 OPUS_EXTRA_DATA_MAGIC).
const opusHeadMagic = "OpusHead"

// parseDops ports mp4_parser_parse_dops_atom (vod/mp4/mp4_parser.c:2171-2213):
// port of mp4_parser_parse_dops_atom (vod/mp4/mp4_parser.c:2171)
// the BE dOps atom becomes a LE OpusHead blob (byte swaps, not a copy), and
// codec_delay = initial_padding * 1e9 / 48000. (internal/codec.OpusHeadFromDOps
// will wrap the same conversion for the MKV path; the atom walk itself is
// mp4_parser.c's, hence owned here.)
func parseDops(mp *metaParse, child atomInfo) error {
	// dops_atom_t is 11 bytes (mp4_parser.c:153-160).
	if len(child.payload) < 11 {
		return fmt.Errorf("%w: dops atom size %d too small", ErrBadData, len(child.payload))
	}
	d := child.payload
	head := make([]byte, 0, 19)
	head = append(head, opusHeadMagic...)
	head = append(head, 1)    // version
	head = append(head, d[1]) // channels
	head = append(head, d[3], d[2])
	head = append(head, d[7], d[6], d[5], d[4])
	head = append(head, d[9], d[8])
	head = append(head, 0) // mapping family
	if len(head) != 19 {
		return fmt.Errorf("%w: dops invalid result length %d", ErrBadData, len(head))
	}
	mp.info.ExtraData = head
	// Channels stay as the stsd body set them (the C does not re-derive them
	// from dOps either).
	mp.info.CodecDelay = uint64(be16(d[2:4])) * 1000000000 / 48000
	return nil
}
